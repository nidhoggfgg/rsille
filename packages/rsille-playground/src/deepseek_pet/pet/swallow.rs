//! A side-on swimming bite, aligned to the same cell that the shell will erase.
use super::{animation, FRAMES_PER_TICK, SIDE};

use crate::deepseek_pet::food::BITE_RADII;

pub(super) const DURATION_TICKS: u16 = 28;
pub(super) const BITE_TICK: u16 = 20;
const CONTACT: u16 = BITE_TICK * FRAMES_PER_TICK as u16;
const TURN: u16 = 12;
const COAST_END: u16 = CONTACT + 8;
const END: u16 = DURATION_TICKS * FRAMES_PER_TICK as u16 - 1;
const SURFACE: u16 = END - 8;
const DELIGHT: u16 = CONTACT + 5;
const LIPS: (usize, usize) = (280, 194);

fn ease(frame: u16, from: u16, to: u16) -> f32 {
    let t = f32::from(frame.saturating_sub(from).min(to - from)) / f32::from(to - from);
    t * t * (3.0 - 2.0 * t)
}

fn pulse(frame: u16, start: u16, peak: u16, end: u16) -> f32 {
    ease(frame, start, peak) * (1.0 - ease(frame, peak, end))
}

#[derive(Clone, Copy)]
pub(super) struct Swim {
    pub cell: (u16, u16),
    pub leftward: bool,
    pub output: bool,
    pub crossed: u16,
}

impl Swim {
    /// Only emit columns newly reached by the lips, even if the terminal repaints
    /// or several display frames are skipped. Count from the untrimmed bite edge.
    pub fn next_strip(&mut self, phase: u16, mouth: u16) -> Option<std::ops::RangeInclusive<u16>> {
        if !self.output || phase < TURN + 5 {
            return None;
        }
        let radius = i32::from(BITE_RADII[0]);
        let direction = if self.leftward { -1 } else { 1 };
        let start = i32::from(self.cell.0) - direction * radius;
        let count = if phase >= CONTACT {
            2 * radius + 1
        } else {
            (1 + direction * (i32::from(mouth) - start)).clamp(0, 2 * radius)
        } as u16;
        if count <= self.crossed {
            return None;
        }
        let from = start + direction * i32::from(self.crossed);
        let to = start + direction * i32::from(count - 1);
        self.crossed = count;
        let left = from.min(to).max(1);
        let right = from.max(to).min(i32::from(u16::MAX));
        (left <= right).then(|| left as u16..=right as u16)
    }

    pub fn lips(self) -> (usize, usize) {
        (
            if self.leftward {
                SIDE - 1 - LIPS.0
            } else {
                LIPS.0
            },
            LIPS.1,
        )
    }

    pub fn position(
        self,
        phase: u16,
        base: (u32, u32),
        limit: (u32, u32),
        side: usize,
        cell: (u16, u16),
    ) -> (u32, u32) {
        let lips = self.lips();
        let contact = |coord: u16, pitch: u16, lip: usize, max: u32| {
            ((f32::from(coord) - 0.5) * f32::from(pitch) - (lip * side / SIDE) as f32)
                .clamp(0.0, max as f32)
        };
        let radius = BITE_RADII[0];
        let start_col = if self.leftward {
            self.cell.0.saturating_add(radius)
        } else {
            self.cell.0.saturating_sub(radius).max(1)
        };
        let end_col = if !self.output {
            self.cell.0
        } else if self.leftward {
            self.cell.0.saturating_sub(radius).max(1)
        } else {
            self.cell.0.saturating_add(radius)
        };
        let cx = contact(end_col, cell.0, lips.0, limit.0);
        let cy = contact(self.cell.1, cell.1, lips.1, limit.1);
        let direction = if self.leftward { -1.0 } else { 1.0 };
        let start = contact(start_col, cell.0, lips.0, limit.0);
        let coast = (cx + direction * side as f32 * 0.08).clamp(0.0, limit.0 as f32);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let x = match phase {
            0..TURN => mix(base.0 as f32, start, ease(phase, 0, TURN)),
            TURN..CONTACT => mix(start, cx, ease(phase, TURN, CONTACT)),
            CONTACT..COAST_END => mix(cx, coast, ease(phase, CONTACT, COAST_END)),
            _ => mix(coast, base.0 as f32, ease(phase, COAST_END, END)),
        };
        let y = mix(
            base.1 as f32,
            cy,
            ease(phase, 0, TURN + 4) * (1.0 - ease(phase, COAST_END, END)),
        );
        // A little upward kick as she tucks the last letter into her cheek.
        let kick = side as f32 * 0.09 * pulse(phase, CONTACT, DELIGHT, END);
        (
            x.round() as u32,
            (y - kick).clamp(0.0, limit.1 as f32).round() as u32,
        )
    }
}

pub(super) fn frame(phase: u16) -> usize {
    if phase < TURN {
        animation::MORPH.frame(phase / 3)
    } else if phase >= SURFACE {
        animation::UNMORPH.frame(((phase - SURFACE) / 2).min(animation::UNMORPH.duration - 1))
    } else {
        animation::CHASE.frame(2) // level profile, with its smile at LIPS
    }
}

/// Expression on the level whale tile, in its original right-facing coordinates.
#[derive(Clone, Copy)]
pub(super) struct Face {
    upper: f32,
    lower: f32,
    blush: f32,
    smiling: bool,
}

impl Face {
    pub(super) fn at(phase: u16) -> Option<Self> {
        if !(TURN + 1..SURFACE).contains(&phase) {
            return None;
        }
        // Two soft nibbles. Keep a small opening between bites as the letters pass.
        let nibble = 0.36
            + 0.64 * pulse(phase, TURN, TURN + 12, TURN + 24)
            + 0.55 * pulse(phase, TURN + 24, CONTACT - 12, CONTACT);
        let opening = |lag| {
            ease(phase, TURN + lag, TURN + 10 + lag)
                * (1.0 - ease(phase, CONTACT - 9 + lag, CONTACT))
        };
        Some(Self {
            upper: nibble * opening(0),
            lower: nibble * opening(1),
            blush: ease(phase, TURN + 5, TURN + 18) * (1.0 - ease(phase, DELIGHT + 4, SURFACE)),
            smiling: (CONTACT - 1..SURFACE - 2).contains(&phase),
        })
    }

    pub(super) fn pixel(self, tile: &[u8], x: usize, y: usize) -> Option<[u8; 4]> {
        let sample = |x: usize, y: usize| tile[(y * SIDE + x) * 4..][..4].try_into().unwrap();
        if self.smiling && (224..248).contains(&x) && (162..193).contains(&y) {
            // Continue the blue/cream boundary behind a little upside-down U.
            let dx = x.abs_diff(236);
            let lid = 175
                + if dx < 5 {
                    0
                } else if dx < 9 {
                    3
                } else {
                    6
                };
            if dx <= 10 && (lid..lid + 4).contains(&y) {
                return Some(sample(235, 180));
            }
            return Some(if y >= 187 {
                sample(221, 194)
            } else {
                sample(220, y.min(184))
            });
        }
        if (203..=227).contains(&x) && (194..=206).contains(&y) {
            let dx = (x as f32 - 215.0) / 12.0;
            let dy = (y as f32 - 200.0) / 6.0;
            if dx * dx + dy * dy < self.blush {
                return Some([247, 165, 183, 255]);
            }
        }
        if self.lower == 0.0 && self.upper == 0.0 {
            return None;
        }
        if !(248..=288).contains(&x) || !(174..=258).contains(&y) {
            return None;
        }
        let sample = |x: f32, y: f32| -> [u8; 4] { sample(x.round() as usize, y.round() as usize) };
        let x = x as f32;
        let y = y as f32;
        let along = ((x - 248.0) / 37.0).clamp(0.0, 1.0);
        // Follow the little U in the resting smile. Both lips meet on this same
        // curve, leaving the original cheek and outline continuous at closure.
        let smile = |x: f32| 190.0 + 6.0 * (1.0 - ((x - 262.0) / 13.0).powi(2)).max(0.0);
        let seam = smile(x);
        let upper = seam - 7.5 * self.upper * along;
        // At the tip the chin swings back as it drops. The cheek anchors the
        // hinge and the underside of the belly takes up the motion gradually.
        let retract = 8.0 * self.lower * along * along;
        let lower = smile(x + retract) + 25.0 * self.lower * along;
        if y <= upper {
            let t = ((y - 174.0) / (upper - 174.0)).clamp(0.0, 1.0);
            return Some(sample(x, y + (seam - upper) * t));
        }
        if y >= lower {
            let t = ((258.0 - y) / (258.0 - lower)).clamp(0.0, 1.0);
            let sx = x + retract * t;
            return Some(sample(sx, y - (lower - smile(sx)) * t));
        }

        let depth = (y - upper) / (lower - upper);
        let opening = lower - upper;
        let lip_ink = sample(x, seam);
        if lip_ink[3] == 0 {
            return Some([0; 4]);
        }
        // A rounded fold at the back gives the tongue a surface to sit on.
        // The outer third stays open so letters can pass between the lips.
        let fold = 0.74 - 0.17 * (4.0 * depth * (1.0 - depth));
        let edge = (y - upper).min(lower - y);
        let ink: [u8; 4] = if edge < (opening * 0.15).min(2.4)
            && (depth < 0.5 || sample(x + retract, smile(x + retract))[3] != 0)
        {
            [29, 23, 57, 255]
        } else if along < fold {
            if depth > 0.80 - 0.19 * (1.0 - ((along - 0.48) / 0.30).powi(2)).max(0.0) {
                [235, 146, 158, 255]
            } else {
                [94, 56, 82, 255]
            }
        } else {
            [0; 4]
        };
        // A subpixel slit reveals only a fraction of its interior. This also
        // keeps a single dark scanline from flashing across the whole snout.
        let coverage = (opening / 2.0).min(1.0);
        Some(std::array::from_fn(|i| {
            (f32::from(lip_ink[i]) * (1.0 - coverage) + f32::from(ink[i]) * coverage).round() as u8
        }))
    }
}
