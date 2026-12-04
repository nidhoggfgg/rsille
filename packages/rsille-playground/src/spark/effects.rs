//! Paint at Braille-dot resolution. Merge subcell samples before touching the
//! terminal so crossing filaments share a glyph and each cell is restored once.
use super::{Effect, Point, Stroke};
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

#[derive(Clone, Copy)]
pub(super) enum Glyph {
    Dots(Pixel),
    Block(char),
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
    pub(super) fn cells(&self) -> impl Iterator<Item = (Point, Glyph, Color)> + '_ {
        self.cells
            .iter()
            .map(|(&(y, x), cell)| ((x, y), cell.glyph, cell.color))
    }

    pub(super) fn paint(&mut self, stroke: &Stroke, t: f32, cols: u16, rows: u16) {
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
        match stroke.effect {
            Effect::Fountain => brush.fountain(t, (x % 5) as f32 * 0.09),
            Effect::Vortex => brush.vortex(t),
            Effect::Shatter => brush.shatter(t, if cols - x > 3 { 1.0 } else { -1.0 }),
            Effect::Bloom => brush.bloom(t),
            Effect::Ripples => brush.ripples(t),
            Effect::Shadow => self.shadow(stroke.from, stroke.to, t, cols),
            Effect::Comet => brush.comet(stroke.from, stroke.to, t),
            Effect::Chevron => {
                let forward = (y, x) > (stroke.from.1, stroke.from.0);
                brush.chevron(t, if forward { 1.0 } else { -1.0 });
            }
            Effect::Pages => brush.pages(t),
            Effect::Ribbon => brush.ribbon(t, if x >= 7 { -1.0 } else { 1.0 }),
            Effect::Crossing => brush.crossing(t),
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

    fn ribbon(&mut self, t: f32, side: f32) {
        // Unspool two strands toward the restored text, then pull the tails free.
        let head = 1.0 - (1.0 - t).powi(3);
        let tail = t * t;
        for (phase, color) in [(0.0, MINT), (PI, ICE)] {
            self.filament(32, color, |s| {
                let u = tail + (head - tail) * s;
                let wave = (TAU * u + phase).sin();
                (side * 14.0 * u, 2.0 + 6.0 * u + 3.2 * wave)
            });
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

    fn bloom(&mut self, t: f32) {
        let open = 1.0 - (1.0 - t).powi(3);
        for i in 0..5 {
            let angle = PI * (0.08 + 0.21 * i as f32);
            let (sin, cos) = angle.sin_cos();
            let length = (10.0 + 3.0 * sin) * open;
            for edge in [-1.0, 1.0] {
                self.filament(20, [ICE, VIOLET, ROSE, VIOLET, ICE][i], |s| {
                    let u = s + (1.0 - s) * t.powi(3);
                    let bulge = edge * (PI * u).sin() * 2.3 * open;
                    (
                        cos * length * u - sin * bulge,
                        1.0 + sin * length * u + cos * bulge,
                    )
                });
            }
            self.star((cos * length, 1.0 + sin * length), 1.8 * open, VIOLET);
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
