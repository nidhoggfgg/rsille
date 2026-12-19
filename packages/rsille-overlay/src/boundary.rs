//! Track safe output boundaries and child screen changes across PTY reads.
//!
//! [`Boundary`] is a small state machine over terminal output. It knows when
//! the stream is between escape sequences and UTF-8 characters, and when no
//! Kitty upload, synchronized update or saved cursor of the child is open, so
//! an overlay can write its own sequences without corrupting the child's.

use crate::mouse::MouseModes;

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Intermediate,
    Designate(usize),
    Csi,
    ApcStart,
    KittyHeader,
    String {
        osc: bool,
        esc: bool,
    },
}

pub(crate) enum Event {
    MouseHandoff,
    Clear,
    Sgr,
    DecGraphic(char),
    Reset,
    RestorePen,
    Hyperlink,
    ScreenChange(u16),
    SyncReset {
        csi_start: Option<usize>,
        replacement: Option<Vec<u8>>,
    },
}

#[derive(Clone, Copy, Default)]
enum OscProbe {
    #[default]
    Idle,
    Start,
    Code8,
    HyperParams,
    HyperUri,
    HyperOpen,
    Other,
}

/// Terminal modes enabled by the child that may need cleanup on abrupt teardown.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct ChildModes {
    pub cursor_hidden: bool,
    pub reset_charsets: bool,
    pub hyperlink: bool,
    pub autowrap_disabled: bool,
    pub application_cursor: bool,
    pub application_keypad: bool,
    pub color_scheme_events: bool,
    pub focus_events: bool,
    pub bracketed_paste: bool,
    pub modify_other_keys: bool,
    pub kitty_keyboard_depth: [u16; 2],
    pub kitty_keyboard_set: [bool; 2],
    pub origin_mode: [bool; 2],
    pub scroll_region: [bool; 2],
}

// vt100 ignores ISO 2022 designation and SI/SO. Track the two sets used
// by curses so the shadow grid sees the same glyphs as the real terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Charsets {
    sets: [u8; 2],
    selected: usize,
}

impl Default for Charsets {
    fn default() -> Self {
        Self {
            sets: [b'B'; 2],
            selected: 0,
        }
    }
}

impl Charsets {
    fn current(self) -> u8 {
        self.sets[self.selected]
    }

    // Draw overlay ASCII literally even if the child left DEC graphics
    // selected. Some emulators don't save both G sets with DECSC.
    pub(crate) fn protect(self, update: &mut Vec<u8>) {
        if update.is_empty() || self.current() == b'B' {
            return;
        }
        let slot = if self.selected == 0 { b'(' } else { b')' };
        update.splice(..0, [0x1b, slot, b'B']);
        update.extend_from_slice(&[0x1b, slot, self.current()]);
    }
}

// DEC Special Graphics, positions 0x5f through 0x7e.
const DEC_GRAPHICS: [char; 32] = [
    ' ', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
    '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// Parser state for one output stream. Feed every byte the child writes.
#[derive(Default)]
pub struct Boundary {
    state: State,
    osc_probe: OscProbe,
    continuation: u8,
    csi: Vec<u8>,
    kitty_header: Vec<u8>,
    uploading: bool,
    synchronized: bool,
    insert_mode: bool,
    horizontal_margins: bool,
    clear_pending: [bool; 2],
    saved_cursor: [bool; 2],
    saved_origin_mode: [bool; 2],
    pub(crate) charsets: Charsets,
    saved_charsets: [Charsets; 2],
    modes: ChildModes,
    degraded: [bool; 2],
    pub(crate) mouse: MouseModes,
    pub(crate) alternate: bool,
    /// The last batch included a screen selection, even if it switched back.
    pub(crate) screen_selected: bool,
    /// The last batch may have scrolled or cleared placements on screen.
    pub(crate) placement_disturbed: bool,
    /// A full display erase, which some terminals also apply to image storage.
    pub(crate) display_erased: bool,
    /// A potentially graphics-bearing APC, DCS or OSC began in this batch.
    pub(crate) graphics_command: bool,
    /// The last batch may have deleted uploaded Kitty graphics data.
    pub(crate) graphics_deleted: bool,
}

impl Boundary {
    /// Between escape sequences and UTF-8 characters.
    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ground) && self.continuation == 0
    }

    /// [`Self::ready`], and no upload, synchronized update, hyperlink or saved cursor is open.
    pub fn can_draw(&self) -> bool {
        self.ready()
            && !self.uploading
            && !self.synchronized
            && !self.modes.hyperlink
            && !self.saved_cursor[usize::from(self.alternate)]
    }

    /// The child shows its alternate screen.
    pub fn alternate(&self) -> bool {
        self.alternate
    }

    pub(crate) fn synchronized(&self) -> bool {
        self.synchronized
    }

    pub(crate) fn simple_writes(&self) -> bool {
        !self.origin_mode()
            && !self.insert_mode
            && !self.horizontal_margins
            && self.charsets.current() == b'B'
    }

    pub(crate) fn origin_mode(&self) -> bool {
        self.modes.origin_mode[usize::from(self.alternate)]
    }

    pub(crate) fn sgr_params(&self) -> &[u8] {
        &self.csi
    }

    pub(crate) fn degraded(&self) -> bool {
        self.degraded[usize::from(self.alternate)]
    }

    pub(crate) fn child_modes(&self) -> ChildModes {
        ChildModes {
            reset_charsets: self.charsets != Charsets::default()
                || (self.alternate && self.saved_charsets[0] != Charsets::default()),
            ..self.modes
        }
    }

    pub(crate) fn child_mouse_tracking(&self) -> bool {
        self.mouse.tracking != 0
    }

    fn private_mode(&mut self, param: &[u8], set: bool) -> bool {
        match param {
            b"1" => self.modes.application_cursor = set,
            b"6" => self.modes.origin_mode[usize::from(self.alternate)] = set,
            b"7" => self.modes.autowrap_disabled = !set,
            b"25" => self.modes.cursor_hidden = !set,
            b"66" => self.modes.application_keypad = set,
            b"69" => self.horizontal_margins = set,
            b"2031" => self.modes.color_scheme_events = set,
            b"47" | b"1047" | b"1049" => {
                if param == b"1049" {
                    if set {
                        self.saved_origin_mode[0] = self.modes.origin_mode[0];
                        self.saved_charsets[0] = self.charsets;
                        self.saved_charsets[1] = Charsets::default();
                        self.saved_cursor[1] = false;
                        self.modes.origin_mode[1] = false;
                        self.saved_origin_mode[1] = false;
                        self.modes.scroll_region[1] = false;
                        self.modes.kitty_keyboard_depth[1] = 0;
                        self.modes.kitty_keyboard_set[1] = false;
                    } else {
                        self.modes.origin_mode[0] = self.saved_origin_mode[0];
                        self.charsets = self.saved_charsets[0];
                    }
                }
                self.alternate = set;
                self.screen_selected = true;
                // 47 retains the alternate grid. 1047 clears it on exit,
                // 1049 on entry. Neither should forget the hidden primary.
                if (param == b"1049" && set) || (param == b"1047" && !set) {
                    self.degraded[1] = false;
                }
            }
            b"2026" => self.synchronized = set,
            b"1004" => self.modes.focus_events = set,
            b"2004" => self.modes.bracketed_paste = set,
            b"1048" => {
                let screen = usize::from(self.alternate);
                self.saved_cursor[screen] = set;
                if set {
                    self.saved_origin_mode[screen] = self.modes.origin_mode[screen];
                    self.saved_charsets[screen] = self.charsets;
                } else {
                    self.modes.origin_mode[screen] = self.saved_origin_mode[screen];
                    self.charsets = self.saved_charsets[screen];
                }
            }
            b"9" | b"1000" | b"1001" | b"1002" | b"1003" => {
                self.mouse.tracking = if set { decimal(param) } else { 0 };
                return true;
            }
            b"1005" | b"1006" | b"1015" | b"1016" => {
                self.mouse.encoding = if set { decimal(param) } else { 0 };
                return true;
            }
            _ => {}
        }
        false
    }

    // APC boundaries and upload boundaries differ: m=1 leaves a transfer
    // open even after ST, until the final continuation (or a delete).
    fn finish_kitty_header(&mut self) {
        let mut more = false;
        let mut action = b"t".as_slice();
        for field in self.kitty_header.split(|&c| c == b',') {
            if let Some(a) = field.strip_prefix(b"a=") {
                action = a;
            }
            more |= field == b"m=1";
        }
        match action {
            b"t" | b"T" | b"f" => self.uploading = more,
            b"d" => {
                self.uploading = false;
                self.graphics_deleted = true;
            }
            _ => {}
        }
    }

    /// Reports an audible BEL in ordinary output. BEL also terminates OSC strings.
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        self.feed_with(bytes, |_, _, _| {})
    }

    pub(crate) fn resized(&mut self) {
        // A hidden primary screen can reflow too. Clear it when the child returns.
        self.clear_pending = [true, self.alternate];
    }

    fn clear_if_ready(&mut self, offset: usize, notify: &mut impl FnMut(usize, &Self, Event)) {
        let screen = usize::from(self.alternate);
        if self.clear_pending[screen] && self.ready() {
            self.clear_pending[screen] = false;
            self.degraded[screen] = false;
            self.placement_disturbed = true;
            self.display_erased = true;
            notify(offset, self, Event::Clear);
        }
    }

    pub(crate) fn feed_with(
        &mut self,
        bytes: &[u8],
        mut notify: impl FnMut(usize, &Self, Event),
    ) -> bool {
        use self::State::*;
        let mut rang = false;
        self.screen_selected = false;
        self.placement_disturbed = false;
        self.graphics_deleted = false;
        self.graphics_command = false;
        self.display_erased = false;
        let mut esc_idx = None;
        let mut csi_start = None;
        for (idx, &b) in bytes.iter().enumerate() {
            self.clear_if_ready(idx, &mut notify);
            rang |= b == 7 && self.ready();
            // A continuation byte can look exactly like an eight-bit C1 control.
            if self.continuation != 0 && matches!(b, 0x80..=0xbf) {
                self.continuation -= 1;
                continue;
            }
            // On malformed input, reconsider the interrupting byte as a fresh byte.
            self.continuation = match b {
                0xc2..=0xdf => 1,
                0xe0..=0xef => 2,
                0xf0..=0xf4 => 3,
                _ => 0,
            };
            if matches!(self.state, Ground) {
                match b {
                    0x0e => self.charsets.selected = 1,
                    0x0f => self.charsets.selected = 0,
                    0x20..=0x7e => match self.charsets.current() {
                        b'0' if b >= 0x5f => notify(
                            idx + 1,
                            self,
                            Event::DecGraphic(DEC_GRAPHICS[usize::from(b - 0x5f)]),
                        ),
                        b'B' | b'0' => {}
                        _ => self.degraded[usize::from(self.alternate)] = true,
                    },
                    _ => {}
                }
            }
            if matches!(self.state, Csi) {
                if b == b'm' {
                    notify(idx + 1, self, Event::Sgr);
                }
                if matches!(b, 0x40..=0x7e) && self.csi.len() < 128 {
                    if matches!(b, b'h' | b'l') && self.csi.starts_with(b"?") {
                        let alternate = self.alternate;
                        let csi = std::mem::take(&mut self.csi);
                        let mut mouse_changed = false;
                        let mut sync_reset = false;
                        let mut screen_mode = 0;
                        for param in csi[1..].split(|&c| c == b';') {
                            if matches!(param, b"47" | b"1047" | b"1049") {
                                screen_mode = decimal(param);
                            }
                            mouse_changed |= self.private_mode(param, b == b'h');
                            sync_reset |= b == b'l' && param == b"2026";
                        }
                        if sync_reset {
                            let replacement = strip_sync_param(&csi[1..]);
                            notify(
                                idx + 1,
                                self,
                                Event::SyncReset {
                                    csi_start,
                                    replacement,
                                },
                            );
                        }
                        self.csi = csi;
                        if alternate != self.alternate {
                            notify(idx + 1, self, Event::ScreenChange(screen_mode));
                        } else if mouse_changed {
                            notify(idx + 1, self, Event::MouseHandoff);
                        }
                    } else if matches!(b, b'h' | b'l')
                        && self.csi.split(|&c| c == b';').any(|p| p == b"4")
                    {
                        self.insert_mode = b == b'h';
                    } else if b == b'J' && matches!(self.csi.as_slice(), b"2" | b"22") {
                        self.display_erased = true;
                        self.placement_disturbed = true;
                        self.degraded[usize::from(self.alternate)] = false;
                    } else if b == b'J'
                        || (matches!(b, b'S' | b'T' | b'L' | b'M')
                            && !self.csi.starts_with(b"?")
                            && !self.csi.starts_with(b">"))
                    {
                        self.placement_disturbed = true;
                    } else if b == b'p' && self.csi == b"!" {
                        let screen = usize::from(self.alternate);
                        self.graphics_deleted = true;
                        self.modes.cursor_hidden = false;
                        self.modes.autowrap_disabled = false;
                        self.modes.application_cursor = false;
                        self.modes.application_keypad = false;
                        self.insert_mode = false;
                        self.horizontal_margins = false;
                        self.modes.origin_mode[screen] = false;
                        self.saved_origin_mode[screen] = false;
                        self.charsets = Charsets::default();
                        self.saved_charsets[screen] = Charsets::default();
                        self.modes.scroll_region[screen] = false;
                        self.saved_cursor[screen] = false;
                    } else if b == b'm' {
                        if let Some(params) = self.csi.strip_prefix(b">") {
                            let mut parts = params.split(|&c| c == b';');
                            if parts.next() == Some(b"4") {
                                self.modes.modify_other_keys =
                                    parse_u16_or(parts.next().unwrap_or_default(), 0) != 0;
                            }
                        } else if !self
                            .csi
                            .first()
                            .is_some_and(|c| matches!(c, b'?' | b'<' | b'='))
                            && sgr_degrades_restoration(&self.csi)
                        {
                            self.degraded[usize::from(self.alternate)] = true;
                        }
                    } else if b == b'u' {
                        let screen = usize::from(self.alternate);
                        if self.csi.starts_with(b">") {
                            self.modes.kitty_keyboard_depth[screen] =
                                self.modes.kitty_keyboard_depth[screen].saturating_add(1);
                        } else if let Some(rest) = self.csi.strip_prefix(b"<") {
                            let pop = parse_u16_or(rest, 1).max(1);
                            self.modes.kitty_keyboard_depth[screen] =
                                self.modes.kitty_keyboard_depth[screen].saturating_sub(pop);
                        } else if let Some(rest) = self.csi.strip_prefix(b"=") {
                            let flags = rest.split(|&c| c == b';').next().unwrap_or_default();
                            self.modes.kitty_keyboard_set[screen] = parse_u16_or(flags, 0) != 0;
                        }
                    } else if b == b'r'
                        && !self
                            .csi
                            .first()
                            .is_some_and(|c| matches!(c, b'?' | b'>' | b'<' | b'='))
                        && self.csi.iter().all(|&c| c.is_ascii_digit() || c == b';')
                    {
                        let screen = usize::from(self.alternate);
                        self.modes.scroll_region[screen] =
                            !(self.csi.is_empty() || self.csi == b";");
                    }
                } else if self.csi.len() < 128 {
                    self.csi.push(b);
                }
            } else {
                self.csi.clear();
            }
            if matches!(self.state, Escape) {
                if matches!(b, b'7' | b'8') {
                    let screen = usize::from(self.alternate);
                    self.saved_cursor[screen] = b == b'7';
                    if b == b'7' {
                        self.saved_origin_mode[screen] = self.modes.origin_mode[screen];
                        self.saved_charsets[screen] = self.charsets;
                    } else {
                        self.modes.origin_mode[screen] = self.saved_origin_mode[screen];
                        self.charsets = self.saved_charsets[screen];
                        notify(idx + 1, self, Event::RestorePen);
                    }
                } else if matches!(b, b'=' | b'>') {
                    self.modes.application_keypad = b == b'=';
                } else if matches!(b, b'D' | b'E' | b'M') {
                    self.placement_disturbed = true;
                } else if b == b'c' {
                    let was_alternate = self.alternate;
                    self.graphics_deleted = true;
                    self.synchronized = false;
                    self.insert_mode = false;
                    self.horizontal_margins = false;
                    self.alternate = false;
                    if was_alternate {
                        self.screen_selected = true;
                    }
                    self.saved_cursor = [false; 2];
                    self.saved_origin_mode = [false; 2];
                    self.charsets = Charsets::default();
                    self.saved_charsets = [Charsets::default(); 2];
                    self.modes = ChildModes::default();
                    self.degraded = [false; 2];
                    self.mouse = MouseModes::default();
                    notify(idx + 1, self, Event::Reset);
                    notify(idx + 1, self, Event::MouseHandoff);
                }
            }
            if self.ready() && matches!(b, b'\n' | 0x0b | 0x0c | 0x84 | 0x85 | 0x8d) {
                self.placement_disturbed = true;
            }
            if matches!(self.state, KittyHeader) {
                if matches!(b, b';' | 0x1b | 0x9c) {
                    self.finish_kitty_header();
                } else if self.kitty_header.len() < 1024 {
                    self.kitty_header.push(b);
                }
            }
            self.graphics_command |= matches!(
                (self.state, b),
                (Escape, b'_' | b'P' | b']') | (_, 0x9f | 0x90 | 0x9d)
            );
            if matches!(
                self.state,
                String {
                    osc: true,
                    esc: false
                }
            ) && !matches!(b, 7 | 0x18 | 0x1a | 0x1b | 0x9c)
            {
                self.osc_probe = match (self.osc_probe, b) {
                    (OscProbe::Start, b'8') => OscProbe::Code8,
                    (OscProbe::Code8, b';') => OscProbe::HyperParams,
                    (OscProbe::HyperParams, b';') => OscProbe::HyperUri,
                    (OscProbe::HyperParams, _) => OscProbe::HyperParams,
                    (OscProbe::HyperUri | OscProbe::HyperOpen, _) => OscProbe::HyperOpen,
                    _ => OscProbe::Other,
                };
            }
            let prev_state = self.state;
            self.state = match (self.state, b) {
                (_, 0x18 | 0x1a | 0x9c) => Ground, // CAN, SUB, ST
                (String { osc: true, .. }, 7) | (String { esc: true, .. }, b'\\') => Ground,
                (String { osc, .. }, _) => String {
                    osc,
                    esc: b == 0x1b,
                },
                (ApcStart, b'G') => {
                    self.kitty_header.clear();
                    self.degraded[usize::from(self.alternate)] = true;
                    KittyHeader
                }
                (KittyHeader, b';' | 0x1b) | (ApcStart, _) => String {
                    osc: false,
                    esc: b == 0x1b,
                },
                (Escape, b'_') | (_, 0x9f) => ApcStart,
                (_, 0x1b) => Escape,
                (Escape, b'[') | (_, 0x9b) => Csi,
                (Escape, b']') | (_, 0x9d) => {
                    self.osc_probe = OscProbe::Start;
                    String {
                        osc: true,
                        esc: false,
                    }
                }
                (Escape, b'P' | b'X' | b'^') | (_, 0x90 | 0x98 | 0x9e) => String {
                    osc: false,
                    esc: false,
                },
                (Escape, b'(') => Designate(0),
                (Escape, b')') => Designate(1),
                (Designate(slot), 0x30..=0x7e) => {
                    self.charsets.sets[slot] = b;
                    Ground
                }
                (Escape | Intermediate | Designate(_), 0x20..=0x2f) => Intermediate,
                (Escape | Intermediate, 0x30..=0x7e) | (Csi, 0x40..=0x7e) => Ground,
                (s, _) => s,
            };
            if matches!(prev_state, String { osc: true, .. })
                && matches!(self.state, Ground)
                && matches!(b, 7 | b'\\' | 0x9c)
                && matches!(self.osc_probe, OscProbe::HyperUri | OscProbe::HyperOpen)
            {
                self.modes.hyperlink = matches!(self.osc_probe, OscProbe::HyperOpen);
                if self.modes.hyperlink {
                    self.degraded[usize::from(self.alternate)] = true;
                }
                notify(idx + 1, self, Event::Hyperlink);
            }
            if !matches!(self.state, String { osc: true, .. }) {
                self.osc_probe = OscProbe::Idle;
            }
            match self.state {
                Escape => {
                    esc_idx = Some(idx);
                    csi_start = None;
                }
                Csi => {
                    if matches!(prev_state, Escape) && b == b'[' {
                        csi_start = esc_idx.take();
                    } else if b == 0x9b {
                        self.csi.clear();
                        csi_start = Some(idx);
                        esc_idx = None;
                    }
                }
                _ => {
                    esc_idx = None;
                    csi_start = None;
                }
            }
        }
        self.clear_if_ready(bytes.len(), &mut notify);
        rang
    }
}

fn strip_sync_param(params: &[u8]) -> Option<Vec<u8>> {
    let mut kept = params
        .split(|&c| c == b';')
        .filter(|&p| p != b"2026")
        .peekable();
    kept.peek()?;
    let mut out = Vec::with_capacity(params.len() + 4);
    out.extend_from_slice(b"\x1b[?");
    let mut first = true;
    for param in kept {
        if !first {
            out.push(b';');
        }
        first = false;
        out.extend_from_slice(param);
    }
    out.push(b'l');
    Some(out)
}

fn decimal(digits: &[u8]) -> u16 {
    digits.iter().fold(0u16, |n, c| {
        n.saturating_mul(10).saturating_add(u16::from(c - b'0'))
    })
}

fn parse_u16_or(digits: &[u8], default: u16) -> u16 {
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return default;
    }
    decimal(digits)
}

/// Detect SGR attributes that `vt100 0.18.1` cannot losslessly preserve when
/// restoring cells covered by a text overlay.
fn sgr_degrades_restoration(params: &[u8]) -> bool {
    let mut iter = params.split(|&c| c == b';');
    while let Some(part) = iter.next() {
        match part {
            b"38" | b"48" => match iter.next() {
                Some(b"5") => {
                    let _ = iter.next();
                }
                Some(b"2") => {
                    let _ = iter.next();
                    let _ = iter.next();
                    let _ = iter.next();
                }
                _ => {}
            },
            // Blink, conceal, strike, double underline, framing, overline,
            // underline color and super/subscript aren't vt100 cell flags.
            b"5" | b"6" | b"8" | b"9" | b"21" | b"51" | b"52" | b"53" | b"58" | b"73" | b"74" => {
                return true
            }
            p if p.starts_with(b"58:") => return true,
            p if p.starts_with(b"4:") => {
                if !matches!(p, b"4:0" | b"4:1") {
                    return true;
                }
            }
            p if p.starts_with(b"38:2:") || p.starts_with(b"48:2:") => {
                // `vt100` parses 5-part `38:2:r:g:b` (4 colons) but drops 6-part `38:2:cs:r:g:b` (5+ colons).
                if p.iter().filter(|&&b| b == b':').count() >= 5 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Fast tail check for a completed synchronized update (`CSI ? ... 2026 ... l`),
/// optionally followed by a cursor visibility toggle. Used only as a latency
/// hint to flush `batch` early; full parsing still runs in `relay_modes`.
pub(crate) fn ends_with_sync_end(mut bytes: &[u8]) -> bool {
    for suffix in [b"\x1b[?25h".as_slice(), b"\x1b[?25l".as_slice()] {
        if let Some(rest) = bytes.strip_suffix(suffix) {
            bytes = rest;
            break;
        }
    }
    let Some(body) = bytes.strip_suffix(b"l") else {
        return false;
    };
    let tail = &body[body.len().saturating_sub(32)..];
    let Some(pos) = tail.iter().rposition(|&b| b == b'?') else {
        return false;
    };
    let prefix = &tail[..pos];
    if !(prefix.ends_with(b"\x1b[") || prefix.ends_with(&[0x9b])) {
        return false;
    }
    let params = &tail[pos + 1..];
    !params.is_empty()
        && params.iter().all(|&b| b.is_ascii_digit() || b == b';')
        && params.split(|&b| b == b';').any(|p| p == b"2026")
}

#[cfg(test)]
mod tests {
    use super::Boundary;

    #[test]
    fn text_can_share_an_upload_but_a_child_graphics_sequence_must_interrupt_it() {
        let mut b = Boundary::default();
        b.feed(b"echo\r\n\x1b[2;1Heditor");
        assert!(b.can_draw() && !b.graphics_command);
        b.feed(b"\x1b");
        assert!(!b.can_draw());
        b.feed(b"_Ga=t,i=42,m=0;AAAA\x1b\\");
        assert!(b.can_draw() && b.graphics_command);
        b.feed(b"more text");
        assert!(b.can_draw() && !b.graphics_command);
        b.feed(b"\x1bPqchild sixel\x1b\\");
        assert!(b.can_draw() && b.graphics_command);
    }

    #[test]
    fn defers_overlay_across_chunked_uploads_and_child_transactions() {
        for (open, close) in [
            (
                b"\x1b_Ga=T,i=12,m=1;abcd\x1b\\".as_slice(),
                b"\x1b_Gm=0;efgh\x1b\\".as_slice(),
            ),
            (b"\x1b_Ga=t,m=1;abcd\x1b\\", b"\x1b_Ga=d,d=A\x1b\\"),
            (b"\x1b[?2026h", b"\x1b[?2026l"),
            (b"\x1b7", b"\x1b8"),
        ] {
            let mut b = Boundary::default();
            b.feed(b"\x1b[?1049h");
            for byte in open {
                b.feed(&[*byte]);
                assert!(!b.can_draw());
            }
            assert!(b.ready());
            for (index, byte) in close.iter().enumerate() {
                b.feed(&[*byte]);
                assert_eq!(b.can_draw(), index + 1 == close.len());
            }
        }
    }

    #[test]
    fn only_ready_after_final_byte() {
        for seq in [
            &b"\x1b[?25l"[..],
            b"\x1b[1;2 q",
            b"\x1b(B",
            b"\x1b#8",
            b"\x1b7",
            b"\x1b]0;title\x07",
            b"\x1b]0;t\x1b\\",
            b"\x1bPq\x07abc\x1b\\",
            b"\x9b31m",
            b"\x9fabc\x9c",
            b"\x9d\xc3\x9c\x07",
            "¢".as_bytes(),
            "界".as_bytes(),
            "🦀".as_bytes(),
        ] {
            let mut boundary = Boundary::default();
            assert!(boundary.ready());
            for (i, b) in seq.iter().enumerate() {
                boundary.feed(std::slice::from_ref(b));
                assert_eq!(boundary.ready(), i + 1 == seq.len(), "{seq:?} at {i}");
            }
        }
    }

    #[test]
    fn bell_is_distinct_from_a_control_string_terminator() {
        for seq in [
            b"\x1b]2;title\x07".as_slice(),
            b"\x1bPq\x07\x1b\\",
            b"\x9dtitle\x07",
        ] {
            for split in 0..=seq.len() {
                let mut b = Boundary::default();
                assert!(!b.feed(&seq[..split]));
                assert!(!b.feed(&seq[split..]));
                assert!(b.feed(b"x\x07y"));
            }
        }
    }

    #[test]
    fn tracks_child_screen_across_reads_and_ignores_control_strings() {
        let mut boundary = Boundary::default();
        for byte in b"\x1b[?25;1049h" {
            boundary.feed(&[*byte]);
        }
        assert!(boundary.alternate);
        boundary.feed(b"\x1b]0;\x1b[?1049l\x07");
        assert!(boundary.alternate);
        boundary.feed(b"\x1b[?1049l");
        assert!(!boundary.alternate);
        assert!(boundary.screen_selected);
        boundary.feed(b"prompt");
        assert!(!boundary.screen_selected);
        boundary.feed(b"\x1b[?47h\x1b[?47l");
        assert!(!boundary.alternate);
        assert!(boundary.screen_selected);
    }

    #[test]
    fn interrupted_input_resynchronizes() {
        let mut b = Boundary::default();
        b.feed(b"plain\xe2\x1b[12\x18\x1b]title");
        b.feed(b"");
        assert!(!b.ready());
        b.feed(b"\x1a");
        assert!(b.ready());
        b.feed(b"\xf0\x1b[");
        assert!(!b.ready());
        b.feed(b"mtext");
        assert!(b.ready());
    }

    #[test]
    fn distinguishes_ordinary_edits_placement_disturbances_and_graphics_deletes() {
        let mut b = Boundary::default();
        b.feed(b"\x1b[?1049h");

        // Cursor movement, SGR, EL, plain text, UTF-8 containing 0x84/0x85/0x8d bytes,
        // and XTSMGRAPHICS (?..S) do not disturb Kitty placements.
        for benign in [
            b"\x1b[5;10Hhello\x1b[32m\x1b[K".as_slice(),
            "\u{2014}\u{2015}\u{201d}鲸鱼".as_bytes(),
            b"\x1b[?2;1;0S",
            b"\x1b[>0T",
        ] {
            b.feed(benign);
            assert!(!b.placement_disturbed, "{benign:?}");
            assert!(!b.graphics_deleted, "{benign:?}");
        }

        // Clearing and scrolling disturb placements without deleting uploaded image data.
        for disturb in [
            b"\x1b[2J".as_slice(),
            b"\x1b[J",
            b"\n",
            b"\x1bD",
            b"\x1bE",
            b"\x1bM",
            b"\x1b[S",
            b"\x1b[2T",
            b"\x1b[L",
            b"\x1b[3M",
        ] {
            b.feed(disturb);
            assert!(b.placement_disturbed, "{disturb:?}");
            assert!(!b.graphics_deleted, "{disturb:?}");
        }

        // Terminal resets and child Kitty deletes may drop uploaded pixel data.
        for delete in [b"\x1b_Ga=d,d=A\x1b\\".as_slice(), b"\x1bc", b"\x1b[!p"] {
            b.feed(delete);
            assert!(b.graphics_deleted, "{delete:?}");
        }
    }

    #[test]
    fn tracks_origin_mode_across_save_restore_and_alt_screen() {
        let mut b = Boundary::default();
        assert!(!b.origin_mode());
        b.feed(b"\x1b[?6h");
        assert!(b.origin_mode());
        b.feed(b"\x1b[?1049h");
        assert!(!b.origin_mode(), "alt screen starts with origin mode off");
        b.feed(b"\x1b[?6h\x1b7\x1b[?6l");
        assert!(!b.origin_mode());
        b.feed(b"\x1b8");
        assert!(b.origin_mode(), "DECRC restores origin mode");
        b.feed(b"\x1b[?1049l");
        assert!(
            b.origin_mode(),
            "leaving ?1049 restores primary origin mode"
        );
        b.feed(b"\x1b[?6l");
        assert!(!b.origin_mode());
    }

    #[test]
    fn tracks_child_modes_for_abrupt_teardown() {
        let mut b = Boundary::default();
        b.feed(b"\x1b[?25l\x1b[?1004h\x1b[?2004h\x1b[>4;2m\x1b[>1u\x1b[2;10r");
        let m = b.child_modes();
        assert!(m.cursor_hidden);
        assert!(m.focus_events);
        assert!(m.bracketed_paste);
        assert!(m.modify_other_keys);
        assert_eq!(m.kitty_keyboard_depth, [1, 0]);
        assert!(m.scroll_region[0]);

        b.feed(b"\x1b[?1049h\x1b[>5u\x1b[>1u\x1b[<1u");
        assert_eq!(b.child_modes().kitty_keyboard_depth, [1, 1]);

        b.feed(b"\x1b[?1049l\x1b[<u\x1b[>4;0m\x1b[?25h\x1b[?1004l\x1b[?2004l\x1b[r");
        let m = b.child_modes();
        assert!(!m.cursor_hidden);
        assert!(!m.focus_events);
        assert!(!m.bracketed_paste);
        assert!(!m.modify_other_keys);
        assert_eq!(m.kitty_keyboard_depth[0], 0);
        assert!(!m.scroll_region[0]);
    }

    #[test]
    fn split_keypad_and_wrap_modes_track_both_exit_and_detach() {
        let mut b = Boundary::default();
        b.feed(b"\x1b[?7l\x1b[?1;66;20");
        b.feed(b"31h");
        let modes = b.child_modes();
        assert!(modes.application_cursor && modes.application_keypad);
        assert!(modes.autowrap_disabled && modes.color_scheme_events);
        b.feed(b"\x1b[?1;2031l\x1b[?7h\x1b");
        b.feed(b">");
        assert_eq!(b.child_modes(), Default::default());
        b.feed(b"\x1b=\x1b[?1h\x1b[?7l\x1b[!p");
        assert_eq!(b.child_modes(), Default::default());
    }

    #[test]
    fn hyperlink_boundaries_keep_overlay_output_out_of_the_child_link() {
        let mut b = Boundary::default();
        b.feed(b"\x1b]8;;https://example.org\x1b");
        assert!(!b.can_draw());
        b.feed(b"\\linked");
        assert!(b.ready() && b.degraded() && b.child_modes().hyperlink);
        assert!(!b.can_draw());
        b.feed(b"\x1b]8;;\x07");
        assert!(b.can_draw() && b.degraded());
        b.feed(b"\x1b[2J");
        assert!(!b.degraded());
        b.feed(b"\x1b]8;;file:///tmp/foo\x07\x1bc");
        assert!(b.can_draw() && !b.degraded());
    }

    #[test]
    fn charset_state_follows_saved_cursors_and_protects_overlay_text() {
        let mut b = Boundary::default();
        b.feed(b"\x1b)0\x0e\x1b7\x0f");
        assert!(b.simple_writes());
        b.feed(b"\x1b8");
        let mut update = b"quick".to_vec();
        b.charsets.protect(&mut update);
        assert_eq!(update, b"\x1b)Bquick\x1b)0");
        assert!(!b.simple_writes());
        b.feed(b"\x1b[?1049h\x0f\x1b)B");
        assert!(b.child_modes().reset_charsets);
        b.feed(b"\x1b[?1049l");
        assert!(!b.simple_writes());
        b.feed(b"\x1bc");
        assert!(b.simple_writes());
        assert!(!b.child_modes().reset_charsets);
        b.feed(b"\x1b(A#");
        assert!(b.degraded());
    }

    #[test]
    fn non_absolute_writing_modes_disable_the_damage_fast_path() {
        let mut b = Boundary::default();
        for mode in ["4", "?6", "?69"] {
            b.feed(format!("\x1b[{mode}h").as_bytes());
            assert!(!b.simple_writes());
            b.feed(format!("\x1b[{mode}l").as_bytes());
            assert!(b.simple_writes());
        }
    }

    #[test]
    fn detects_lossy_alt_screen_sgr_and_osc8_without_false_positives_on_colors() {
        let mut b = Boundary::default();
        b.feed(b"\x1b[?1049h");
        // Standard 256/truecolor containing 9 or 58 as channel/index values must NOT degrade.
        b.feed(b"\x1b[38;5;9m\x1b[38;2;9;58;100m\x1b[48;2;58;9;12m\x1b[4:1m\x1b[38:2:9:58:1m");
        // Defensive closing OSC 8 reset without URI must NOT degrade.
        b.feed(b"\x1b]8;;\x1b\\");
        assert!(!b.degraded());

        for seq in [
            b"\x1b[4:3m".as_slice(),
            b"\x1b[58;2;255;0;0m",
            b"\x1b[58:2::255:0:0m",
            b"\x1b[9m",
            b"\x1b[53m",
            b"\x1b[8m",
            b"\x1b[38:2::255:0:0m",
            b"\x1b]8;;https://example.com\x07",
            b"\x1b]8;id=1;file:///tmp/a\x1b\\",
        ] {
            b.feed(b"\x1b[2J");
            assert!(!b.degraded());
            b.feed(seq);
            assert!(b.degraded(), "expected degradation for {seq:?}");
        }
        b.feed(b"\x1b[?1049l");
        assert!(!b.degraded());
    }

    #[test]
    fn detects_trailing_sync_end_sequences() {
        use super::ends_with_sync_end;
        assert!(ends_with_sync_end(b"\x1b[?2026hhello\x1b[?2026l"));
        assert!(ends_with_sync_end(b"frame\x1b[?25;2026l"));
        assert!(ends_with_sync_end(b"frame\x1b[?2026l\x1b[?25h"));
        assert!(ends_with_sync_end(b"frame\x1b[?2026l\x1b[?25l"));
        assert!(!ends_with_sync_end(b"frame\x1b[?2026h"));
        assert!(!ends_with_sync_end(b"frame\x1b[?2026lmore"));
        assert!(!ends_with_sync_end(b"frame\x1b[?25l"));
    }

    #[test]
    fn child_mouse_tracking_is_distinct_from_alternate_screen_and_resets_on_ris() {
        let mut b = Boundary::default();
        assert!(!b.child_mouse_tracking());
        b.feed(b"\x1b[?1049h");
        assert!(b.alternate());
        assert!(!b.child_mouse_tracking());

        b.feed(b"\x1b[?1002h\x1b[?1006h");
        assert!(b.child_mouse_tracking());
        assert_eq!(b.mouse.tracking, 1002);
        assert_eq!(b.mouse.encoding, 1006);

        let mut handoffs = 0;
        b.feed_with(b"\x1bc", |_, _, event| {
            if matches!(event, super::Event::MouseHandoff) {
                handoffs += 1;
            }
        });
        assert_eq!(handoffs, 1);
        assert!(!b.alternate());
        assert!(b.screen_selected);
        assert!(!b.child_mouse_tracking());
        assert_eq!(b.mouse.tracking, 0);
        assert_eq!(b.mouse.encoding, 0);
    }
}
