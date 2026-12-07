//! Cursor choreography for the arcade and title-sequence effects.
use super::{Brush, CellSpan, Frame, Glyph, Point, AMBER, ICE, MINT, PEARL, ROSE};
use rsille_overlay::vt100::Screen;
use std::f32::consts::{PI, TAU};

impl Frame {
    pub(super) fn roll(
        &mut self,
        span: &CellSpan,
        returning: bool,
        t: f32,
        screen: &Screen,
        cover: bool,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let len = span.cells.len();
        // Pause with the collected letters still visible at the end of the roll.
        let u = if returning { 1.0 - t } else { t };
        let travel = (u / 0.86).min(1.0);
        let edge = len as f32 * (1.0 - travel * travel * (3.0 - 2.0 * travel));
        let mut index = (edge as usize).min(len - 1);
        if span.cells[index].is_wide_continuation() {
            index = index.saturating_sub(1);
        }
        let (x, y) = span.point(index, cols);
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.is_wide_continuation() {
                continue;
            }
            let (cx, cy) = span.point(i, cols);
            if returning && i as f32 >= edge {
                self.ink(cx, cy, Glyph::Block(' '), PEARL, 1.0);
            } else if !returning && (i as f32) < edge {
                self.ink(cx, cy, Glyph::Echo(cell.clone()), AMBER, 1.0);
            }
        }

        let radius = 1.9 + 2.4 * travel;
        let mut brush = Brush::new(self, (x, y), cols, rows, 0.0).maybe_on_blank(screen, !cover);
        let direction = brush.vertical;
        let hop = if span.cells[index].is_wide() {
            (PI * edge.fract()).sin() * 2.0
        } else {
            0.0
        };
        let lift = 2.1 + radius + hop;
        let spin = edge * 0.62;
        for i in 0..40 {
            let angle = TAU * i as f32 / 40.0;
            brush.dot(
                (radius * angle.cos(), lift + radius * angle.sin()),
                if (angle + spin).sin() > 0.5 {
                    PEARL
                } else {
                    MINT
                },
                1.0,
            );
        }
        brush.dot(
            (radius * 0.5 * spin.cos(), lift + radius * 0.5 * spin.sin()),
            ROSE,
            1.0,
        );

        // Only a few legible glyphs fit on the exposed side of the ball.
        for (slot, cell) in span.cells[edge.ceil() as usize..]
            .iter()
            .filter(|c| c.has_contents() && c.contents() != " " && !c.is_wide_continuation())
            .take(3)
            .enumerate()
        {
            let angle = PI / 2.0 + spin + TAU * slot as f32 / 3.0;
            let col = (f32::from(x) + (radius + 1.0) * angle.cos() / 2.0).round();
            let row = (f32::from(y) + direction * (lift + radius * angle.sin()) / 4.0).round();
            if col >= 0.0
                && row >= 0.0
                && col < f32::from(cols)
                && row < f32::from(rows)
                && Self::can_paint(
                    screen,
                    col as u16,
                    row as u16,
                    1 + u16::from(cell.is_wide()),
                    cover,
                )
            {
                self.ink(
                    col as u16,
                    row as u16,
                    Glyph::Echo(cell.clone()),
                    [PEARL, ROSE, AMBER][slot],
                    1.0,
                );
            }
        }
    }

    pub(super) fn terrain_scan(&mut self, span: &CellSpan, t: f32, screen: &Screen, cover: bool) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let len = span.cells.len();
        let head = (t / 0.72).min(1.0) * len as f32;
        for (i, cell) in span.cells.iter().enumerate() {
            if cell.is_wide_continuation() {
                continue;
            }
            let behind = head - i as f32;
            let (x, y) = span.point(i, cols);
            if (0.0..5.0).contains(&behind) && t < 0.76 {
                self.ink(x, y, Glyph::Tint, ICE, 1.0 - behind * 0.10);
            }
            if behind >= 0.0 && cell.contents() == "/" {
                let fade =
                    ((1.0 - t) / 0.26 - 0.65 * (1.0 - i as f32 / len as f32)).clamp(0.0, 1.0);
                let mut brush =
                    Brush::new(self, (x, y), cols, rows, 0.0).maybe_on_blank(screen, !cover);
                for k in 2..=7 {
                    brush.dot((0.0, k as f32), AMBER, fade);
                }
                brush.dot((1.0, 7.0), PEARL, fade);
            }
        }
        if t < 0.74 {
            let (x, y) = span.point((head as usize).min(len - 1), cols);
            let mut brush =
                Brush::new(self, (x, y), cols, rows, 0.0).maybe_on_blank(screen, !cover);
            brush.filament(14, ICE, |u| (-2.0 * u, 8.0 * u - 2.0));
            brush.dot((0.0, 2.0), PEARL, 1.0);
        }
    }

    pub(super) fn hard_cut(
        &mut self,
        span: &CellSpan,
        width: usize,
        older: bool,
        t: f32,
        screen: &Screen,
        cover: bool,
    ) {
        const COBALT: [u8; 3] = [77, 115, 254];
        let cols = screen.size().1.get();
        for i in 0..width {
            let (x, y) = span.point(i, cols);
            let pos = (i as f32 + 0.5) / width as f32;
            let pos = if older { pos } else { 1.0 - pos };
            let behind = (t - 0.16) * 1.9 - pos;
            if behind < 0.0 {
                match span.cells.get(i) {
                    Some(c) if c.is_wide_continuation() => {}
                    Some(c) if c.has_contents() => {
                        self.ink(x, y, Glyph::Echo(c.clone()), COBALT, 1.0)
                    }
                    _ => self.ink(x, y, Glyph::Block(' '), COBALT, 1.0),
                }
            } else if behind < 0.23 {
                self.ink(
                    x,
                    y,
                    Glyph::Block('█'),
                    if behind < 0.07 { PEARL } else { AMBER },
                    1.0,
                );
            }
            // A shorter bar cuts the other way on the neighboring row.
            let back = t * 1.8 - (1.0 - pos);
            if (0.0..0.35).contains(&back) {
                if let Some(row) = Self::adjacent_row(screen, x, y, 1, cover) {
                    self.ink(x, row, Glyph::Block('▄'), [255, 218, 66], 1.0);
                }
            }
        }
    }
}

impl Brush<'_> {
    pub(super) fn lightcycle(&mut self, from: Point, to: Point, t: f32) {
        // Coordinates are Braille dots relative to the destination; vertical points
        // toward the selected side of the prompt. Keep a dogleg for vertical jumps too.
        let x = 2.0 * (f32::from(from.0) - f32::from(to.0));
        let y = 4.0 * (f32::from(from.1) - f32::from(to.1)) * self.vertical;
        let points = if x.abs() < 4.0 && y != 0.0 {
            let lane = if to.0 < self.cols / 2 { 5.0 } else { -5.0 };
            [(x, y), (lane, y), (lane, 0.0), (0.0, 0.0)]
        } else {
            let lane = if y == 0.0 { 4.0 } else { y * 0.5 };
            [(x, y), (x, lane), (0.0, lane), (0.0, 0.0)]
        };
        let length = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let total: f32 = points.windows(2).map(|p| length(p[0], p[1])).sum();
        let head = (t / 0.60).min(1.0) * total;
        let tail = ((t - 0.62) / 0.38).max(0.0) * total;
        let mut start = 0.0;
        for p in points.windows(2) {
            let len = length(p[0], p[1]);
            if len > 0.0 && tail <= start + len && head >= start {
                let lo = (tail - start).max(0.0);
                let hi = (head - start).min(len);
                for n in 0..=(hi - lo).ceil() as usize {
                    let d = (lo + n as f32).min(hi);
                    let u = d / len;
                    let dot = (
                        p[0].0 + u * (p[1].0 - p[0].0),
                        p[0].1 + u * (p[1].1 - p[0].1),
                    );
                    self.dot(dot, if head - start - d < 2.0 { PEARL } else { ICE }, 1.0);
                    if p[0].1 == p[1].1 {
                        self.dot((dot.0, dot.1 + 1.0), ICE, 0.5);
                    }
                }
            }
            start += len;
        }
    }

    pub(super) fn scope(&mut self, ages: &[f32], cursor: u16, t: f32) {
        // Horizontal distance is elapsed time, independent of glyph width.
        let elapsed = t * 0.66;
        let width = (2.0 * f32::from(cursor)).min(38.0);
        let mut previous = None;
        let gain = (1.0 - t).sqrt();
        for n in 0..=width as usize {
            let age = n as f32 / 42.0;
            let mut height = 0.0;
            for &hit in ages {
                let d = age - hit - elapsed;
                height += 5.0 * (1.0 - d.abs() / 0.030).max(0.0)
                    - 1.9 * (1.0 - (d + 0.045).abs() / 0.028).max(0.0);
            }
            let x = -(n as f32);
            let y = (6.0 + gain * height).round() as i32;
            let last = previous.unwrap_or(y);
            for step in last.min(y)..=last.max(y) {
                self.dot(
                    (x, step as f32),
                    MINT,
                    1.0 - 0.55 * n as f32 / width.max(1.0),
                );
            }
            previous = Some(y);
            if n == 0 {
                self.dot((x, y as f32), PEARL, 1.0);
            }
        }
    }
}
