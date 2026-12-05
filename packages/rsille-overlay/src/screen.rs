//! The child's visible text, independent of anything drawn over it.
use rsille_render::area::{Area, Size};
use std::{io::Write, num::NonZeroU16};
use vt100::{Cell, Color, Parser};

/// A terminal emulator fed with the child's output, without scrollback.
pub struct Screen(Parser<CommandOutput>);

// Zero-based rows. An OSC 133 C/D pair travels with the child bytes, even
// when an entire command and the following prompt arrive in the same read.
#[derive(Default)]
struct CommandOutput {
    at_prompt: bool,
    scrolled_rows: u64,
    first: Option<u16>,
    end: Option<u16>,
}

impl vt100::Callbacks for CommandOutput {
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        if screen.alternate_screen() {
            return;
        }
        let (row, col) = screen.cursor_position();
        match params {
            [b"133", b"A", ..] => self.at_prompt = true,
            [b"133", b"C", ..] => {
                self.at_prompt = false;
                self.first = Some(row.saturating_add(u16::from(col != 0)));
                self.end = None;
            }
            [b"133", b"D", ..] if self.end.is_none() => self.end = Some(row),
            _ => {}
        }
    }

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate: bool) {
        if !alternate {
            self.scrolled_rows += 1;
            for row in [&mut self.first, &mut self.end].into_iter().flatten() {
                *row = row.saturating_sub(1);
            }
        }
    }
}

impl Screen {
    /// A blank grid with the cursor at one-based `(col, row)`. `None` for an
    /// empty grid or one larger than 256 Ki cells.
    pub fn new(rows: u16, cols: u16, (col, row): (u16, u16)) -> Option<Self> {
        let (rows, cols) = dimensions(rows, cols)?;
        let mut parser = Parser::new_with_callbacks(rows, cols, 0, CommandOutput::default());
        parser.process(format!("\x1b[{row};{col}H").as_bytes());
        Some(Self(parser))
    }

    /// Returns false when the new size is unsupported; drop the screen then.
    pub fn resize(&mut self, rows: u16, cols: u16) -> bool {
        let Some((rows, cols)) = dimensions(rows, cols) else {
            return false;
        };
        self.0.set_size(rows, cols);
        let marks = self.0.callbacks_mut();
        // The session clears the resized viewport. Fresh output of a command
        // still running can start from its top; old prompt bounds are gone.
        marks.first = (marks.first.is_some() && marks.end.is_none()).then_some(0);
        marks.end = None;
        true
    }

    /// Apply child output.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.0.process(bytes);
    }

    /// Append a physical scroll after child output and replay it on this grid.
    /// In-band prompt/exec marks keep buffered command output in PTY order.
    pub(super) fn reserve_prompt_rows(&mut self, margin: u16, out: &mut Vec<u8>) {
        let grid = self.grid();
        let (row, col) = grid.cursor_position();
        let (rows, cols) = grid.size();
        if !self.0.callbacks().at_prompt || grid.alternate_screen() || col >= cols.get() {
            // An explicit cursor move would cancel a pending right-edge wrap.
            return;
        }
        let available = rows.get() - 1 - row;
        if available >= margin {
            return;
        }
        // Keep the start of a long, soft-wrapped input accessible to its editor.
        let mut first = row;
        while first > 0 && grid.row_wrapped(first - 1) {
            first -= 1;
        }
        let shift = (margin - available).min(first);
        if shift == 0 {
            return;
        }
        let start = out.len();
        write!(out, "\x1b[{};1H", rows.get()).unwrap();
        out.extend(std::iter::repeat_n(b'\n', usize::from(shift)));
        write!(out, "\x1b[{};{}H", row + 1 - shift, col + 1).unwrap();
        self.feed(&out[start..]);
    }

    /// Apply bytes the overlay deliberately wrote into the child's grid (for
    /// example erasing a character), keeping the child's cursor and pen.
    // Do not disturb the child's DECSC save slot by injecting another
    // save/restore pair here.
    pub fn consume(&mut self, erase: &[u8]) {
        let screen = self.0.screen();
        let cursor = screen.cursor_state_formatted();
        let attrs = screen.attributes_formatted();
        self.feed(erase);
        self.feed(cursor.as_bytes());
        self.feed(attrs.as_bytes());
    }

    /// The underlying emulator, for reading cells and contents.
    pub fn grid(&self) -> &vt100::Screen {
        self.0.screen()
    }

    /// Number of rows scrolled off the main grid, for anchoring visible text across redraws.
    pub fn scrolled_rows(&self) -> u64 {
        self.0.callbacks().scrolled_rows
    }

    /// Visible zero-based rows of the latest marked command. After it exits,
    /// exclude the row shared with its prompt, including unterminated output.
    pub fn command_rows(&self) -> Option<std::ops::Range<u16>> {
        let marks = self.0.callbacks();
        let (row, _) = self.grid().cursor_position();
        let end = marks
            .end
            .map_or_else(|| row.saturating_add(1), |end| end.min(row));
        Some(marks.first?..end)
    }

    fn restore(&self, col: u16, row: u16, width: u16, out: &mut Vec<u8>) {
        let screen = self.0.screen();
        let y = row - 1;
        let mut x = col - 1;
        let end = x.saturating_add(width);
        if screen.cell(y, x).is_some_and(Cell::is_wide_continuation) {
            x = x.saturating_sub(1);
        }
        let mut pen = None;
        let mut next_col = None;
        while x < end {
            let Some(cell) = screen.cell(y, x) else { break };
            let after = x.saturating_add(if cell.is_wide() { 2 } else { 1 });
            let style = Style::from(cell);
            if cell.has_contents() || style != Style::default() {
                if next_col != Some(x) {
                    write!(out, "\x1b[{row};{}H", x + 1).unwrap();
                }
                if pen != Some(style) {
                    style.write(out);
                    pen = Some(style);
                }
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                out.extend_from_slice(text.as_bytes());
                next_col = Some(after);
            }
            x = after;
        }
        if pen.is_some_and(|style| style != Style::default()) {
            out.extend_from_slice(b"\x1b[0m");
        }
    }
}

// vt100 uses 32 bytes per cell. Bound each grid to 8 MiB even if the
// PTY advertises unrealistic dimensions. No scrollback is retained.
pub(crate) fn dimensions(rows: u16, cols: u16) -> Option<(NonZeroU16, NonZeroU16)> {
    if usize::from(rows) * usize::from(cols) > 256 * 1024 {
        return None;
    }
    Some((NonZeroU16::new(rows)?, NonZeroU16::new(cols)?))
}

/// Clear `width` cells from one-based `(col, row)` and repaint the child's text there.
pub fn clear_span(screen: Option<&Screen>, col: u16, row: u16, width: u16, out: &mut Vec<u8>) {
    write!(out, "\x1b[{row};{col}H\x1b[{width}X").unwrap();
    if let Some(screen) = screen {
        screen.restore(col, row, width, out);
    }
}

/// Clear a zero-based area clipped to the viewport, restoring the child's text.
pub fn erase_area(area: Area, cols: u16, rows: u16, screen: Option<&Screen>, out: &mut Vec<u8>) {
    let viewport = Area::from(Size::from((cols, rows)));
    let Some(visible) = area.clamp_to(&viewport) else {
        return;
    };
    let col = visible.x() + 1;
    let width = visible.width();
    out.extend_from_slice(b"\x1b[0m");
    for y in visible.y()..visible.y() + visible.height() {
        clear_span(screen, col, y + 1, width, out);
    }
}

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
struct Style {
    fg: Color,
    bg: Color,
    modes: [bool; 5],
}

impl From<&Cell> for Style {
    fn from(c: &Cell) -> Self {
        Self {
            fg: c.fgcolor(),
            bg: c.bgcolor(),
            modes: [c.bold(), c.dim(), c.italic(), c.underline(), c.inverse()],
        }
    }
}

impl Style {
    fn write(self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\x1b[0");
        for (enabled, code) in self.modes.into_iter().zip([1, 2, 3, 4, 7]) {
            if enabled {
                write!(out, ";{code}").unwrap();
            }
        }
        for (prefix, color) in [(38, self.fg), (48, self.bg)] {
            match color {
                Color::Default => (),
                Color::Idx(i) => write!(out, ";{prefix};5;{i}").unwrap(),
                Color::Rgb(r, g, b) => write!(out, ";{prefix};2;{r};{g};{b}").unwrap(),
            }
        }
        out.push(b'm');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redraws_only_the_clipped_span_including_wide_glyphs_and_styled_blanks() {
        let mut screen = Screen::new(6, 30, (4, 3)).unwrap();
        screen.feed("鲸e\u{301}\x1b[1;3;4;7;38;2;12;34;56;48;5;23mab".as_bytes());
        screen.feed(b"\x1b[2X\x1b[0m\x1b[3;11H!");
        let mut dest = Screen::new(6, 30, (1, 1)).unwrap();
        dest.feed(b"\x1b[3;1H+++XXXXXXX!");
        let mut out = Vec::new();
        clear_span(Some(&screen), 5, 3, 6, &mut out);
        dest.feed(&out);
        let at = |s: &Screen, x| s.0.screen().cell(2, x).unwrap().clone();
        for x in 3..8 {
            assert_eq!(at(&dest, x), at(&screen, x));
        }
        for x in 8..10 {
            assert_eq!(Style::from(&at(&dest, x)), Style::from(&at(&screen, x)));
        }
        assert_eq!(at(&dest, 2).contents(), "+");
        assert_eq!(at(&dest, 10).contents(), "!");
    }

    #[test]
    fn oversized_prompt_margin_preserves_wraps_and_the_editable_line() {
        let mut screen = Screen::new(4, 6, (1, 3)).unwrap();
        screen.feed(b"\x1b]133;A\x07$ 1234");
        let mut out = Vec::new();
        screen.reserve_prompt_rows(3, &mut out);
        assert!(out.is_empty(), "keep the pending right-edge wrap");
        screen.feed(b"5");
        screen.reserve_prompt_rows(0, &mut out);
        assert!(out.is_empty());
        screen.reserve_prompt_rows(u16::MAX, &mut out);
        assert_eq!(screen.grid().cursor_position(), (1, 1));
        assert_eq!(screen.grid().contents().trim_end(), "$ 12345");
        assert_eq!(screen.scrolled_rows(), 2);
        out.clear();
        screen.reserve_prompt_rows(u16::MAX, &mut out);
        assert!(out.is_empty(), "keep the wrapped command visible");
    }

    #[test]
    fn shell_scroll_alternate_resize_and_meals_preserve_the_current_text() {
        let mut screen = Screen::new(4, 20, (1, 3)).unwrap();
        screen.feed(b"food\r\nnext\r\n");
        screen.feed(b"\x1b[?1049h\x1b[Halt\x1b[?1049l");
        screen.resize(4, 18);
        screen.feed(b"\x1b[32m");
        let before = screen.0.screen().cursor_position();
        screen.consume(b"\x1b[49m\x1b[2;2H\x1b[X");
        assert_eq!(screen.0.screen().cursor_position(), before);
        assert_eq!(screen.0.screen().fgcolor(), Color::Idx(2));
        assert_eq!(screen.0.screen().rows(0, 18).nth(1).unwrap(), "f od");
        assert!(!screen.resize(u16::MAX, u16::MAX));
    }
}
