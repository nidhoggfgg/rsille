//! Capture editable text and locate the cells affected by a shell redraw.
//! Offsets count terminal columns, including wide glyph tails.
use super::Gesture;
use rsille_overlay::vt100::{Cell, Screen};

pub(super) fn first_row(screen: &Screen, mut row: u16) -> u16 {
    while row > 0 && screen.row_wrapped(row - 1) {
        row -= 1;
    }
    row
}

pub(super) fn last_row(screen: &Screen, mut row: u16) -> u16 {
    while row + 1 < screen.size().0.get() && screen.row_wrapped(row) {
        row += 1;
    }
    row
}

pub(super) struct CellSpan {
    first: u32,
    pub cells: Vec<Cell>,
}

fn same_text((a, b): &(&Cell, &Cell)) -> bool {
    a.contents() == b.contents() && a.is_wide_continuation() == b.is_wide_continuation()
}

impl CellSpan {
    pub fn point(&self, offset: usize, cols: u16) -> super::Point {
        let pos = self.first + offset as u32;
        (
            (pos % u32::from(cols)) as u16,
            (pos / u32::from(cols)) as u16,
        )
    }

    pub fn capture(screen: &Screen, gesture: Gesture) -> Self {
        Self::capture_from(
            screen,
            gesture,
            first_row(screen, screen.cursor_position().0),
        )
    }

    fn capture_from(screen: &Screen, gesture: Gesture, row_start: u16) -> Self {
        let (row, col) = screen.cursor_position();
        let cols = u32::from(screen.size().1.get());
        if gesture == Gesture::History {
            return Self::capture_history(screen, row_start);
        }
        let first = u32::from(row_start) * cols;
        let end = if gesture == Gesture::Transpose {
            (u32::from(last_row(screen, row)) + 1) * cols
        } else {
            u32::from(row) * cols + u32::from(col)
        };
        let mut cells: Vec<Cell> = (first..end)
            .filter_map(|i| screen.cell((i / cols) as u16, (i % cols) as u16).cloned())
            .collect();
        if gesture == Gesture::Transpose {
            while cells
                .last()
                .is_some_and(|c| !c.has_contents() && !c.is_wide_continuation())
            {
                cells.pop();
            }
        }
        Self { first, cells }
    }

    fn common_prefix(&self, after: &Self) -> usize {
        self.cells
            .iter()
            .zip(&after.cells)
            .take_while(same_text)
            .count()
    }

    // Keep the original cells below the prompt too: a recall may extend the
    // editable region into those rows.
    pub fn capture_history(screen: &Screen, row: u16) -> Self {
        let (rows, cols) = screen.size();
        let cols = u32::from(cols.get());
        let first = u32::from(row) * cols;
        let cell = |i: u32| screen.cell((i / cols) as u16, (i % cols) as u16).unwrap();
        // Missing trailing cells compare as blanks, including newly exposed rows after a scroll.
        let end = (first..u32::from(rows.get()) * cols)
            .rfind(|&i| {
                let c = cell(i);
                c.has_contents() || c.is_wide_continuation()
            })
            .map_or(first, |i| i + 1);
        Self {
            first,
            cells: (first..end).map(|i| cell(i).clone()).collect(),
        }
    }

    pub fn scroll_up(&mut self, rows: u16, cols: u16) {
        let shift = u32::from(rows) * u32::from(cols);
        let clipped = shift.saturating_sub(self.first) as usize;
        self.cells.drain(..clipped.min(self.cells.len()));
        self.first = self.first.saturating_sub(shift);
    }

    pub fn history_changes<'a>(
        &'a self,
        screen: &'a Screen,
        last: u16,
    ) -> impl DoubleEndedIterator<Item = usize> + 'a {
        let (rows, cols) = screen.size();
        let cols = cols.get();
        // Editors can redraw continuation lines below the caret and leave it
        // on the first line. Include that text on either side of the redraw.
        let below = (last + 1..rows.get()).find(|&y| {
            let offset = (u32::from(y) * u32::from(cols)).saturating_sub(self.first) as usize;
            (0..cols).all(|x| {
                !screen.cell(y, x).unwrap().has_contents()
                    && !self
                        .cells
                        .get(offset + usize::from(x))
                        .is_some_and(Cell::has_contents)
            })
        });
        let end = u32::from(below.unwrap_or(rows.get())) * u32::from(cols);
        let count = end.saturating_sub(self.first) as usize;
        (0..count).filter(move |&i| {
            let (x, y) = self.point(i, cols);
            let new = screen.cell(y, x).unwrap();
            match self.cells.get(i) {
                Some(old) => !same_text(&(old, new)),
                None => new.has_contents() || new.is_wide_continuation(),
            }
        })
    }

    pub fn history_band(&self, screen: &Screen, last: u16) -> Option<(Self, usize)> {
        let mut changes = self.history_changes(screen, last);
        let start = changes.next()?;
        let last = changes.next_back().unwrap_or(start);
        let (x, y) = self.point(last, screen.size().1.get());
        let wide = self.cells.get(last).is_some_and(Cell::is_wide) || screen.cell(y, x)?.is_wide();
        let end = last + 1 + usize::from(wide);
        let old = &self.cells[start.min(self.cells.len())..end.min(self.cells.len())];
        Some((
            Self {
                first: self.first + start as u32,
                cells: old.to_vec(),
            },
            end - start,
        ))
    }

    pub fn transposed(&self, screen: &Screen) -> Option<Self> {
        let after = Self::capture(screen, Gesture::Transpose);
        let start = self.common_prefix(&after);
        // In the middle of a command the second letter can be beyond the old caret.
        let end = self
            .cells
            .iter()
            .zip(&after.cells)
            .rposition(|(a, b)| !same_text(&(a, b)))?
            + 1;
        let end = end + usize::from(self.cells.get(end).is_some_and(Cell::is_wide_continuation));
        Some(Self {
            first: after.first + start as u32,
            cells: self.cells[start..end].to_vec(),
        })
    }

    pub fn edit(&self, screen: &Screen, gesture: Gesture) -> Option<Self> {
        // A paste can contain hard newlines. Compare from the original line
        // even when the shell leaves the caret on a continuation line.
        let after = if gesture == Gesture::Yank {
            let (_, start_row) = self.point(0, screen.size().1.get());
            Self::capture_from(screen, gesture, start_row)
        } else {
            Self::capture(screen, gesture)
        };
        let common = self.common_prefix(&after);
        let old = &self.cells[common..];
        let new = &after.cells[common..];
        let first = after.first + common as u32;
        let (rows, cols) = screen.size();
        let available = (u32::from(rows.get()) * u32::from(cols.get()) - first) as usize;
        let changed = match gesture {
            Gesture::CutWord if new.is_empty() => old,
            Gesture::Yank if old.is_empty() => new,
            Gesture::Complete => {
                let suffix = old
                    .iter()
                    .rev()
                    .zip(new.iter().rev())
                    .take_while(same_text)
                    .count();
                let mut end = new.len() - suffix;
                // A continuation shared by different CJK characters belongs to the changed head.
                if new.get(end).is_some_and(Cell::is_wide_continuation) {
                    end += 1;
                }
                &new[..end]
            }
            _ => return None,
        };
        let cells = &changed[..changed.len().min(available)];
        (!cells.is_empty()).then(|| Self {
            first,
            cells: cells.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_overlay::Screen as Terminal;

    #[test]
    fn history_sees_a_continuation_redrawn_below_an_unmoved_caret() {
        let mut shell = Terminal::new(4, 12, (1, 1)).unwrap();
        shell.feed(b"$ echo one\r\n> two\x1b[1;5H");
        let before = CellSpan::capture_history(shell.grid(), 0);
        shell.feed(b"\x1b[4;1Hstatus\x1b[1;5H");
        assert!(before.history_band(shell.grid(), 0).is_none());
        shell.feed(b"\x1b[2;1H\x1b[K\x1b[1;5H");
        let (band, width) = before.history_band(shell.grid(), 0).unwrap();
        assert_eq!(band.point(0, 12), (0, 1));
        assert_eq!(width, 5);
    }

    #[test]
    fn history_follows_the_prompt_when_a_recall_scrolls_in_another_line() {
        let mut screen = Terminal::new(2, 12, (1, 2)).unwrap();
        screen.feed(b"$ echo one");
        let mut before = CellSpan::capture_history(screen.grid(), 1);
        screen.feed(b"\r\n> two");
        assert_eq!(screen.scrolled_rows(), 1);
        before.scroll_up(1, 12);
        let (band, width) = before.history_band(screen.grid(), 1).unwrap();
        assert_eq!(band.point(0, 12), (0, 1));
        assert_eq!(width, 5);
        assert!(band.cells.is_empty());
    }

    #[test]
    fn completion_only_scans_the_inserted_cells_across_a_wrap() {
        let mut screen = Terminal::new(4, 8, (1, 1)).unwrap();
        screen.feed(b"$ echo f tail\x1b[2;1H");
        let before = CellSpan::capture(screen.grid(), Gesture::Complete);
        screen.feed("\x1b[H$ echo file水 tail\x1b[2;6H".as_bytes());
        let span = before.edit(screen.grid(), Gesture::Complete).unwrap();
        assert_eq!(span.point(0, 8), (0, 1));
        assert_eq!(span.cells.len(), 5);
        assert_eq!(
            span.cells.iter().map(Cell::contents).collect::<String>(),
            "ile水"
        );
        assert!(span.cells.last().unwrap().is_wide_continuation());
    }

    #[test]
    fn multiline_paste_spans_the_inserted_rows_and_skips_the_suffix() {
        let mut screen = Terminal::new(4, 12, (1, 1)).unwrap();
        screen.feed(b"$ tail\x1b[1;3H");
        let before = CellSpan::capture(screen.grid(), Gesture::Yank);
        screen.feed("\r$ one\x1b[K\r\n水tail\x1b[2;3H".as_bytes());
        let span = before.edit(screen.grid(), Gesture::Yank).unwrap();
        assert_eq!(span.point(0, 12), (2, 0));
        assert_eq!(
            span.cells.iter().map(Cell::contents).collect::<String>(),
            "one水"
        );
        assert!(span.cells.last().unwrap().is_wide_continuation());
    }

    #[test]
    fn replacing_a_wide_character_keeps_its_tail_and_skips_the_common_suffix() {
        let mut screen = Terminal::new(2, 24, (1, 1)).unwrap();
        screen.feed("$ abc水.txt".as_bytes());
        let before = CellSpan::capture(screen.grid(), Gesture::Complete);
        screen.feed("\r$ abc星.txt".as_bytes());
        let span = before.edit(screen.grid(), Gesture::Complete).unwrap();
        assert_eq!(span.point(0, 24), (5, 0));
        assert_eq!(span.cells.len(), 2);
        assert!(span.cells[1].is_wide_continuation());
    }
}
