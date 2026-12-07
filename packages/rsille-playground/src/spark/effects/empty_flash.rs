//! High-contrast reverse-video row flash for Backspace on an empty command line.
use super::{Frame, Glyph, Point, PEARL};
use rsille_overlay::vt100::Screen;

const HOLD: f32 = 0.35;
const FEATHER: f32 = 3.5;

impl Frame {
    pub(super) fn empty_flash(&mut self, (caret_x, row): Point, t: f32, screen: &Screen) {
        let cols = screen.size().1.get();
        if cols <= 1 {
            return;
        }
        let u = if t <= HOLD {
            0.0
        } else {
            ((t - HOLD) / (1.0 - HOLD)).clamp(0.0, 1.0)
        };
        let remaining = (1.0 - u).powi(2);
        let left_span = f32::from(caret_x);
        let right_span = f32::from(cols.saturating_sub(1).saturating_sub(caret_x));
        let left_feather = FEATHER.min(left_span);
        let right_feather = FEATHER.min(right_span);
        // Pull each solid band past the caret by its feather width so even
        // adjacent blank cells dissolve monotonically through ▓ -> ▒ -> ░.
        let left_reach = (left_span + left_feather) * remaining - left_feather;
        let right_reach = (right_span + right_feather) * remaining - right_feather;

        for x in 0..cols {
            if x == caret_x {
                continue;
            }
            let Some(cell) = screen.cell(row, x) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (dist, reach, feather) = if x < caret_x {
                (f32::from(caret_x - x), left_reach, left_feather)
            } else {
                (f32::from(x - caret_x), right_reach, right_feather)
            };
            if u == 0.0 || dist <= reach {
                self.ink(x, row, Glyph::Reverse, PEARL, 1.0);
            } else if feather > 0.0
                && dist <= reach + feather
                && !cell.is_wide()
                && (!cell.has_contents() || cell.contents() == " ")
            {
                let fade = (dist - reach) / feather;
                let shade = if fade < 0.34 {
                    '▓'
                } else if fade < 0.67 {
                    '▒'
                } else {
                    '░'
                };
                self.ink(x, row, Glyph::Paper(shade), PEARL, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_overlay::Screen as Terminal;

    #[test]
    fn holds_full_row_reverse_then_retracts_with_feathered_blank_edge() {
        let mut term = Terminal::new(3, 24, (1, 1)).unwrap();
        term.feed("\x1b[2;1H水$ ".as_bytes());
        let caret = (4, 1);

        // During the hold beat, every non-caret cell on the row is reversed
        // (skipping wide continuations).
        let mut hold = Frame::default();
        hold.empty_flash(caret, 0.10, term.grid());
        assert!(!hold.cells.contains_key(&(1, 4))); // caret skipped
        assert!(!hold.cells.contains_key(&(1, 1))); // wide continuation skipped
        assert!(matches!(hold.cells[&(1, 0)].glyph, Glyph::Reverse));
        assert!(matches!(hold.cells[&(1, 2)].glyph, Glyph::Reverse));
        assert!(matches!(hold.cells[&(1, 23)].glyph, Glyph::Reverse));
        assert!(hold.cells.keys().all(|&(y, _)| y == 1));

        // Mid-retract: far-right cells are already clear, solid reverse pulls
        // inward toward the caret, and blank cells at the edge use shade blocks.
        let mut retract = Frame::default();
        retract.empty_flash(caret, 0.65, term.grid());
        assert!(!retract.cells.contains_key(&(1, 23)));
        assert!(matches!(retract.cells[&(1, 5)].glyph, Glyph::Reverse));
        let shades: Vec<char> = retract
            .cells
            .iter()
            .filter_map(|(_, cell)| match cell.glyph {
                Glyph::Paper(ch) => Some(ch),
                _ => None,
            })
            .collect();
        assert!(!shades.is_empty());
        assert!(shades.iter().all(|ch| matches!(ch, '▓' | '▒' | '░')));
        // Prompt text is never overwritten by shade blocks.
        assert!(!matches!(
            retract.cells.get(&(1, 0)).map(|c| &c.glyph),
            Some(Glyph::Paper(_))
        ));
        assert!(!matches!(
            retract.cells.get(&(1, 2)).map(|c| &c.glyph),
            Some(Glyph::Paper(_))
        ));

        // At the end of the effect, the row has cleanly settled.
        let mut end = Frame::default();
        end.empty_flash(caret, 0.99, term.grid());
        assert!(end.cells.is_empty());
    }

    #[test]
    fn handles_boundary_carets_and_single_column_viewports() {
        let term = Terminal::new(2, 8, (1, 1)).unwrap();
        for caret_x in [0, 7] {
            let mut frame = Frame::default();
            frame.empty_flash((caret_x, 0), 0.0, term.grid());
            assert_eq!(frame.cells.len(), 7);
            assert!(!frame.cells.contains_key(&(0, caret_x)));
        }

        let tiny = Terminal::new(1, 1, (1, 1)).unwrap();
        let mut frame = Frame::default();
        frame.empty_flash((0, 0), 0.0, tiny.grid());
        assert!(frame.cells.is_empty());
    }
}
