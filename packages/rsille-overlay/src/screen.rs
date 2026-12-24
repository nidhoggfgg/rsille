//! The child's visible text, independent of anything drawn over it.
mod links;
use crate::boundary::{Boundary, Event};
use links::Links;
use rsille_render::area::{Area, Size};
use std::{io::Write, num::NonZeroU16};
use vt100::{Cell, Color, Parser};

/// A child-supplied OSC 8 hyperlink on the visible grid.
/// Both fields are untrusted text, without terminal escape sequences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hyperlink<'a> {
    /// The optional parameters before the URI, e.g. `id=1`.
    pub params: &'a str,
    /// The complete URI as printed, without percent decoding.
    pub uri: &'a str,
}

/// A terminal emulator fed with the child's output, without scrollback.
pub struct Screen {
    parser: Parser<CommandOutput>,
    boundary: Boundary,
    links: Option<Box<Links>>,
    generation: u64,
}

// Zero-based rows. An OSC 133 C/D pair travels with the child bytes, even
// when an entire command and the following prompt arrive in the same read.
#[derive(Default)]
struct CommandOutput {
    history: bool,
    link: Option<String>,
    at_prompt: bool,
    scrolled_rows: u64,
    first: Option<u16>,
    end: Option<u16>,
}

impl vt100::Callbacks for CommandOutput {
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        if self.history {
            return; // History does not need command marks or a link overlay.
        }
        if let [b"8", params, uri @ ..] = params {
            self.link = links::open_sequence(params, uri);
            return;
        }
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
        if !self.history && !alternate {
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
        let mut screen = Self::with_scrollback(rows, cols, 0);
        screen
            .parser
            .process(format!("\x1b[{row};{col}H").as_bytes());
        Some(screen)
    }

    pub(super) fn with_scrollback(rows: NonZeroU16, cols: NonZeroU16, capacity: usize) -> Self {
        let callbacks = CommandOutput {
            history: capacity != 0,
            ..CommandOutput::default()
        };
        Self {
            parser: Parser::new_with_callbacks(rows, cols, capacity, callbacks),
            boundary: Boundary::default(),
            links: None,
            generation: 0,
        }
    }

    pub(super) fn grid_mut(&mut self) -> &mut vt100::Screen {
        self.parser.screen_mut()
    }

    /// Returns false when the new size is unsupported; drop the screen then.
    pub fn resize(&mut self, rows: u16, cols: u16) -> bool {
        let Some((rows, cols)) = dimensions(rows, cols) else {
            return false;
        };
        self.parser.set_size(rows, cols);
        if let Some(links) = &mut self.links {
            links.resize(rows, cols);
        }
        let marks = self.parser.callbacks_mut();
        // The session clears the resized viewport. Fresh output of a command
        // still running can start from its top; old prompt bounds are gone.
        marks.first = (marks.first.is_some() && marks.end.is_none()).then_some(0);
        marks.end = None;
        true
    }

    /// Apply child output.
    pub fn feed(&mut self, bytes: &[u8]) {
        // vt100 drops OSC 8. Once the first link appears, mirror cell
        // movement and writes with link IDs in place of SGR colors.
        let mut start = 0;
        let mut link_start = 0;
        self.boundary
            .feed_with(bytes, |end, state, event| match event {
                Event::Reset => {
                    self.generation = self.generation.wrapping_add(1);
                    self.links = None;
                    self.parser.callbacks_mut().link = None;
                }
                Event::ScreenChange(mode) => {
                    self.generation = self.generation.wrapping_add(1);
                    select_screen(
                        &mut self.parser,
                        &bytes[start..end],
                        mode,
                        state.alternate(),
                    );
                    start = end;
                    if let Some(links) = &mut self.links {
                        select_screen(
                            &mut links.grid,
                            &bytes[link_start..end],
                            mode,
                            state.alternate(),
                        );
                        links.restore_pen();
                        link_start = end;
                    }
                }
                Event::RestorePen => {
                    if let Some(links) = &mut self.links {
                        links.feed(&bytes[link_start..end]);
                        links.restore_pen();
                        link_start = end;
                    }
                }
                Event::DecGraphic(ch) => {
                    let mut buf = [0; 4];
                    let glyph = ch.encode_utf8(&mut buf).as_bytes();
                    self.parser.process(&bytes[start..end - 1]);
                    self.parser.process(glyph);
                    start = end;
                    if let Some(links) = &mut self.links {
                        links.feed(&bytes[link_start..end - 1]);
                        links.feed(glyph);
                        link_start = end;
                    }
                }
                Event::Sgr => {
                    // vt100 understands 4 and 24, but ignores 4:1 and 4:0.
                    // Cancel the unfinished CSI even if it began in a previous read.
                    let params = state.sgr_params();
                    if params.windows(2).any(|p| p == b"4:") && params.len() < 128 {
                        self.parser.process(&bytes[start..end - 1]);
                        self.parser.process(b"\x18\x1b[");
                        for (idx, part) in params.split(|&b| b == b';').enumerate() {
                            if idx != 0 {
                                self.parser.process(b";");
                            }
                            self.parser.process(match part {
                                b"4:1" => b"4",
                                b"4:0" => b"24",
                                _ => part,
                            });
                        }
                        self.parser.process(b"m");
                        start = end;
                    }
                    if let Some(links) = &mut self.links {
                        links.feed(&bytes[link_start..end - 1]);
                        links.feed(b"\x18"); // cancel just the SGR on the ID grid
                        link_start = end;
                    }
                }
                Event::Hyperlink => {
                    self.parser.process(&bytes[start..end]);
                    start = end;
                    if let Some(links) = &mut self.links {
                        links.feed(&bytes[link_start..end]);
                    }
                    link_start = end;
                    let link = self.parser.callbacks_mut().link.take();
                    if link.is_some() && self.links.is_none() {
                        self.links = Some(Box::new(Links::new(self.parser.screen())));
                    }
                    if let Some(links) = &mut self.links {
                        links.set(link);
                    }
                }
                _ => {}
            });
        self.parser.process(&bytes[start..]);
        if let Some(links) = &mut self.links {
            links.feed(&bytes[link_start..]);
        }
    }

    /// Append a physical scroll after child output and replay it on this grid.
    /// In-band prompt/exec marks keep buffered command output in PTY order.
    pub(super) fn reserve_prompt_rows(&mut self, margin: u16, out: &mut Vec<u8>) {
        let grid = self.grid();
        let (row, col) = grid.cursor_position();
        let (rows, cols) = grid.size();
        if !self.parser.callbacks().at_prompt || grid.alternate_screen() || col >= cols.get() {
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
        let screen = self.parser.screen();
        let cursor = screen.cursor_state_formatted();
        let attrs = screen.attributes_formatted();
        self.feed(erase);
        self.feed(cursor.as_bytes());
        self.feed(attrs.as_bytes());
    }

    /// The underlying emulator, for reading cells and contents.
    pub fn grid(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    /// The OSC 8 hyperlink at zero-based (row, column), including either
    /// half of a wide glyph. Returns None outside the screen and for cells
    /// without a retained link. At most 256 link openings are retained.
    /// Validate the scheme, authority and destination before using a URI.
    pub fn hyperlink_at(&self, row: u16, col: u16) -> Option<Hyperlink<'_>> {
        let links = self.links.as_ref()?;
        let cell = self.grid().cell(row, col)?;
        let (col, cell) = if cell.is_wide_continuation() {
            let left = col.checked_sub(1)?;
            (left, self.grid().cell(row, left)?)
        } else {
            (col, cell)
        };
        let open = links.get(row, col, cell)?;
        let (params, uri) = open
            .strip_prefix("\x1b]8;")?
            .strip_suffix("\x1b\\")?
            .split_once(';')?;
        Some(Hyperlink { params, uri })
    }

    /// Changes on a terminal reset or a switch between the primary and
    /// alternate screens. Compare within one screen instance to detect even
    /// a round trip that began and ended in the same output batch.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of rows scrolled off the main grid, for anchoring visible text across redraws.
    pub fn scrolled_rows(&self) -> u64 {
        self.parser.callbacks().scrolled_rows
    }

    /// Visible zero-based rows of the latest marked command. After it exits,
    /// exclude the row shared with its prompt, including unterminated output.
    pub fn command_rows(&self) -> Option<std::ops::Range<u16>> {
        let marks = self.parser.callbacks();
        let (row, _) = self.grid().cursor_position();
        let end = marks
            .end
            .map_or_else(|| row.saturating_add(1), |end| end.min(row));
        Some(marks.first?..end)
    }

    fn restore(&self, col: u16, row: u16, width: u16, out: &mut Vec<u8>) {
        let screen = self.parser.screen();
        let y = row - 1;
        let mut x = col - 1;
        let end = x.saturating_add(width);
        if screen.cell(y, x).is_some_and(Cell::is_wide_continuation) {
            x = x.saturating_sub(1);
        }
        let mut pen = None;
        let mut hyperlink = None;
        let mut next_col = None;
        while x < end {
            let Some(cell) = screen.cell(y, x) else { break };
            let mut after = x.saturating_add(if cell.is_wide() { 2 } else { 1 });
            let style = Style::from(cell);
            if cell.has_contents() || style != Style::default() {
                if next_col != Some(x) {
                    write!(out, "\x1b[{row};{}H", x + 1).unwrap();
                }
                if pen != Some(style) {
                    style.write(out);
                    pen = Some(style);
                }
                let next_link = self.links.as_ref().and_then(|links| links.get(y, x, cell));
                if next_link != hyperlink {
                    if hyperlink.is_some() {
                        out.extend_from_slice(links::CLOSE);
                    }
                    if let Some(open) = next_link {
                        out.extend_from_slice(open.as_bytes());
                    }
                    hyperlink = next_link;
                }
                if cell.has_contents() {
                    out.extend_from_slice(cell.contents().as_bytes());
                    next_col = Some(after);
                } else {
                    // A colored erase (e.g. a curses status bar) leaves
                    // empty cells, not printable spaces in the selection.
                    while after < end
                        && screen.cell(y, after).is_some_and(|c| {
                            !c.has_contents()
                                && !c.is_wide_continuation()
                                && Style::from(c) == style
                        })
                    {
                        after += 1;
                    }
                    write!(out, "\x1b[{}X", after - x).unwrap();
                    next_col = None; // ECH doesn't move the cursor.
                }
            }
            x = after;
        }
        if hyperlink.is_some() {
            out.extend_from_slice(links::CLOSE);
        }
        if pen.is_some_and(|style| style != Style::default()) {
            out.extend_from_slice(b"\x1b[0m");
        }
    }
}

// Switch only the shadow grids. vt100 0.18 ignores 1047 and gives each
// screen a separate cursor. In an xterm-style terminal the new grid inherits
// the current position, except when 1049l explicitly restores a saved cursor.
fn select_screen<C: vt100::Callbacks>(
    parser: &mut Parser<C>,
    bytes: &[u8],
    mode: u16,
    alternate: bool,
) {
    let (final_byte, prefix) = bytes.split_last().unwrap();
    parser.process(prefix);
    let (row, col) = parser.screen().cursor_position();
    parser.process(std::slice::from_ref(final_byte));
    match (mode, alternate) {
        (1047, true) => parser.process(b"\x1b[?47h"),
        (1047, false) => parser.process(b"\x1b[2J\x1b[?47l"),
        (1049, false) => return,
        _ => {}
    }
    parser.process(format!("\x1b[{};{}H", row + 1, col.saturating_add(1)).as_bytes());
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
        for (base, color) in [(30, self.fg), (40, self.bg)] {
            let prefix = base + 8;
            match color {
                Color::Default => (),
                Color::Idx(i @ 0..=7) => write!(out, ";{}", base + i).unwrap(),
                Color::Idx(i @ 8..=15) => write!(out, ";{}", base + 60 + (i - 8)).unwrap(),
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
    fn generation_tracks_resets_and_screen_round_trips_within_a_batch() {
        let mut screen = Screen::new(4, 40, (1, 1)).unwrap();
        let start = screen.generation();
        screen.feed(b"live text\x1b[2J");
        assert_eq!(screen.generation(), start);
        screen.feed(b"\x1b[?1049hother\x1b[?1049l");
        assert!(!screen.grid().alternate_screen());
        let after = screen.generation();
        assert_ne!(after, start);
        screen.feed(b"\x1bc");
        assert_ne!(screen.generation(), after);
    }

    #[test]
    fn restore_dec_graphics_and_colon_underline_across_reads() {
        for prefix in [b"".as_slice(), b"\x1b[?1049h"] {
            let mut s = Screen::new(4, 40, (1, 1)).unwrap();
            s.feed(prefix);
            for b in b"\x1b(0lqqk\x1b(Bq\x1b)0\x0exmj\x0fq\x1b[2;1H\x1b[31;4:1;1mline\x1b[4:0moff" {
                s.feed(&[*b]);
            }
            let mut restore = Vec::new();
            clear_span(Some(&s), 1, 1, 9, &mut restore);
            clear_span(Some(&s), 1, 2, 7, &mut restore);
            let mut terminal = Screen::new(4, 40, (1, 1)).unwrap();
            // Replay only the repair, without the child's charset selection.
            terminal.parser.process(&restore);
            let grid = terminal.grid();
            assert_eq!(grid.contents_between(0, 0, 0, 9), "┌──┐q│└┘q");
            let cell = grid.cell(1, 0).unwrap();
            assert!(cell.bold() && cell.underline());
            assert_eq!(cell.fgcolor(), Color::Idx(1));
            assert!(!grid.cell(1, 4).unwrap().underline());
        }
    }

    #[test]
    fn restore_clipped_osc8_links_with_styles_scrolling_and_overwrites() {
        let open = b"\x1b]8;id=42;https://example.org/a;b\x1b\\";
        let close = b"\x1b]8;;\x1b\\";
        for prefix in [b"".as_slice(), b"\x1b[?1049h", b"\x1b[?1047h"] {
            let mut screen = Screen::new(3, 40, (1, 1)).unwrap();
            screen.feed(prefix);
            screen.feed(b"\x1b[3;1Hplain ");
            for &b in open.iter().chain(b"AB\x1b[31mCD\x1b[0mEF").chain(close) {
                screen.feed(&[b]);
            }
            screen.feed(b" suffix\r\n");
            let restore = |s: &Screen, col, width| {
                let mut bytes = Vec::new();
                clear_span(Some(s), col, 2, width, &mut bytes);
                bytes
            };
            let out = restore(&screen, 8, 4);
            assert!(out.windows(open.len()).any(|s| s == open), "{out:?}");
            assert!(out.windows(close.len()).any(|s| s == close));
            assert!(out.windows(2).any(|s| s == b"CD"));
            for col in [1, 13] {
                assert!(!restore(&screen, col, 4).contains(&b']'));
            }
            // Replacing text with the very same glyphs must drop the old URL.
            screen.feed(b"\x1b[2;9HCD");
            assert!(!restore(&screen, 9, 2).contains(&b']'));
            assert!(restore(&screen, 11, 2).contains(&b']'));
            screen.feed(b"\x1b[2J");
            assert!(!restore(&screen, 1, 40).contains(&b']'));
        }
    }

    #[test]
    fn link_restore_handles_bel_termination_utf8_and_adjacent_links() {
        let mut screen = Screen::new(6, 40, (1, 1)).unwrap();
        screen.feed(
            "\x1b]8;;file:///tmp/测试\x07中\x1b]8;;https://example.org\x07B\x1b]8;;\x07C"
                .as_bytes(),
        );
        let mut out = Vec::new();
        clear_span(Some(&screen), 2, 1, 3, &mut out);
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("file:///tmp/测试\x1b\\中"), "{out:?}");
        assert!(out.contains("https://example.org\x1b\\B\x1b]8;;\x1b\\C"));
    }

    #[test]
    fn switch_inherits_the_physical_cursor_unless_1049_restores_it() {
        for mode in [47, 1047, 1049] {
            let mut screen = Screen::new(20, 80, (38, 16)).unwrap();
            for &byte in format!("\x1b[?{mode}hALT-MARK").as_bytes() {
                screen.feed(&[byte]);
            }
            let mut out = Vec::new();
            clear_span(Some(&screen), 38, 16, 8, &mut out);
            assert!(out.ends_with(b"ALT-MARK"), "mode {mode}");
            screen.feed(format!("\x1b[9;37H\x1b[?{mode}l").as_bytes());
            let position = if mode == 1049 { (15, 37) } else { (8, 36) };
            assert_eq!(screen.grid().cursor_position(), position, "mode {mode}");
        }
    }

    #[test]
    fn links_wrap_and_survive_screen_changes_without_moving_to_other_cells() {
        let mut screen = Screen::new(4, 6, (5, 1)).unwrap();
        screen.feed(b"\x1b]8;;https://example.org\x07ABCD\x1b]8;;\x07");
        screen.feed(b"\x1b[?1047h\x1b[HALT");
        let mut out = Vec::new();
        clear_span(Some(&screen), 1, 1, 6, &mut out);
        assert!(!out.contains(&b']'));
        screen.feed(b"\x1b[?1047l");
        for (row, expected) in [(1, "AB"), (2, "CD")] {
            out.clear();
            clear_span(Some(&screen), 1, row, 6, &mut out);
            let s = std::str::from_utf8(&out).unwrap();
            assert!(s.contains(&format!("https://example.org\x1b\\{expected}\x1b]8;;")));
        }
        screen.feed(b"\x1b]8;;https://stale.example.org\x07\x1bc\x1b8X");
        assert!(screen.links.is_none());
    }

    #[test]
    fn restoring_a_saved_pen_cannot_turn_an_rgb_color_into_a_link() {
        let mut screen = Screen::new(4, 20, (1, 1)).unwrap();
        screen.feed(b"\x1b[38;2;0;0;1m\x1b7\x1b[0m\x1b]8;;https://example.org\x07A\x1b]8;;\x07");
        screen.feed(b"\x1b8B");
        let mut out = Vec::new();
        clear_span(Some(&screen), 1, 1, 1, &mut out);
        assert!(!out.contains(&b']'));
    }

    #[test]
    fn alternate_screens_never_restore_primary_text_into_the_panel() {
        for mode in [47, 1047, 1049] {
            let mut screen = Screen::new(6, 40, (1, 1)).unwrap();
            screen.feed(b"\x1b[3;5HPRIMARY TEXT");
            for &byte in format!("\x1b[?25;{mode}h").as_bytes() {
                screen.feed(&[byte]);
            }
            assert!(screen.grid().alternate_screen(), "mode {mode}");
            assert!(!screen.grid().hide_cursor());
            let mut out = Vec::new();
            clear_span(Some(&screen), 5, 3, 12, &mut out);
            assert_eq!(out, b"\x1b[3;5H\x1b[12X", "mode {mode}");
            screen.feed(b"\x1b[3;5HALT");
            screen.feed(format!("\x1b[?{mode};25l").as_bytes());
            assert!(!screen.grid().alternate_screen());
            assert!(screen.grid().hide_cursor());
            assert!(screen.grid().contents().contains("PRIMARY TEXT"));
            if mode == 1047 {
                screen.feed(b"\x1b[?1047h");
                assert!(screen.grid().contents().trim().is_empty());
            }
        }
    }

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
        let at = |s: &Screen, x| s.grid().cell(2, x).unwrap().clone();
        for x in 3..10 {
            assert_eq!(at(&dest, x), at(&screen, x));
        }
        assert_eq!(at(&dest, 2).contents(), "+");
        assert_eq!(at(&dest, 10).contents(), "!");
    }

    #[test]
    fn erased_status_bar_cells_keep_their_color_without_trailing_spaces() {
        let mut screen = Screen::new(3, 20, (1, 1)).unwrap();
        screen.feed(b"\x1b[30;42mHeader\x1b[K\x1b[1;15H\x1b[90;106mOK");
        let mut out = Vec::new();
        clear_span(Some(&screen), 4, 1, 14, &mut out);
        assert!(out.windows(10).any(|w| w == b"\x1b[0;30;42m"));
        assert!(out.windows(4).any(|w| w == b"\x1b[8X"));
        let mut dest = Screen::new(3, 20, (1, 1)).unwrap();
        dest.feed(&out);
        for col in 3..17 {
            assert_eq!(dest.grid().cell(0, col), screen.grid().cell(0, col));
        }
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
        let before = screen.grid().cursor_position();
        screen.consume(b"\x1b[49m\x1b[2;2H\x1b[X");
        assert_eq!(screen.grid().cursor_position(), before);
        assert_eq!(screen.grid().fgcolor(), Color::Idx(2));
        assert_eq!(screen.grid().rows(0, 18).nth(1).unwrap(), "f od");
        assert!(!screen.resize(u16::MAX, u16::MAX));
    }
}
