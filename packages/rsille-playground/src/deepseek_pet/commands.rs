//! Preview the command being typed in shells that report no edits (bash, fish).
use crate::deepseek_pet::dialogue::Catalog;

const MAX_CSI_LEN: usize = 64;
const MAX_STRING_LEN: usize = 4096;

#[derive(Default)]
enum Escape {
    #[default]
    None,
    /// Received ESC (`\x1b`); waiting to distinguish CSI/OSC/DCS/APC from user keys.
    Esc,
    /// Inside a CSI sequence (`\x1b[...`), collecting parameter and intermediate bytes.
    Csi(Vec<u8>),
    /// Inside an OSC (`\x1b]`), DCS (`\x1bP`), or APC (`\x1b_`) terminal response string.
    String { osc: bool, esc: bool, len: usize },
}

// Retain known prefixes only. An unknown argument is represented by its length.
#[derive(Default)]
pub struct TypedPreview {
    active: bool,
    prefix: String,
    // Extra spaces at each known word boundary, for backspace.
    spaces: Vec<usize>,
    tail: usize,
    shown: Option<usize>,
    escape: Escape,
}

impl TypedPreview {
    pub fn prompt(&mut self) {
        *self = Self {
            active: true,
            ..Self::default()
        };
    }

    pub fn end(&mut self) -> bool {
        self.active = false;
        self.escape = Escape::None;
        self.shown.take().is_some()
    }

    pub fn input(&mut self, catalog: &Catalog, byte: u8) -> Option<usize> {
        // Skip terminal query replies (e.g. fish 4.x's per-prompt OSC 11, DSR 6n, DA1 0c)
        // while still ending the preview on user escape sequences (arrows, paste, Alt-keys).
        match &mut self.escape {
            Escape::None => {
                if byte == 0x1b {
                    self.escape = Escape::Esc;
                    return None;
                }
            }
            Escape::Esc => match byte {
                b'[' => {
                    self.escape = Escape::Csi(Vec::new());
                    return None;
                }
                b']' => {
                    self.escape = Escape::String {
                        osc: true,
                        esc: false,
                        len: 0,
                    };
                    return None;
                }
                b'P' | b'_' => {
                    self.escape = Escape::String {
                        osc: false,
                        esc: false,
                        len: 0,
                    };
                    return None;
                }
                0x1b => {
                    let cleared = self.end();
                    self.escape = Escape::Esc;
                    return cleared.then_some(0);
                }
                _ => return self.end().then_some(0),
            },
            Escape::Csi(buf) => {
                if matches!(byte, 0x20..=0x3f) && buf.len() < MAX_CSI_LEN {
                    buf.push(byte);
                    return None;
                }
                let params = std::mem::take(buf);
                self.escape = Escape::None;
                if matches!(byte, 0x40..=0x7e) && is_terminal_csi_report(&params, byte) {
                    return None;
                }
                let cleared = self.end();
                if byte == 0x1b {
                    self.escape = Escape::Esc;
                }
                return cleared.then_some(0);
            }
            Escape::String { osc, esc, len } => {
                if *esc {
                    if byte == b'\\' {
                        self.escape = Escape::None;
                        return None;
                    }
                    let cleared = self.end();
                    if byte == 0x1b {
                        self.escape = Escape::Esc;
                    }
                    return cleared.then_some(0);
                }
                if *osc && byte == 0x07 {
                    self.escape = Escape::None;
                    return None;
                }
                if byte == 0x1b {
                    *esc = true;
                    return None;
                }
                if byte < 0x20 || byte == 0x7f || *len >= MAX_STRING_LEN {
                    return self.end().then_some(0);
                }
                *len += 1;
                return None;
            }
        }
        let backspace = matches!(byte, 8 | 127);
        if byte.is_ascii_control() && !backspace || b";|&><()`".contains(&byte) {
            return self.end().then_some(0);
        }
        if !self.active {
            return (backspace && self.end()).then_some(0);
        }
        if !byte.is_ascii() {
            self.active = false;
            if self.tail > 0 {
                return None;
            }
            let parent = self
                .prefix
                .rsplit_once(' ')
                .map_or("", |(parent, _)| parent);
            return self.change(catalog.editing(parent));
        }
        if self.tail > 0 {
            if backspace {
                self.tail -= 1;
            } else {
                self.tail += 1;
            }
            if self.tail > 0 {
                return None;
            }
        } else if backspace {
            if self.prefix.ends_with(' ') {
                let count = self.spaces.last_mut().unwrap();
                if *count > 1 {
                    *count -= 1;
                    return None;
                }
                self.spaces.pop();
            }
            self.prefix.pop();
        } else {
            if byte == b' ' {
                if self.prefix.is_empty() {
                    return None;
                }
                if self.prefix.ends_with(' ') {
                    *self.spaces.last_mut().unwrap() += 1;
                    return None;
                }
            }
            self.prefix.push(char::from(byte));
            if !catalog.known_prefix(&self.prefix) {
                let kind = self
                    .prefix
                    .rsplit_once(' ')
                    .and_then(|(parent, _)| catalog.editing(parent));
                self.prefix.pop();
                self.tail = 1;
                return self.change(kind);
            }
            if byte == b' ' {
                self.spaces.push(1);
            }
        }
        self.change(catalog.editing(&self.prefix))
    }

    fn change(&mut self, kind: Option<usize>) -> Option<usize> {
        if kind == self.shown {
            return None;
        }
        self.shown = kind;
        Some(kind.unwrap_or(0))
    }
}

fn is_terminal_csi_report(params: &[u8], final_byte: u8) -> bool {
    match final_byte {
        // Focus In / Focus Out: ESC [ I, ESC [ O
        b'I' | b'O' => params.is_empty(),
        // Cursor Position Report (DSR/CPR / DECXCPR): ESC [ <row>;<col> R or ESC [ ? <row>;<col> R
        b'R' => is_two_numbers(params.strip_prefix(b"?").unwrap_or(params)),
        // Primary / Secondary / Tertiary Device Attributes: ESC [ ?/ >/ = <params> c
        b'c' => {
            matches!(params.first(), Some(b'?' | b'>' | b'=')) && is_csi_numeric_list(&params[1..])
        }
        // Kitty keyboard protocol query response: ESC [ ? <flags> u
        // (User key events in Kitty protocol do not carry a '?' prefix.)
        b'u' => params
            .strip_prefix(b"?")
            .is_some_and(|rest| !rest.is_empty() && is_csi_numeric_list(rest)),
        // Device Status Report (including mode 2031 color scheme ESC [ ? 997 ; 1/2 n)
        b'n' => {
            let body = params.strip_prefix(b"?").unwrap_or(params);
            !body.is_empty() && is_csi_numeric_list(body)
        }
        // DECRPM (Report Mode): ESC [ [?] <mode> ; <val> $ y
        b'y' => params
            .strip_suffix(b"$")
            .map(|p| p.strip_prefix(b"?").unwrap_or(p))
            .is_some_and(is_two_numbers),
        // XTWINOPS window/cell size reports: ESC [ 4/6/8 ; <h> ; <w> t
        b't' => params.contains(&b';') && is_csi_numeric_list(params),
        // XTSMGRAPHICS reply: ESC [ ? <pi> ; <ps> ; <pv...> S
        b'S' => params
            .strip_prefix(b"?")
            .is_some_and(|rest| !rest.is_empty() && is_csi_numeric_list(rest)),
        _ => false,
    }
}

fn is_csi_numeric_list(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b.is_ascii_digit() || b == b';')
}

fn is_two_numbers(bytes: &[u8]) -> bool {
    let Some(sep) = bytes.iter().position(|&b| b == b';') else {
        return false;
    };
    let (a, b) = (&bytes[..sep], &bytes[sep + 1..]);
    !a.is_empty()
        && !b.is_empty()
        && a.iter().all(u8::is_ascii_digit)
        && b.iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::TypedPreview;
    use crate::deepseek_pet::Language;

    #[test]
    fn preview_recovers_a_more_specific_option_after_backspace() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "version: 1\ngroups: [{commands: [git status -s], editing: [short], running: [run], done: [done]}]").unwrap();
        let catalog = super::Catalog::load(Language::En, Some(file.path())).unwrap();
        let mut preview = TypedPreview::default();
        preview.prompt();
        let events: Vec<_> = b"git   status   -sx\x7f  src"
            .iter()
            .filter_map(|&b| preview.input(&catalog, b))
            .collect();
        let status = catalog.commands["git status"];
        let short = catalog.commands["git status -s"];
        assert_eq!(
            events,
            [catalog.families["git"], status, short, status, short]
        );
    }

    #[test]
    fn preview_only_matches_at_a_fresh_prompt() {
        let catalog = super::Catalog::load(Language::En, None).unwrap();
        let add = catalog.editing("git add").unwrap();
        let install = catalog.editing("npm install").unwrap();
        let packages = catalog.editing("npm").unwrap();
        let push = catalog.editing("git push").unwrap();
        let test = catalog.editing("cargo test").unwrap();
        let project = catalog.editing("cargo").unwrap();
        let status = catalog.editing("git status").unwrap();
        let git = catalog.editing("git").unwrap();
        let mut preview = TypedPreview::default();
        let events = |p: &mut TypedPreview, bytes: &[u8]| {
            bytes
                .iter()
                .filter_map(|&b| p.input(&catalog, b))
                .collect::<Vec<_>>()
        };
        assert!(events(&mut preview, b"git status").is_empty());
        preview.prompt();
        assert!(events(&mut preview, b"gi").is_empty());
        assert_eq!(events(&mut preview, b"t"), [git]);
        assert!(events(&mut preview, b" sta").is_empty());
        assert_eq!(events(&mut preview, b"tus"), [status]);
        assert_eq!(events(&mut preview, b"\x7fs"), [git, status]);
        assert_eq!(events(&mut preview, b" -s | cat"), [0]);
        preview.prompt();
        assert!(events(&mut preview, b"echo cargo test").is_empty());
        preview.prompt();
        assert_eq!(events(&mut preview, b"git sta\tcargo test"), [git, 0]);
        preview.prompt();
        assert_eq!(
            events(&mut preview, b"cargo test\rgit status"),
            [project, test, 0]
        );
        preview.prompt();
        assert_eq!(
            events(&mut preview, b"gitx\x7f  ps\x7fush origin"),
            [git, 0, git, push]
        );
        preview.prompt();
        assert_eq!(events(&mut preview, b"npm install"), [packages, install]);
        preview.prompt();
        assert_eq!(events(&mut preview, "git add 文件".as_bytes()), [git, add]);
        assert_eq!(events(&mut preview, b" | cat"), [0]);
    }

    #[test]
    fn preview_skips_terminal_query_responses_without_ending() {
        let catalog = super::Catalog::load(Language::En, None).unwrap();
        let git = catalog.editing("git").unwrap();
        let status = catalog.editing("git status").unwrap();
        let pwd = catalog.editing("pwd").unwrap();
        let add = catalog.editing("git add").unwrap();
        let mut preview = TypedPreview::default();
        let events = |p: &mut TypedPreview, bytes: &[u8]| {
            bytes
                .iter()
                .filter_map(|&b| p.input(&catalog, b))
                .collect::<Vec<_>>()
        };

        // Typical fish 4.x per-prompt terminal responses right after `fish_prompt`:
        // OSC 11 background color, DSR/CPR cursor position, DA1 sentinel.
        preview.prompt();
        assert!(events(
            &mut preview,
            b"\x1b]11;rgb:0000/0000/0000\x1b\\\x1b[1;1R\x1b[?62;4c"
        )
        .is_empty());
        assert_eq!(events(&mut preview, b"pwd"), [pwd]);

        // Mid-edit reports (focus, color-scheme, Kitty query, DA2, DECRPM, XTWINOPS,
        // XTSMGRAPHICS, BEL-terminated OSC, DCS XTVERSION, APC Kitty graphics reply)
        // must not break the typed prefix.
        preview.prompt();
        assert!(events(&mut preview, b"gi").is_empty());
        assert!(events(
            &mut preview,
            b"\x1b[O\x1b[I\x1b[?997;1n\x1b[?0u\x1b[>0;276;0c\x1b[?2026;2$y\x1b[6;20;10t\x1b[?2;0;1000;600S"
        )
        .is_empty());
        assert_eq!(events(&mut preview, b"t"), [git]);
        assert!(events(
            &mut preview,
            b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1bP>|kitty(0.40.0)\x1b\\\x1b_Gi=1;OK\x1b\\"
        )
        .is_empty());
        assert_eq!(events(&mut preview, b" status"), [status]);

        // After non-ASCII input, a terminal report preserves the shown preview,
        // while a user arrow key clears it.
        preview.prompt();
        assert_eq!(events(&mut preview, "git add 文件".as_bytes()), [git, add]);
        assert!(events(&mut preview, b"\x1b[I\x1b[?997;2n").is_empty());
        assert_eq!(events(&mut preview, b"\x1b[A"), [0]);
    }

    #[test]
    fn preview_still_ends_on_user_escape_sequences() {
        let catalog = super::Catalog::load(Language::En, None).unwrap();
        let git = catalog.editing("git").unwrap();
        let mut preview = TypedPreview::default();
        let events = |p: &mut TypedPreview, bytes: &[u8]| {
            bytes
                .iter()
                .filter_map(|&b| p.input(&catalog, b))
                .collect::<Vec<_>>()
        };

        for seq in [
            b"\x1b[A".as_slice(),        // Up arrow
            b"\x1b[D",                   // Left arrow
            b"\x1bOA",                   // SS3 Up arrow
            b"\x1b[H",                   // Home
            b"\x1b[3~",                  // Delete
            b"\x1b[200~status\x1b[201~", // Bracketed paste
            b"\x1bb",                    // Alt+b
            b"\x1b[27u",                 // Kitty Esc keypress (no '?' prefix)
            b"\x1b[97;5u",               // Kitty Ctrl+a keypress
            b"\x1b\x1b",                 // Double Esc
            b"\x1b]11;unterminated\r",   // Aborted OSC
        ] {
            preview.prompt();
            assert_eq!(events(&mut preview, b"git"), [git], "{seq:?}");
            assert_eq!(events(&mut preview, seq), [0], "{seq:?}");
            assert!(
                events(&mut preview, b" status").is_empty(),
                "must stay inactive after {seq:?}"
            );
        }
    }
}
