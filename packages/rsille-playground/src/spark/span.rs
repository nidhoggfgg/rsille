//! Capture the editable prefix, or the full wrapped line for history seeks.
//! Offsets count terminal columns, including wide glyph tails.
use super::Gesture;
use rsille_overlay::vt100::{Cell, Screen};

pub(super) fn first_row(screen: &Screen, mut row: u16) -> u16 {
    while row > 0 && screen.row_wrapped(row - 1) {
        row -= 1;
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
        let (row, col) = screen.cursor_position();
        let cols = u32::from(screen.size().1.get());
        let first = u32::from(first_row(screen, row)) * cols;
        let end = if matches!(gesture, Gesture::History | Gesture::Transpose) {
            let mut last = row;
            while last + 1 < screen.size().0.get() && screen.row_wrapped(last) {
                last += 1;
            }
            (u32::from(last) + 1) * cols
        } else {
            u32::from(row) * cols + u32::from(col)
        };
        let mut cells: Vec<Cell> = (first..end)
            .filter_map(|i| screen.cell((i / cols) as u16, (i % cols) as u16).cloned())
            .collect();
        if matches!(gesture, Gesture::History | Gesture::Transpose) {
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

    pub fn history_band(&self, screen: &Screen) -> Option<(Self, usize)> {
        let after = Self::capture(screen, Gesture::History);
        let common = self.common_prefix(&after);
        let first = after.first + common as u32;
        let (rows, cols) = screen.size();
        let available = (u32::from(rows.get()) * u32::from(cols.get()) - first) as usize;
        let width = (self.cells.len().max(after.cells.len()) - common).min(available);
        let old = &self.cells[common..];
        let span = Self {
            first,
            cells: old[..width.min(old.len())].to_vec(),
        };
        (width > 0).then_some((span, width))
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
        let after = Self::capture(screen, gesture);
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
