//! OSC 8 is independent of SGR. Keep link ownership alongside the text grid
//! so erasing, scrolling or overwriting even *identical* text moves it too.
use std::{collections::VecDeque, num::NonZeroU16};
use vt100::{Cell, Color, Parser};

pub(super) const CLOSE: &[u8] = b"\x1b]8;;\x1b\\";
const MAX_LINKS: usize = 256;

// Only replay complete, printable OSC 8 payloads. The vte parser used by
// vt100 splits on every semicolon and may truncate at 16 parameters.
pub(super) fn open_sequence(params: &[u8], uri: &[&[u8]]) -> Option<Vec<u8>> {
    if uri.is_empty() || uri == [b""] || uri.len() + 2 >= 16 {
        return None;
    }
    let len = params.len() + uri.iter().map(|s| 1 + s.len()).sum::<usize>();
    if len > 1024 {
        return None;
    }
    let mut out = Vec::with_capacity(len + 6);
    out.extend_from_slice(params);
    for field in uri {
        out.push(b';');
        out.extend_from_slice(field);
    }
    if std::str::from_utf8(&out)
        .ok()?
        .chars()
        .any(char::is_control)
    {
        return None;
    }
    Some([b"\x1b]8;", out.as_slice(), b"\x1b\\"].concat())
}

pub(super) struct Links {
    pub(super) grid: Parser,
    active: bool,
    // Consecutive, never reused IDs. Eviction loses the oldest link rather
    // than pointing existing cells at a new URL.
    recent: VecDeque<Vec<u8>>,
    last: u32,
}

impl Links {
    pub(super) fn new(screen: &vt100::Screen) -> Self {
        let mut grid = Parser::new(NonZeroU16::MIN, NonZeroU16::MIN, 0);
        // Retain the cursor, scroll region and pending wrap on both screens,
        // but never treat existing RGB colors as link IDs.
        *grid.screen_mut() = screen.clone();
        if screen.alternate_screen() {
            grid.process(b"\x1b[0m\x1b[2J\x1b[?47l\x1b[2J\x1b[?47h");
        } else {
            grid.process(b"\x1b[0m\x1b[2J\x1b[?47h\x1b[2J\x1b[?47l");
        }
        Self {
            grid,
            active: false,
            recent: VecDeque::new(),
            last: 0,
        }
    }

    pub(super) fn resize(&mut self, rows: NonZeroU16, cols: NonZeroU16) {
        self.grid.set_size(rows, cols);
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.grid.process(bytes);
    }

    pub(super) fn set(&mut self, link: Option<Vec<u8>>) {
        let Some(open) = link.filter(|_| self.last < 0xff_ffff) else {
            self.active = false;
            self.restore_pen();
            return;
        };
        if self.recent.len() == MAX_LINKS {
            self.recent.pop_front();
        }
        self.recent.push_back(open);
        self.last += 1;
        self.active = true;
        self.restore_pen();
    }

    // DECRC restores SGR colors from the child's save slot. Reassert
    // link ownership so an arbitrary saved RGB value cannot select a URL.
    pub(super) fn restore_pen(&mut self) {
        if !self.active {
            self.grid.process(b"\x1b[0m");
            return;
        }
        let [_, r, g, b] = self.last.to_be_bytes();
        self.grid
            .process(format!("\x1b[38;2;{r};{g};{b}m").as_bytes());
    }

    pub(super) fn get(&self, y: u16, x: u16, text: &Cell) -> Option<&[u8]> {
        let cell = self.grid.screen().cell(y, x)?;
        if !text.has_contents() || cell.contents() != text.contents() {
            return None;
        }
        let Color::Rgb(r, g, b) = cell.fgcolor() else {
            return None;
        };
        let id = u32::from_be_bytes([0, r, g, b]);
        let age = self.last.checked_sub(id)? as usize;
        self.recent
            .get(self.recent.len().checked_sub(age + 1)?)
            .map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{clear_span, Screen};

    #[test]
    fn invalid_oversized_or_truncated_targets_are_never_replayed() {
        assert!(open_sequence(b"", &[b""]).is_none());
        assert!(open_sequence(b"id=\x07", &[b"file:///tmp"]).is_none());
        assert!(open_sequence(b"", &[b"test\x1b\\\x1b[2J"]).is_none());
        assert!(open_sequence(b"", &[b"test\xff"]).is_none());
        assert!(open_sequence(b"", &[&[b'a'; 1025]]).is_none());
        assert!(open_sequence(b"", &[b"field".as_slice(); 14]).is_none());
    }

    #[test]
    fn eviction_does_not_retarget_old_cells() {
        let mut screen = Screen::new(3, 24, (1, 1)).unwrap();
        screen.feed(b"\x1b]8;;https://old.example\x07A\x1b]8;;\x07");
        for id in 1..=MAX_LINKS {
            screen.feed(
                format!("\x1b[1;2H\x1b]8;;https://example.org/{id}\x07B\x1b]8;;\x07").as_bytes(),
            );
        }
        let mut out = Vec::new();
        clear_span(Some(&screen), 1, 1, 1, &mut out);
        assert!(!out.contains(&b']'));
        out.clear();
        clear_span(Some(&screen), 2, 1, 1, &mut out);
        assert!(String::from_utf8(out)
            .unwrap()
            .contains(&format!("https://example.org/{MAX_LINKS}")));
    }
}
