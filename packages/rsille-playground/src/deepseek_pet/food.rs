//! Food comes from the child's visible output or the echoed end of a prompt.
use rsille::render::{area::Area, raster_output::CellPixels};
use rsille_overlay::boundary::Boundary;

type Cell = (u16, u16); // one-based terminal coordinates

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TreatState {
    Carried, // Follows the pointer after choosing food from the menu.
    Dragging,
    Placed,
}

#[derive(Clone, Copy)]
pub struct Treat {
    pub cell: Cell,
    pub state: TreatState,
}

/// Tracks a meal independently of how the pet reaches the character.
#[derive(Default)]
pub struct Foraging {
    pub target: Option<Cell>,
    pub hunger: u16,
    full: u16,
}

impl Foraging {
    pub fn tick(&mut self) -> Option<Cell> {
        self.hunger = self.hunger.saturating_add(1);
        self.full = self.full.saturating_sub(1);
        self.target.filter(|_| self.full == 0 && self.hunger >= 30)
    }

    pub fn eat(&mut self) -> Option<Cell> {
        self.fill_up();
        self.target.take()
    }

    pub fn fill_up(&mut self) {
        self.full = 120;
        self.hunger = 0;
    }
}

/// The original single-cell bite is also used in a full-screen editor.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Bite {
    #[default]
    Cell,
    Output {
        first: u16,
        last: u16,
    },
    Input(u8),
}

/// Select among the echoed prompt tail and all visible rows of command output.
/// Compare distances in pixels so tall terminal cells count appropriately.
pub fn nearest_food(
    screen: &rsille_overlay::Screen,
    output: Option<std::ops::Range<u16>>,
    input: Option<(Cell, Bite)>,
    mouth: Cell,
    pixels: CellPixels,
    reach: Area,
) -> Option<(Cell, Bite)> {
    let distance = |(x, y): Cell| {
        let dx = u64::from(x.abs_diff(mouth.0)) * u64::from(pixels.width.max(1));
        let dy = u64::from(y.abs_diff(mouth.1)) * u64::from(pixels.height.max(1));
        (dx * dx).saturating_add(dy * dy)
    };
    let mut best = input.filter(|&((x, y), _)| {
        reach.contains_area(&Area::new((x - 1, y - 1).into(), (1, 1).into()))
    });
    let grid = screen.grid();
    let mut limit = best.map_or(u64::MAX, |((x, y), _)| {
        let wide = grid.cell(y - 1, x - 1).is_some_and(|g| g.is_wide());
        distance((
            if wide && mouth.0 > x {
                x.saturating_add(1)
            } else {
                x
            },
            y,
        ))
    });
    let Some(rows) = output else { return best };
    let bounds = Bite::Output {
        first: rows.start.saturating_add(1),
        last: rows.end,
    };
    let right = reach.real_size().width;
    if reach.width() == 0 || rows.is_empty() {
        return best;
    }
    let pivot = mouth.0.clamp(reach.x() + 1, right);
    let top = rows.start.max(reach.y());
    let bottom = rows.end.min(reach.real_size().height);
    if top >= bottom {
        return best;
    }
    let middle = mouth.1.clamp(top + 1, bottom);
    let mut search_row = |row: u16| {
        let y = row - 1;
        if distance((pivot, row)) >= limit {
            return true;
        }
        // Each half-row gets farther from the mouth. Stop at its first ink or
        // when even an occupied cell could no longer improve the current best.
        let mut search = |col| {
            let cell = (col, row);
            let d = distance(cell);
            if d >= limit {
                return true;
            }
            let Some(glyph) = grid.cell(y, col - 1) else {
                return false;
            };
            let lead = col - u16::from(glyph.is_wide_continuation());
            if lead > reach.x()
                && grid
                    .cell(y, lead - 1)
                    .is_some_and(|g| !g.contents().trim().is_empty())
            {
                best = Some(((lead, row), bounds));
                limit = d;
                return true;
            }
            false
        };
        (reach.x() + 1..=pivot).rev().any(&mut search);
        (pivot..right).any(|x| search(x + 1));
        limit == 0
    };
    (top + 1..=middle).rev().any(&mut search_row);
    (middle..bottom).any(|y| search_row(y + 1));
    best
}

/// Half-width of each row, from the middle of the mouth to its outer edge.
pub(super) const BITE_RADII: [u16; 4] = [16, 14, 11, 7];

/// Clip the bite to the command output and include whole wide glyphs at its edges.
pub fn chomp(
    grid: &rsille_overlay::vt100::Screen,
    (col, row): Cell,
    first: u16,
    last: u16,
    columns: std::ops::RangeInclusive<u16>,
    out: &mut Vec<u8>,
) {
    use std::io::Write;
    let (rows, cols) = grid.size();
    let cols = cols.get();
    if !(1..=cols).contains(&col) || !(1..=rows.get()).contains(&row) {
        return;
    }
    let height = BITE_RADII.len() as u16 - 1;
    let top = row.saturating_sub(height).max(first).max(1);
    let bottom = row.saturating_add(height).min(last).min(rows.get());
    for y in top..=bottom {
        let radius = BITE_RADII[usize::from(y.abs_diff(row))];
        let mut left = col.saturating_sub(radius).max(1).max(*columns.start());
        let mut right = col.saturating_add(radius).min(cols).min(*columns.end());
        if left > right {
            continue;
        }
        if grid
            .cell(y - 1, left - 1)
            .is_some_and(|c| c.is_wide_continuation())
        {
            left = left.saturating_sub(1).max(1);
        }
        if grid.cell(y - 1, right - 1).is_some_and(|c| c.is_wide()) {
            right = right.saturating_add(1).min(cols);
        }
        write!(out, "\x1b[49m\x1b[{y};{left}H\x1b[{}X", right - left + 1).unwrap();
    }
}

/// Remember only a few recently typed UTF-8 bytes. Match against the rendered
/// line before offering a bite; terminal replies and invisible input aren't food.
#[derive(Default)]
pub struct PromptTail {
    editing: bool,
    bytes: Vec<u8>,
    reply: Vec<u8>,
    syntax: Boundary,
}

impl PromptTail {
    pub fn clear_tail(&mut self) {
        self.bytes.clear();
    }

    pub fn reset(&mut self, editing: bool) {
        self.editing = editing;
        self.bytes.clear();
        self.reply.clear();
        self.syntax = Boundary::default();
    }

    pub fn input(&mut self, bytes: &[u8]) {
        if !self.editing {
            return;
        }
        for &byte in bytes {
            // fish can query terminal capabilities after showing its prompt.
            // Replies and the first typed text can share a single PTY write.
            if byte == 0x1b || !self.reply.is_empty() {
                if self.reply.len() < 64 {
                    self.reply.push(byte);
                }
                self.syntax.feed(&[byte]);
                if self.syntax.ready() {
                    let reply = self.reply.as_slice();
                    let terminal_reply = reply.starts_with(b"\x1b]")
                        || reply.starts_with(b"\x1bP")
                        || (reply.starts_with(b"\x1b[?") && matches!(byte, b'c' | b'u'))
                        || (reply.starts_with(b"\x1b[>") && byte == b'c')
                        || (reply.starts_with(b"\x1b[") && byte == b'R' && reply.contains(&b';'));
                    self.reply.clear();
                    if !terminal_reply {
                        self.reset(false);
                        return;
                    }
                }
                continue;
            }
            match byte {
                0x7f | 8 => self.bytes.clear(),
                0..=31 => {
                    self.reset(false);
                    return;
                }
                _ => self.bytes.push(byte),
            }
        }
        if self.bytes.len() > 32 {
            self.bytes.drain(..self.bytes.len() - 32);
        }
    }

    pub fn target(&self, screen: &rsille_overlay::Screen) -> Option<(Cell, Bite)> {
        let grid = screen.grid();
        let (row, mut col) = grid.cursor_position();
        let mut suffix = self.bytes.as_slice();
        let mut count = 0;
        let mut target = None;
        while count < 3 && col > 0 {
            col -= 1;
            if grid.cell(row, col)?.is_wide_continuation() {
                col = col.checked_sub(1)?;
            }
            let text = grid.cell(row, col)?.contents();
            if text.is_empty() || text.chars().count() != 1 {
                break;
            }
            let Some(rest) = suffix.strip_suffix(text.as_bytes()) else {
                break;
            };
            target.get_or_insert((col + 1, row + 1));
            count += 1;
            suffix = rest;
        }
        Some((target?, Bite::Input(count)))
    }
}

pub struct Food {
    syntax: Boundary,
    cursor: Option<Cell>,
    seq: Vec<u8>,
    absolute_safe: bool,
    saved_absolute: [bool; 2],
}

impl Food {
    pub fn new(cursor: Option<Cell>) -> Self {
        Self {
            syntax: Boundary::default(),
            cursor,
            seq: Vec::new(),
            absolute_safe: true,
            saved_absolute: [true; 2],
        }
    }

    /// CUP addresses the viewport only while relative origin mode is off.
    pub fn absolute_positions(&self) -> bool {
        self.absolute_safe
    }

    // None: no change; Some(None): withdraw; Some(Some(cell)): fresh glyph.
    pub fn feed(&mut self, bytes: &[u8], cols: u16, rows: u16) -> Option<Option<Cell>> {
        let mut change = None;
        for &b in bytes {
            let ground = self.syntax.ready();
            self.syntax.feed(&[b]);
            if !ground || !self.syntax.ready() {
                if ground {
                    self.seq.clear();
                }
                if self.seq.len() < 64 {
                    self.seq.push(b);
                }
                if self.syntax.ready() {
                    let seq = self.seq.as_slice();
                    if seq.first().is_some_and(|b| *b >= 0xc2) {
                        change = Some(None);
                        self.cursor = self.cursor.and_then(|(x, y)| {
                            let glyph = std::str::from_utf8(seq).ok()?;
                            let width =
                                rsille::render::text::TextMetrics::default().width(glyph) as u16;
                            let next = x.checked_add(width)?;
                            if !(1..=2).contains(&width) || next > cols || y > rows {
                                return None;
                            }
                            if !glyph.trim().is_empty() {
                                change = Some(Some((x, y)));
                            }
                            Some((next, y))
                        });
                        continue;
                    }
                    if seq.len() < 64
                        && seq.starts_with(b"\x1b[")
                        && seq.ends_with(b"m")
                        && seq[2..seq.len() - 1]
                            .iter()
                            .all(|b| b.is_ascii_digit() || matches!(b, b';' | b':'))
                    {
                        continue;
                    }
                    if seq.starts_with(b"\x1b]0;")
                        || seq.starts_with(b"\x1b]2;")
                        || matches!(
                            seq,
                            b"\x1b[?2004h"
                                | b"\x1b[?2004l"
                                | b"\x1b[?25h"
                                | b"\x1b[?25l"
                                | b"\x1b[?2026h"
                                | b"\x1b[?2026l"
                        )
                    {
                        continue;
                    }
                    let saved = &mut self.saved_absolute[usize::from(self.syntax.alternate())];
                    if seq == b"\x1b7" {
                        *saved = self.absolute_safe;
                        continue;
                    }
                    self.cursor = None;
                    if self.absolute_safe
                        && seq.len() < 64
                        && seq.starts_with(b"\x1b[")
                        && matches!(seq.last(), Some(b'H' | b'f'))
                    {
                        let mut p = seq[2..seq.len() - 1].split(|&b| b == b';');
                        let mut param = || {
                            let v = p.next().unwrap_or_default();
                            if v.is_empty() {
                                Some(1)
                            } else {
                                std::str::from_utf8(v)
                                    .ok()?
                                    .parse::<u16>()
                                    .ok()
                                    .map(|n| n.max(1))
                            }
                        };
                        if let (Some(y), Some(x)) = (param(), param()) {
                            if p.next().is_none() && x <= cols && y <= rows {
                                self.cursor = Some((x, y));
                            }
                        }
                    } else {
                        change = Some(None);
                        if let Some(mode) = seq.strip_prefix(b"\x1b[?") {
                            if let Some((&end, params)) = mode.split_last() {
                                if matches!(end, b'h' | b'l')
                                    && params.split(|&p| p == b';').any(|p| p == b"6")
                                {
                                    // CUP is relative to the margins while origin mode is set.
                                    self.absolute_safe = end == b'l';
                                }
                            }
                        } else if matches!(seq, b"\x1b8" | b"\x1bc") {
                            self.absolute_safe = seq == b"\x1bc" || *saved;
                        }
                    }
                }
                continue;
            }
            if matches!(b, 0 | 7) {
                continue;
            }
            change = Some(None);
            if let Some((x, y)) = self.cursor {
                self.cursor = match b {
                    b'\r' => Some((1, y)),
                    b'\n' => Some((x, y.saturating_add(1).min(rows))),
                    b' '..=b'~' if x < cols && y <= rows => {
                        if b != b' ' {
                            change = Some(Some((x, y)));
                        }
                        Some((x + 1, y))
                    }
                    _ => None,
                };
            }
        }
        change
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_meal_uses_visible_distance_and_reach_including_the_prompt() {
        let mut screen = rsille_overlay::Screen::new(15, 40, (1, 1)).unwrap();
        screen.feed("\x1b[2;4H鲸\x1b[3;1HQ\x1b[12;30Hfar\x1b[14;7Hx".as_bytes());
        let viewport = Area::new((0, 0).into(), (39, 15).into());
        let input = Some(((7, 14), Bite::Input(1)));
        let choose = |mouth, area| {
            nearest_food(
                &screen,
                Some(1..12),
                input,
                mouth,
                CellPixels {
                    width: 10,
                    height: 24,
                },
                area,
            )
            .map(|(cell, _)| cell)
        };
        assert_eq!(choose((3, 2), viewport), Some((4, 2)));
        assert_eq!(choose((3, 3), viewport), Some((1, 3)));
        assert_eq!(choose((6, 14), viewport), Some((7, 14)));
        assert_eq!(
            choose((20, 7), Area::new((28, 11).into(), (5, 2).into())),
            Some((30, 12))
        );
        assert_eq!(
            choose((20, 7), Area::new((0, 4).into(), (5, 2).into())),
            None
        );
    }

    #[test]
    fn output_bite_preserves_the_prompt_and_expands_wide_edges() {
        use rsille_overlay::Screen;
        let mut screen = Screen::new(9, 52, (1, 1)).unwrap();
        screen.feed(b"$ log\r\n\x1b]133;C\x07");
        let line = format!("aaaaaa鲸{}鱼zzzzzzzzz\r\n", "b".repeat(31));
        screen.feed(line.repeat(7).as_bytes());
        screen.feed(b"\x1b]133;D\x07$ next");
        assert_eq!(screen.command_rows().unwrap(), 1..8);
        let mut out = Vec::new();
        chomp(screen.grid(), (24, 5), 2, 8, 1..=52, &mut out);
        screen.consume(&out);
        // Both edges of the central row fall inside a double-width glyph.
        let lines: Vec<_> = screen.grid().rows(0, 52).collect();
        assert_eq!(lines[4], format!("aaaaaa{}zzzzzzzzz", " ".repeat(35)));
        let widths: Vec<_> = lines[1..8].iter().map(|s| s.matches(' ').count()).collect();
        assert_eq!(widths, [15, 23, 29, 35, 29, 23, 15]);
        out.clear();
        chomp(screen.grid(), (1, 2), 2, 8, 1..=52, &mut out);
        chomp(screen.grid(), (52, 8), 2, 8, 1..=52, &mut out);
        screen.consume(&out);
        assert_eq!(screen.grid().rows(0, 52).next().unwrap(), "$ log");
        assert_eq!(screen.grid().rows(0, 52).last().unwrap(), "$ next");
        assert_eq!(screen.grid().cursor_position(), (8, 6));
        screen.feed(b"\r\n");
        assert_eq!(screen.command_rows().unwrap(), 0..7);
    }

    #[test]
    fn prompt_tail_checks_split_utf8_and_stays_on_one_visual_row() {
        use rsille_overlay::Screen;
        let mut screen = Screen::new(4, 10, (1, 1)).unwrap();
        let mut prompt = PromptTail::default();
        prompt.reset(true);
        prompt.input(b"\x1b[?62;");
        prompt.input(b"4c\x1b[1;1R\x1b]11;rgb:00/00/00\x1b\\");
        screen.feed(b"$ ");
        for &byte in "12345678鲸鱼".as_bytes() {
            prompt.input(&[byte]);
            screen.feed(&[byte]);
        }
        assert!(matches!(
            prompt.target(&screen),
            Some(((3, 2), Bite::Input(2)))
        ));
        prompt.input(b"\r");
        assert!(prompt.target(&screen).is_none());
    }

    #[test]
    fn wide_editor_glyph_survives_a_split_read() {
        let mut food = Food::new(Some((1, 1)));
        let bytes = "鲸".as_bytes();
        assert_eq!(food.feed(&bytes[..1], 8, 2), None);
        assert_eq!(food.feed(&bytes[1..], 8, 2), Some(Some((1, 1))));
        assert_eq!(food.feed(b"x", 8, 2), Some(Some((3, 1))));
    }

    #[test]
    fn editor_redraw_keeps_only_food_on_the_selected_screen() {
        let mut f = Food::new(Some((1, 1)));
        assert_eq!(
            f.feed(b"A\x1b[?1049h\x1b[2;3Hnew\x1b[0m\x1b[H\x1b[?25h", 80, 24),
            Some(Some((5, 2)))
        );
        assert_eq!(f.feed(b"\x1b[?1049l", 80, 24), Some(None));
        assert_eq!(
            f.feed(b"\x1b[?6h\x1b[Hx\x1b[?6l\x1b[4;6Hy", 80, 24),
            Some(Some((6, 4)))
        );
    }
    #[test]
    fn positions_and_uncertainty() {
        let mut f = Food::new(Some((1, 1)));
        assert_eq!(f.feed(b"ab\r\nc", 8, 2), Some(Some((1, 2))));
        assert_eq!(f.feed(b"\n", 8, 2), Some(None));
        assert_eq!(f.feed(b"\x1b[2", 8, 2), None);
        assert_eq!(f.feed(b";3HX", 8, 2), Some(Some((3, 2))));
        assert_eq!(f.feed(b"\x1b[2J\x1b[Hx", 8, 2), Some(Some((1, 1))));
        assert_eq!(f.feed(b"\x1b[?6h\x1b[Hx", 8, 2), Some(None));
    }
}
