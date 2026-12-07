//! Cell-sized set pieces for shell edits.
use super::{
    Brush, CellSpan, Frame, Glyph, Stroke, AMBER, CHOMPS_PER_SECOND, ICE, PEARL, ROSE, VIOLET,
};
use rsille_overlay::vt100::Screen;
use std::f32::consts::{PI, TAU};

impl Frame {
    pub(super) fn hard_drop(&mut self, span: &CellSpan, t: f32, screen: &Screen, cover: bool) {
        let (rows, cols) = screen.size();
        let cols = cols.get();
        for (i, cell) in span.cells.iter().enumerate() {
            if cell.is_wide_continuation() || cell.contents().trim().is_empty() {
                continue;
            }
            let (x, y) = span.point(i, cols);
            let group = i / 3;
            let age = t - 0.19 * (group % 3) as f32;
            let color = [ICE, AMBER, VIOLET][group % 3];
            if age < 0.42 {
                self.ink(x, y, Glyph::Block('▫'), color, 0.8);
                if age < 0.0 {
                    continue;
                }
                let gap = (2.0 * (1.0 - (age / 0.42).powi(2))).ceil() as u16;
                // Choose one side for the entire two-row approach.
                let row = if super::prefer_below(y, rows.get(), 2) {
                    y.checked_add(gap)
                } else {
                    y.checked_sub(gap)
                };
                if let Some(row) = row {
                    let width = 1 + u16::from(cell.is_wide());
                    for dx in 0..width {
                        if Self::can_paint(screen, x + dx, row, 1, cover) {
                            self.ink(x + dx, row, Glyph::Block('▄'), color, 1.0);
                        }
                    }
                    if i % 3 == [1, 2, 0][group % 3] && Self::can_paint(screen, x, row, 1, cover) {
                        self.ink(x, row, Glyph::Block('█'), color, 1.0);
                    }
                }
            } else if age < 0.50 {
                self.ink(x, y, Glyph::Block('▄'), PEARL, 1.0);
            } else if age < 0.75 {
                self.ink(x, y, Glyph::Tint, color, 1.0);
            }
        }
    }

    pub(super) fn cube_turn(&mut self, span: &CellSpan, t: f32, screen: &Screen, cover: bool) {
        let cols = screen.size().1.get();
        for (i, old) in span.cells.iter().enumerate() {
            let (x, y) = span.point(i, cols);
            let center = span.cells.len() / 2;
            if t < 0.22 {
                if !old.is_wide_continuation() {
                    self.ink(x, y, Glyph::Echo(old.clone()), ICE, 1.0);
                }
            } else if t < 0.68 {
                let face = if t < 0.37 {
                    ['▐', '▓']
                } else if t < 0.52 {
                    [' ', '▏']
                } else {
                    ['▒', '▌']
                };
                self.ink(
                    x,
                    y,
                    Glyph::Block(face[usize::from(i >= center)]),
                    if t < 0.52 { PEARL } else { VIOLET },
                    1.0,
                );
            } else {
                self.ink(x, y, Glyph::Tint, VIOLET, 1.0);
            }
            // A receding top edge makes the rotation legible at two columns wide.
            if let Some(row) = y
                .checked_sub(1)
                .filter(|&r| Self::can_paint(screen, x, r, 1, cover))
            {
                let bevel = if t < 0.37 {
                    '▁'
                } else if t < 0.52 && i == center {
                    '╱'
                } else if (0.52..0.78).contains(&t) {
                    '▂'
                } else {
                    continue;
                };
                self.ink(x, row, Glyph::Block(bevel), ICE, 0.85);
            }
        }
    }

    pub(super) fn dither_drift(
        &mut self,
        span: &CellSpan,
        width: usize,
        older: bool,
        t: f32,
        screen: &Screen,
    ) {
        let cols = screen.size().1.get();
        // A moving ordered dither passes through the changed band. Behind its
        // trailing edge the shell's own glyphs and syntax colors show through.
        const ORDER: [u8; 8] = [0, 4, 6, 2, 3, 7, 5, 1];
        for i in 0..width {
            let (x, y) = span.point(i, cols);
            let distance = if older { width - 1 - i } else { i };
            let age = t * 1.6 - distance as f32 / width as f32;
            if age < 0.08 {
                let glyph = match span.cells.get(i) {
                    Some(c) if c.is_wide_continuation() => continue,
                    Some(c) if c.has_contents() => Glyph::PaperEcho(c.clone()),
                    _ => Glyph::Paper(' '),
                };
                self.ink(x, y, glyph, PEARL, 1.0);
            } else if age < 0.57 {
                let density = (1.0 + 6.0 * (PI * (age - 0.08) / 0.49).sin()) as u8;
                let shift = (t * 20.0) as usize + distance;
                let mask = (0..8).fold(0u8, |mask, bit| {
                    mask | (u8::from(ORDER[(bit + shift) % 8] < density) << bit)
                });
                let grain = char::from_u32(0x2800 + u32::from(mask)).unwrap();
                self.ink(x, y, Glyph::Paper(grain), PEARL, 1.0);
            }
        }
    }

    pub(super) fn comic_panels(&mut self, stroke: &Stroke, t: f32, screen: &Screen) {
        let (rows, cols) = screen.size();
        for (point, arrival) in [(stroke.from, false), (stroke.to, true)] {
            let mut pen = Brush::new(self, point, cols.get(), rows.get(), t);
            let side = if point.0 < cols.get() / 2 { 1.0 } else { -1.0 };
            if arrival {
                let cut = (t / 0.30).min(1.0);
                // A double diagonal gutter cuts into the destination panel.
                for offset in [0.0, 2.0] {
                    pen.filament(24, ROSE, |u| {
                        (side * (12.0 - 5.0 * u * cut + offset), 8.0 - 12.0 * u * cut)
                    });
                }
                if t > 0.2 {
                    let flare = ((t - 0.2) / 0.8 * PI).sin();
                    pen.star((0.0, 3.8), 7.0 * flare, PEARL);
                }
            } else if t < 0.75 {
                for lane in [-1.0_f32, 0.0, 1.0] {
                    pen.filament(22, ICE, |u| {
                        let reach = (1.0 - u) * (1.0 - t) * (15.0 - lane.abs() * 4.0);
                        (side * (reach + 2.0), 3.0 + lane * (1.5 + reach * 0.30))
                    });
                }
            }
        }
    }
}

impl Brush<'_> {
    pub(super) fn chomp(&mut self, phase: f32, t: f32) {
        let beat = (phase + t * 0.275 * CHOMPS_PER_SECOND) * TAU;
        let jaw = (0.10 + 0.85 * (0.5 + 0.5 * beat.cos())) * ((1.0 - t) * 5.0).min(1.0);
        let center = 2.0 * (1.0 - (t * 4.0).min(1.0));
        for dy in -3..=3i32 {
            for dx in -3..=3i32 {
                if dx * dx + dy * dy > 10 {
                    continue;
                }
                if dx < 0 && (dy as f32).atan2(-dx as f32).abs() < jaw {
                    continue;
                }
                let eye = dx == 0 && dy == 2;
                if !eye {
                    self.dot((center + dx as f32, 5.0 + dy as f32), [255, 213, 42], 1.0);
                }
            }
        }
    }

    pub(super) fn seismic(&mut self, t: f32) {
        for side in [-1.0, 1.0] {
            if t < 0.30 {
                for n in [0.36, 0.68, 1.0] {
                    self.dot((side * n * 10.0 * (1.0 - t / 0.30), 0.0), ICE, n);
                }
            } else if t < 0.44 {
                self.dot((0.0, 0.0), PEARL, 1.0);
            } else {
                let u = (t - 0.44) / 0.56;
                let head = 32.0 * (1.0 - (1.0 - u).powi(3));
                let tail = head * u * u;
                self.filament(40, [74, 167, 255], |s| {
                    (side * (tail + (head - tail) * s), 0.0)
                });
                self.dot((side * head, 0.0), PEARL, 1.0);
            }
        }
    }
}
