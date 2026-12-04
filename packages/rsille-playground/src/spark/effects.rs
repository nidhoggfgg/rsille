//! Paint at Braille-dot resolution. Merge subcell samples before touching the
//! terminal so crossing filaments share a glyph and each cell is restored once.
use super::{CellSpan, Effect, Point, Stroke};
use rsille::canvas::braille::{Pixel, PixelOp};
use std::{
    collections::BTreeMap,
    f32::consts::{PI, TAU},
};

type Color = [u8; 3];
type Dot = (f32, f32);

const MINT: Color = [94, 238, 177];
const ICE: Color = [124, 221, 255];
const AMBER: Color = [255, 166, 80];
const ROSE: Color = [246, 116, 160];
const VIOLET: Color = [180, 138, 255];
const PEARL: Color = [255, 249, 212];

pub(super) enum Glyph {
    Dots(Pixel),
    Block(char),
    Echo(rsille_overlay::vt100::Cell),
    Tint,
    Crocodile,
}

impl Default for Glyph {
    fn default() -> Self {
        Self::Dots(Pixel::new())
    }
}

#[derive(Default)]
struct Cell {
    glyph: Glyph,
    color: Color,
    light: f32,
}

#[derive(Default)]
pub(super) struct Frame {
    // In row order so neighboring touched cells can be restored in one span.
    cells: BTreeMap<(u16, u16), Cell>,
}

impl Frame {
    pub(super) fn cells(self) -> impl Iterator<Item = (Point, Glyph, Color)> {
        self.cells
            .into_iter()
            .map(|((y, x), cell)| ((x, y), cell.glyph, cell.color))
    }

    pub(super) fn paint(
        &mut self,
        stroke: &Stroke,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (x, y) = stroke.to;
        let up = y >= 3 || y >= rows - 1 - y;
        let mut brush = Brush {
            frame: self,
            cols,
            rows,
            origin: (2.0 * f32::from(x) + 0.5, 4.0 * f32::from(y) + 1.5),
            vertical: if up { -1.0 } else { 1.0 },
            // Keep the last few dots visible through the decay, then extinguish.
            exposure: (1.0 - t.powi(3)).max(0.0),
        };
        match &stroke.effect {
            Effect::Relay(hits) => brush.relay(hits, x, t),
            Effect::Highlight(span) => self.highlight(span, t, cols),
            Effect::Swallow(span) => self.chomp(span, true, t, screen),
            Effect::Release(span) => self.chomp(span, false, t, screen),
            Effect::Fountain => brush.fountain(t, (x % 5) as f32 * 0.09),
            Effect::Vortex => brush.vortex(t),
            Effect::Shatter => brush.shatter(t, if cols - x > 3 { 1.0 } else { -1.0 }),
            Effect::Ripples => brush.ripples(t),
            Effect::Shadow => self.shadow(stroke.from, stroke.to, t, cols),
            Effect::Comet => brush.comet(stroke.from, stroke.to, t),
            Effect::Chevron => {
                let forward = (y, x) > (stroke.from.1, stroke.from.0);
                brush.chevron(t, if forward { 1.0 } else { -1.0 });
            }
            Effect::Pages => brush.pages(t),
            Effect::Crossing => brush.crossing(t),
        }
    }

    fn ink(&mut self, x: u16, y: u16, glyph: Glyph, color: Color, light: f32) {
        self.cells.insert(
            (y, x),
            Cell {
                glyph,
                color: color.map(|v| (f32::from(v) * light) as u8),
                light,
            },
        );
    }

    fn highlight(&mut self, span: &CellSpan, t: f32, cols: u16) {
        let head = ((span.cells.len() - 1) as f32 * t).round() as usize;
        for i in head.saturating_sub(7)..=head {
            let cell = &span.cells[i];
            if !cell.has_contents() {
                continue;
            }
            let (x, y) = span.point(i, cols);
            let lag = (head - i).saturating_sub(usize::from(cell.is_wide()));
            let color = if lag == 0 { PEARL } else { VIOLET };
            self.ink(
                x,
                y,
                Glyph::Tint,
                color,
                (1.0 - t.powi(4)) / (1.0 + 0.22 * lag as f32),
            );
        }
    }

    fn chomp(
        &mut self,
        span: &CellSpan,
        swallow: bool,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
    ) {
        let cols = screen.size().1.get();
        let len = span.cells.len();
        let travel = t * t * (3.0 - 2.0 * t);
        let progress = if swallow { 1.0 - travel } else { travel };
        let mut mouth = (len as f32 * progress).round() as usize;
        if span
            .cells
            .get(mouth)
            .is_some_and(|c| c.is_wide_continuation())
        {
            mouth = mouth.saturating_sub(1);
        }
        // The same boundary runs backwards on yank. Mask the shell's already
        // restored letters ahead of it and leave each revealed glyph in place.
        let color = if swallow { AMBER } else { MINT };
        for i in 0..len {
            let cell = &span.cells[i];
            if !cell.has_contents() {
                continue;
            }
            let glyph = if i < mouth && swallow {
                Glyph::Echo(cell.clone())
            } else if i >= mouth && !swallow {
                Glyph::Block(' ')
            } else if !swallow && (mouth - i) <= 4 {
                Glyph::Tint
            } else {
                continue;
            };
            let (x, y) = span.point(i, cols);
            self.ink(x, y, glyph, color, 1.0);
        }

        let (x, y) = span.point(mouth, cols);
        if cols < 2 {
            return;
        }
        let x = x.min(cols - 2);
        let (cy, cx) = screen.cursor_position();
        // Prefer the bite point. When it straddles the cursor, a wide glyph
        // or a soft wrap, perch in two empty cells just above or below it.
        for row in [Some(y), y.checked_sub(1), y.checked_add(1)]
            .into_iter()
            .flatten()
        {
            let (Some(left), Some(right)) = (screen.cell(row, x), screen.cell(row, x + 1)) else {
                continue;
            };
            if left.is_wide_continuation()
                || right.is_wide()
                || (cy == row && (x..=x + 1).contains(&cx.min(cols - 1)))
                || (x + 2 == cols && screen.row_wrapped(row))
                || (row != y
                    && [left, right]
                        .iter()
                        .any(|c| c.has_contents() && c.contents() != " "))
            {
                continue;
            }
            self.ink(x, row, Glyph::Crocodile, color, 1.0);
            break;
        }
    }

    fn shadow(&mut self, from: Point, to: Point, t: f32, cols: u16) {
        // Follow the command through soft wraps. The tail starts at the old
        // cursor and catches up after the head reaches the destination.
        let cols = i64::from(cols);
        let index = |(x, y): Point| i64::from(y) * cols + i64::from(x);
        let start = index(from);
        let delta = index(to) - start;
        let distance = delta.abs();
        const ARRIVAL: f32 = 0.75;
        let travel = (t / ARRIVAL).min(1.0);
        let head =
            (distance as f64 * f64::from(travel * travel * (3.0 - 2.0 * travel))).round() as i64;
        // Let the dense core thin into smoke. After arrival the same gradient
        // flows through each remaining cell, revealing the command underneath.
        const LENGTH: usize = 14;
        let dissolve = ((t - ARRIVAL) / (1.0 - ARRIVAL)).max(0.0);
        for lag in 0..LENGTH {
            let depth = lag as f32 / LENGTH as f32 + dissolve;
            let block = match depth {
                d if d < 0.17 => '█',
                d if d < 0.40 => '▓',
                d if d < 0.69 => '▒',
                d if d < 1.0 => '░',
                _ => break,
            };
            let color = [82.0, 85.0, 108.0].map(|v| (v * (1.0 - 0.53 * depth)) as u8);
            let offset = head - lag as i64;
            if offset < 0 {
                break;
            }
            let pos = start + offset * delta.signum();
            self.cells.insert(
                ((pos / cols) as u16, (pos % cols) as u16),
                Cell {
                    glyph: Glyph::Block(block),
                    color,
                    light: 1.0,
                },
            );
        }
    }
}

struct Brush<'a> {
    frame: &'a mut Frame,
    cols: u16,
    rows: u16,
    origin: Dot,
    vertical: f32,
    exposure: f32,
}

impl Brush<'_> {
    fn dot(&mut self, (x, y): Dot, color: Color, intensity: f32) {
        let x = (self.origin.0 + x).round() as i32;
        let y = (self.origin.1 + self.vertical * y).round() as i32;
        let light = self.exposure * intensity;
        if x < 0
            || x >= i32::from(self.cols) * 2
            || y < 0
            || y >= i32::from(self.rows) * 4
            || light < 0.07
        {
            return;
        }
        let cell = self
            .frame
            .cells
            .entry(((y / 4) as u16, (x / 2) as u16))
            .or_default();
        if let Glyph::Dots(dots) = &mut cell.glyph {
            dots.set(x, 3 - y % 4);
        }
        if light >= cell.light {
            cell.light = light;
            cell.color = color.map(|channel| (f32::from(channel) * light) as u8);
        }
    }

    // A short luminous filament sampled along its motion path. The leading
    // point stays bright while older samples leave a lower-intensity tail.
    fn filament(&mut self, steps: usize, color: Color, path: impl Fn(f32) -> Dot) {
        for i in 0..=steps {
            let u = i as f32 / steps as f32;
            self.dot(path(u), color, 0.28 + 0.72 * u);
        }
    }

    fn star(&mut self, (x, y): Dot, radius: f32, color: Color) {
        for i in 1..=radius.round() as i32 {
            let d = i as f32;
            let light = 1.0 - 0.6 * d / radius.max(1.0);
            for (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d)] {
                self.dot((x + dx, y + dy), color, light);
            }
        }
        self.dot((x, y), PEARL, 1.0);
    }

    fn relay(&mut self, hits: &[u16], cursor: u16, t: f32) {
        const BLUE: Color = [82, 158, 255];
        let height = |col: u16| [3.0, 8.0, 5.0, 10.0, 4.0][usize::from(col) % 5];
        let last = hits.len() as f32;
        let pulse = last * (0.25 + 0.75 * (t / 0.72).min(1.0));
        let tail = last * ((t - 0.23) / 0.72).clamp(0.0, 1.0);
        for (i, (&left, right)) in hits
            .iter()
            .zip(hits.iter().copied().skip(1).chain([cursor]))
            .enumerate()
        {
            let dx = 2.0 * (f32::from(left) - f32::from(cursor));
            let width = 2.0 * f32::from(right - left);
            // Each contact shares a vertex with the next bolt. Its height stays
            // tied to the typed column as the burst slides along the line.
            let (a, b) = (height(left), height(right));
            for step in 0..=12 {
                let u = step as f32 / 12.0;
                let phase = i as f32 + u;
                if phase < tail {
                    continue;
                }
                let y = a + (b - a) * u;
                let point = (dx + width * u, y);
                self.dot(point, BLUE, 0.88);
                if (phase - pulse).abs() < 0.8 {
                    self.dot(point, ICE, 1.0);
                }
                if left % 4 == 1 {
                    self.dot((dx - 3.0 * u, a + 3.5 * u), VIOLET, 0.72);
                }
            }
        }
        let height = height(cursor);
        self.filament(12, ICE, |u| (1.5 * (PI * u).sin(), height * (1.0 - u) + u));
        if t > 0.5 {
            self.star((0.0, 2.0), 3.0 * (PI * (t - 0.5) * 2.0).sin(), ICE);
        }
    }

    fn fountain(&mut self, t: f32, tilt: f32) {
        // Unequal velocities keep successive key strikes from forming a comb.
        for (i, (vx, vy)) in [(-9.0, 20.0), (-3.5, 27.0), (6.0, 22.0), (11.0, 15.0)]
            .into_iter()
            .enumerate()
        {
            let path = |u: f32| (vx * u + tilt * vy * u, 1.0 + vy * u - 15.0 * u * u);
            self.filament(9, [ICE, MINT, MINT, VIOLET][i], |s| {
                path((t - (1.0 - s) * 0.32).max(0.0))
            });
            if i == 1 {
                self.star(path(t), 1.6 * (1.0 - t), MINT);
            }
        }
    }

    fn chevron(&mut self, t: f32, direction: f32) {
        // The arrow rises just above the caret so repeated steps stay legible.
        let tip = -2.0 + 5.0 * t;
        for wing in [-1.0, 1.0] {
            self.filament(8, ICE, |s| {
                (
                    direction * (tip - 3.0 * (1.0 - s)),
                    3.0 + wing * 2.5 * (1.0 - s),
                )
            });
        }
    }

    fn pages(&mut self, t: f32) {
        // Three page edges lift in succession, curling at the corners.
        for (delay, color) in [(0.0, VIOLET), (0.13, ICE), (0.26, MINT)] {
            if t < delay {
                continue;
            }
            let u = (t - delay) / (1.0 - delay);
            for side in [-1.0, 1.0] {
                self.filament(16, color, |s| {
                    let edge = 1.0 - s;
                    (
                        side * edge * (2.0 + 8.0 * u),
                        2.0 + 10.0 * u + 2.5 * edge * edge,
                    )
                });
            }
        }
    }

    fn crossing(&mut self, t: f32) {
        // The sparks trade places on opposite sides of a small ellipse.
        for (phase, color) in [(0.0, ROSE), (PI, AMBER)] {
            let path = |u: f32| {
                let (sin, cos) = (PI * u + phase).sin_cos();
                (-1.5 + 5.0 * cos, 4.0 + 2.8 * sin)
            };
            self.filament(14, color, |s| path((t - 0.35 * (1.0 - s)).max(0.0)));
            self.star(path(t), 1.5 * (1.0 - t), color);
        }
    }

    fn vortex(&mut self, t: f32) {
        for arm in 0..3 {
            let color = [AMBER, ROSE, AMBER][arm];
            self.filament(22, color, |s| {
                let age = (t - 0.22 * (1.0 - s)).max(0.0);
                let radius = (1.0 - age).powf(1.35);
                let angle = TAU * (arm as f32 / 3.0 + 0.82 * age) - (1.0 - s) * 1.6;
                (
                    radius * (4.0 + 6.7 * angle.cos()),
                    1.0 + radius * (4.5 + 4.0 * angle.sin()),
                )
            });
        }
        self.star((0.0, 1.8), 2.8 * t * t, AMBER);
    }

    fn shatter(&mut self, t: f32, direction: f32) {
        // Each shard is a narrow triangle, with a bright point and split tail.
        for (i, (dx, dy)) in [
            (14.0, 2.0),
            (13.0, 9.0),
            (6.0, 12.0),
            (1.0, 8.0),
            (10.0, -2.0),
        ]
        .into_iter()
        .enumerate()
        {
            let reach = 1.0 - (1.0 - t).powi(3);
            let tip = (direction * dx * reach, 1.0 + dy * reach - 2.0 * t * t);
            let length = 0.30 * (1.0 - t);
            for edge in [-1.0, 1.0] {
                self.filament(8, [ROSE, AMBER, ROSE, VIOLET, ROSE][i], |s| {
                    (
                        tip.0 - direction * dx * length * (1.0 - s),
                        tip.1 + (1.0 - s) * (-dy * length + edge),
                    )
                });
            }
        }
    }

    fn ripples(&mut self, t: f32) {
        for (delay, color) in [(0.0, ICE), (0.22, VIOLET)] {
            if t < delay {
                continue;
            }
            let r = ((t - delay) / (1.0 - delay)).sqrt();
            for i in 0..64 {
                let a = TAU * i as f32 / 64.0;
                self.dot(
                    (12.0 * r * a.cos(), 1.8 + 3.4 * r * a.sin()),
                    color,
                    0.6 + 0.32 * (a + t * 5.0).cos(),
                );
            }
        }
        self.star((0.0, 2.0 + (PI * t).sin() * 7.0), 1.7 * (1.0 - t), ICE);
    }

    fn comet(&mut self, from: Point, to: Point, t: f32) {
        let dx = 2.0 * (f32::from(from.0) - f32::from(to.0));
        let dy = 4.0 * (f32::from(from.1) - f32::from(to.1)) * self.vertical;
        let distance = dx.hypot(dy);
        let head = (1.0 - (1.0 - t).powi(4)).max(0.06);
        let tail = (head - 0.72 * (1.0 - t)).max(0.0);
        let path = |u: f32, offset: f32| {
            let bow = (PI * u).sin();
            (
                dx * (1.0 - u),
                dy * (1.0 - u) + bow * (distance * 0.22).min(9.0) + offset * bow,
            )
        };
        let samples = ((distance * (head - tail)).ceil() as usize).clamp(8, 160);
        for (offset, color) in [(-1.8, VIOLET), (0.0, ICE)] {
            self.filament(samples, color, |s| path(tail + (head - tail) * s, offset));
        }
        self.star(path(head, 0.0), 3.7 * (1.0 - t), ICE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spark::Gesture;
    use rsille_overlay::Screen;

    #[test]
    fn completion_tints_only_letters_and_yank_reveals_them_behind_the_emoji() {
        let mut shell = Screen::new(3, 24, (1, 1)).unwrap();
        shell.feed(b"say ");
        let before = CellSpan::before_cursor(shell.grid());
        shell.feed("ab水cd".as_bytes());
        let screen = shell.grid();
        let span = before.edit(screen, Gesture::Complete).unwrap();
        let mut flash = Frame::default();
        flash.highlight(&span, 0.65, 24);
        assert!(!flash.cells.is_empty());
        assert!(flash.cells().all(|((x, y), glyph, _)| y == 0
            && (4..10).contains(&x)
            && matches!(glyph, Glyph::Tint)));

        let mut frame = Frame::default();
        frame.chomp(&span, false, 0.5, screen);
        assert!(matches!(frame.cells[&(0, 4)].glyph, Glyph::Tint));
        assert!(matches!(frame.cells[&(0, 6)].glyph, Glyph::Crocodile));
        assert!(matches!(frame.cells[&(0, 8)].glyph, Glyph::Block(' ')));
    }
}
