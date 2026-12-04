//! Compare cells to the left of the caret, excluding autosuggestions and the
//! untouched suffix. Offsets count terminal columns, including wide glyph tails.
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

impl CellSpan {
    pub fn point(&self, offset: usize, cols: u16) -> super::Point {
        let pos = self.first + offset as u32;
        (
            (pos % u32::from(cols)) as u16,
            (pos / u32::from(cols)) as u16,
        )
    }

    pub fn before_cursor(screen: &Screen) -> Self {
        let (row, col) = screen.cursor_position();
        let cols = u32::from(screen.size().1.get());
        let first = u32::from(first_row(screen, row)) * cols;
        let end = u32::from(row) * cols + u32::from(col);
        let cells = (first..end)
            .filter_map(|i| screen.cell((i / cols) as u16, (i % cols) as u16).cloned())
            .collect();
        Self { first, cells }
    }

    pub fn edit(&self, screen: &Screen, gesture: Gesture) -> Option<Self> {
        let after = Self::before_cursor(screen);
        let same = |(a, b): (&Cell, &Cell)| {
            a.contents() == b.contents() && a.is_wide_continuation() == b.is_wide_continuation()
        };
        let common = self
            .cells
            .iter()
            .zip(&after.cells)
            .take_while(|&pair| same(pair))
            .count();
        let old = &self.cells[common..];
        let new = &after.cells[common..];
        let changed = match gesture {
            Gesture::CutWord if new.is_empty() => old,
            Gesture::Yank if old.is_empty() => new,
            Gesture::Complete => {
                let suffix = old
                    .iter()
                    .rev()
                    .zip(new.iter().rev())
                    .take_while(|&pair| same(pair))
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
        let first = after.first + common as u32;
        let (rows, cols) = screen.size();
        let available = (u32::from(rows.get()) * u32::from(cols.get()) - first) as usize;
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
        let before = CellSpan::before_cursor(screen.grid());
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
        let before = CellSpan::before_cursor(screen.grid());
        screen.feed("\r$ abc星.txt".as_bytes());
        let span = before.edit(screen.grid(), Gesture::Complete).unwrap();
        assert_eq!(span.point(0, 24), (5, 0));
        assert_eq!(span.cells.len(), 2);
        assert!(span.cells[1].is_wide_continuation());
    }
}
