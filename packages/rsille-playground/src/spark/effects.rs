//! Compose text, block shapes and Braille strokes into one restorable cell layer.
mod arcade;
mod cinema;

pub(super) const CHOMPS_PER_SECOND: f32 = 5.0;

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

const FLAP_MS: u64 = 176;

// When neither side fits, use the larger visible space. Ties go below.
fn prefer_below(row: u16, rows: u16, reach: u16) -> bool {
    let below = rows - 1 - row;
    below >= reach || below >= row
}

fn adjacent_rows(row: u16) -> impl Iterator<Item = u16> {
    [row.checked_add(1), row.checked_sub(1)]
        .into_iter()
        .flatten()
}

pub(super) fn flipboard_millis(span: &CellSpan) -> u64 {
    // Cap the wave delay so long paths settle promptly.
    FLAP_MS + 22 * span.cells.len().saturating_sub(1).min(20) as u64
}

pub(super) enum Glyph {
    Dots(Pixel),
    Block(char),
    Paper(char),
    PaperEcho(rsille_overlay::vt100::Cell),
    Flap(char),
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
        cover: bool,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (x, y) = stroke.to;
        let mut brush = Brush::new(self, stroke.to, cols, rows, t);
        match &stroke.effect {
            Effect::ComicPanels => self.comic_panels(stroke, t, screen),
            Effect::HardDrop(span) => self.hard_drop(span, t, screen, cover),
            Effect::Chomp { phase } => brush.chomp(*phase, t),
            Effect::Seismic => {
                let (row, col) = screen.cursor_position();
                let space = if col == 0 {
                    (cols - 1, row.saturating_sub(1))
                } else {
                    (col - 1, row)
                };
                Brush::new(self, space, cols, rows, t).seismic(t);
            }
            Effect::DitherDrift { span, width, older } => {
                self.dither_drift(span, *width, *older, t, screen)
            }
            Effect::CubeTurn(span) => self.cube_turn(span, t, screen, cover),
            Effect::Roll { span, returning } => self.roll(span, *returning, t, screen, cover),
            Effect::TerrainScan(span) => self.terrain_scan(span, t, screen, cover),
            Effect::HardCut { span, width, older } => {
                self.hard_cut(span, *width, *older, t, screen, cover)
            }
            Effect::Lightcycle => brush.lightcycle(stroke.from, stroke.to, t),
            Effect::Scope(ages) => brush.maybe_on_blank(screen, !cover).scope(ages, x, t),
            Effect::Gravity { span, returning } => self.gravity(span, *returning, t, screen, cover),
            Effect::Inkbrush(span) => self.inkbrush(span, t, screen, cover),
            Effect::Etching { span, width } => self.etching(span, *width, t, screen),
            Effect::Grapple => brush
                .maybe_on_blank(screen, !cover)
                .grapple(stroke.from.0, x, t),
            Effect::Ember => self.ember(stroke, t, screen),
            Effect::Slash(span) => self.slash(span, t, false, screen, cover),
            Effect::Rejoin(span) => self.slash(span, 1.0 - t, true, screen, cover),
            Effect::Overprint(span) => self.overprint(span, t, screen, cover),
            Effect::TapeSeek {
                span,
                width,
                older,
                phase,
            } => self.tape_seek(span, *width, *older, *phase, t, screen, cover),
            Effect::Flipboard(span) => self.flipboard(span, t, cols),
            Effect::Relay(hits) => brush.relay(hits, x, t),
            Effect::Zipper(span) => self.zipper(span, t, screen, cover),
            Effect::Portals => {
                self.portal(stroke.from, cols, rows, t, false);
                self.portal(stroke.to, cols, rows, t, true);
            }
            Effect::Swallow(span) => self.chomp(span, true, t, screen, cover),
            Effect::Release(span) => self.chomp(span, false, t, screen, cover),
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

    fn ember(&mut self, stroke: &Stroke, t: f32, screen: &rsille_overlay::vt100::Screen) {
        let cols = u32::from(screen.size().1.get());
        let index = |(x, y): Point| u32::from(y) * cols + u32::from(x);
        let end = index(stroke.to);
        // A combining mark can change the glyph just behind a stationary caret.
        let start = index(stroke.from).min(end.saturating_sub(1));
        let mut age = t;
        // A single PTY echo may contain several typed characters.
        for pos in (start.saturating_sub(1)..end).rev() {
            let (x, y) = ((pos % cols) as u16, (pos / cols) as u16);
            let Some(cell) = screen.cell(y, x) else { break };
            if pos < start && !cell.is_wide() {
                break;
            }
            if cell.is_wide_continuation() {
                continue;
            }
            if !cell.has_contents() || cell.contents() == " " || age >= 1.0 {
                break;
            }
            let (a, b, mix) = if age < 0.45 {
                (PEARL, AMBER, (age / 0.45).powi(2))
            } else {
                (AMBER, [151, 61, 43], (age - 0.45) / 0.55)
            };
            let color = std::array::from_fn(|i| {
                (f32::from(a[i]) * (1.0 - mix) + f32::from(b[i]) * mix) as u8
            });
            self.ink(x, y, Glyph::Tint, color, 1.0);
            age += 0.25;
        }
    }

    // When covering output is off, offset impressions only land on empty paper,
    // including both columns of a wide glyph. The baseline still goes through
    // the usual mark guards.
    fn blank_run(screen: &rsille_overlay::vt100::Screen, x: u16, y: u16, width: u16) -> bool {
        (0..width).all(|dx| {
            x.checked_add(dx)
                .and_then(|col| screen.cell(y, col))
                .is_some_and(|c| {
                    !c.is_wide_continuation() && (!c.has_contents() || c.contents() == " ")
                })
        })
    }

    fn in_bounds(screen: &rsille_overlay::vt100::Screen, x: u16, y: u16, width: u16) -> bool {
        let (rows, cols) = screen.size();
        y < rows.get() && x.checked_add(width).is_some_and(|end| end <= cols.get())
    }

    fn can_paint(
        screen: &rsille_overlay::vt100::Screen,
        x: u16,
        y: u16,
        width: u16,
        cover: bool,
    ) -> bool {
        if cover {
            Self::in_bounds(screen, x, y, width)
        } else {
            Self::blank_run(screen, x, y, width)
        }
    }

    // Prefer an empty adjacent row so neighboring text stays legible when space
    // exists, and fall back to covering it when covering output is enabled.
    fn adjacent_row(
        screen: &rsille_overlay::vt100::Screen,
        x: u16,
        y: u16,
        width: u16,
        cover: bool,
    ) -> Option<u16> {
        adjacent_rows(y)
            .find(|&row| Self::blank_run(screen, x, row, width))
            .or_else(|| {
                cover
                    .then(|| adjacent_rows(y).find(|&row| Self::in_bounds(screen, x, row, width)))
                    .flatten()
            })
    }

    fn slash(
        &mut self,
        span: &CellSpan,
        t: f32,
        rejoin: bool,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        const RED: Color = [255, 39, 65];
        let cols = screen.size().1.get();
        let count = span.cells.len() as f32;
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.is_wide_continuation() || cell.contents() == " " {
                continue;
            }
            let (x, y) = span.point(i, cols);
            let width = if cell.is_wide() { 2 } else { 1 };
            let edge = x.checked_add(1).and_then(|head| {
                Self::adjacent_row(screen, head, y, width, cover).map(|row| (head, row))
            });
            // Give each letter the same cut, staggered by its place in the word.
            let age = t - 0.42 * (i as f32 + 0.5) / count;
            if age < 0.0 {
                self.ink(x, y, Glyph::Echo(cell.clone()), RED, 1.0);
            } else if age < 0.10 {
                self.ink(x, y, Glyph::Block('╱'), PEARL, 1.0);
                if let Some((tip, row)) = edge {
                    self.ink(tip, row, Glyph::Block('╱'), PEARL, 1.0);
                }
            } else {
                // The two red faces shear in opposite directions, hold, then fade.
                let light = (1.0 - (age - 0.30).max(0.0) / 0.26).clamp(0.0, 1.0);
                if light > 0.0 {
                    for dx in 0..width {
                        self.ink(x + dx, y, Glyph::Block('▄'), RED, light);
                        if let Some((head, row)) = edge {
                            self.ink(head + dx, row, Glyph::Block('▀'), RED, light);
                        }
                    }
                } else if rejoin {
                    // On yank the shell has already inserted the new word.
                    // Hide it until the returning blade reaches this column.
                    self.ink(x, y, Glyph::Block(' '), RED, 1.0);
                }
            }
        }
    }

    fn overprint(
        &mut self,
        span: &CellSpan,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        const MAGENTA: Color = [251, 55, 153];
        const CYAN: Color = [28, 219, 236];
        let cols = screen.size().1.get();
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.is_wide_continuation() || cell.contents() == " " {
                continue;
            }
            let (x, y) = span.point(i, cols);
            if t < 0.52 {
                let width = if cell.is_wide() { 2 } else { 1 };
                let shift = u16::from(t < 0.25);
                if let Some(plate) = x.checked_add(shift) {
                    if let Some(row) = Self::adjacent_row(screen, plate, y, width, cover) {
                        self.ink(plate, row, Glyph::Echo(cell.clone()), MAGENTA, 1.0);
                    }
                }
            }
            let color = if t < 0.22 {
                MAGENTA
            } else if t < 0.60 {
                CYAN
            } else {
                PEARL
            };
            self.ink(x, y, Glyph::Tint, color, 1.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tape_seek(
        &mut self,
        span: &CellSpan,
        width: usize,
        older: bool,
        phase: f32,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        let cols = screen.size().1.get();
        let sweep = (phase + t / 0.70).fract();
        for i in 0..width {
            let (x, y) = span.point(i, cols);
            if t >= 0.70 {
                // A final horizontal tracking slip snaps back into register.
                if t < 0.81 && i + 1 < width && x + 1 < cols {
                    if let Some(cell) = screen
                        .cell(y, x)
                        .filter(|c| c.has_contents() && !c.is_wide() && !c.is_wide_continuation())
                    {
                        self.ink(x + 1, y, Glyph::Echo(cell.clone()), ICE, 0.85);
                    }
                }
                continue;
            }
            // Tilt the tracking band a little across the command. Upper and
            // lower half blocks give six vertical positions in three rows.
            let skew = 0.14 * i as f32 / width as f32;
            let step = ((sweep * 1.14 - skew).clamp(0.0, 0.999) * 6.0) as i16;
            let level = if older { 5 - step } else { step };
            if step < 2 {
                match span.cells.get(i) {
                    Some(old) if old.is_wide_continuation() => {}
                    Some(old) if old.has_contents() => {
                        self.ink(x, y, Glyph::Echo(old.clone()), VIOLET, 0.8)
                    }
                    _ => self.ink(x, y, Glyph::Block(' '), VIOLET, 1.0),
                }
            } else {
                self.ink(x, y, Glyph::Tint, ICE, 1.0);
            }
            let row = match level / 2 {
                0 => y.checked_sub(1),
                1 => Some(y),
                _ => y.checked_add(1),
            };
            if let Some(row) =
                row.filter(|&row| row == y || Self::can_paint(screen, x, row, 1, cover))
            {
                let stripe = if level % 2 == 0 { '▀' } else { '▄' };
                self.ink(
                    x,
                    row,
                    Glyph::Block(stripe),
                    if step == 2 || step == 3 { PEARL } else { ICE },
                    1.0,
                );
            }
        }
    }

    fn gravity(
        &mut self,
        span: &CellSpan,
        returning: bool,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (cx, cy) = span.point(0, cols);
        // Put the core just off the edit line so the real caret remains visible.
        let core_y = Self::adjacent_row(screen, cx, cy, 1, cover).unwrap_or(cy);
        let time = if returning { 1.0 - t } else { t };
        let mut brush =
            Brush::new(self, (cx, core_y), cols, rows, 0.0).maybe_on_blank(screen, !cover);
        let radius = 1.0 + 6.0 * (PI * time).sin();
        for i in 0..36 {
            let angle = i as f32 * TAU / 36.0 + 5.0 * time;
            brush.dot(
                (radius * angle.cos(), 0.45 * radius * angle.sin()),
                VIOLET,
                time.min(0.8),
            );
        }
        brush.star((0.0, 0.0), 2.8 * time, PEARL);
        if returning && time > 0.02 {
            for (i, _) in span
                .cells
                .iter()
                .enumerate()
                .filter(|(_, cell)| cell.has_contents())
            {
                let (x, y) = span.point(i, cols);
                self.ink(x, y, Glyph::Block(' '), VIOLET, 1.0);
            }
        }
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.is_wide_continuation() || cell.contents() == " " {
                continue;
            }
            let (x, y) = span.point(i, cols);
            let lag = 0.18 * i as f32 / span.cells.len() as f32;
            let u = ((time - lag) / (0.87 - lag)).clamp(0.0, 1.0);
            if u >= 1.0 {
                continue;
            }
            let angle = 1.25 * TAU * u + i as f32 * 0.8;
            let orbit = (PI * u).sin();
            let ghost_x =
                (f32::from(x) + (f32::from(cx) - f32::from(x)) * u + 3.5 * orbit * angle.cos())
                    .round();
            let ghost_y =
                (f32::from(y) + (f32::from(core_y) - f32::from(y)) * u + 1.8 * orbit * angle.sin())
                    .round();
            if ghost_x < 0.0
                || ghost_y < 0.0
                || ghost_y >= f32::from(rows)
                || ghost_x + u8::from(cell.is_wide()) as f32 >= f32::from(cols)
            {
                continue;
            }
            let pos = (ghost_x as u16, ghost_y as u16);
            if pos == (x, y)
                || Self::can_paint(screen, pos.0, pos.1, 1 + u16::from(cell.is_wide()), cover)
                || (returning && pos.1 == y && pos.0 >= cx && pos.0 <= x)
            {
                self.ink(
                    pos.0,
                    pos.1,
                    Glyph::Echo(cell.clone()),
                    if i % 3 == 0 { PEARL } else { ICE },
                    1.0 - 0.35 * u,
                );
            }
        }
    }

    fn inkbrush(
        &mut self,
        span: &CellSpan,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let length = span.cells.len();
        // A single completed glyph gets a dab of wet ink instead of a long flourish.
        if length == 1 + usize::from(span.cells[0].is_wide()) {
            let (x, y) = span.point(0, cols);
            if t < 0.20 {
                self.ink(x, y, Glyph::Block('⣶'), [218, 204, 171], 1.0);
            } else if t < 0.70 {
                self.ink(x, y, Glyph::Tint, PEARL, 1.0);
            }
            return;
        }
        let head = (length + 3) as f32 * (1.0 - (1.0 - t).powi(2));
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.is_wide_continuation() {
                continue;
            }
            let (x, y) = span.point(i, cols);
            let behind = head - i as f32;
            if behind < 0.0 {
                self.ink(x, y, Glyph::Block(' '), PEARL, 1.0);
            } else if behind < 2.5 {
                // A loaded brush at the leading edge splits into dry bristles in its wake.
                let grain = if behind < 0.8 {
                    '⣿'
                } else if i % 2 == 0 {
                    '⠿'
                } else {
                    '⣒'
                };
                self.ink(x, y, Glyph::Block(grain), [218, 204, 171], 1.0);
            } else if behind < 4.5 {
                self.ink(x, y, Glyph::Tint, PEARL, 1.0);
            }
        }
        let (x, y) = span.point((head as usize).min(length - 1), cols);
        let mut brush = Brush::new(self, (x, y), cols, rows, t).maybe_on_blank(screen, !cover);
        let flick = (head - length as f32 + 1.0).clamp(0.0, 3.0);
        brush.filament(14, [230, 115, 83], |u| {
            (3.0 * u * flick, 1.0 + u * u * (3.0 + flick))
        });
    }

    fn etching(
        &mut self,
        span: &CellSpan,
        width: usize,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
    ) {
        let cols = screen.size().1.get();
        // Fixed thresholds keep the paper grain still as its density changes.
        const GRAIN: [usize; 8] = [0, 4, 6, 2, 3, 7, 5, 1];
        for i in 0..width {
            let (x, y) = span.point(i, cols);
            let old = span.cells.get(i);
            let new = screen.cell(y, x);
            let age = (t - 0.17 * i as f32 / width as f32) / 0.83;
            if age < 0.17 {
                match old {
                    Some(cell) if cell.is_wide_continuation() => {}
                    Some(cell) if cell.has_contents() => {
                        self.ink(x, y, Glyph::Echo(cell.clone()), PEARL, 0.95)
                    }
                    _ => self.ink(x, y, Glyph::Block(' '), PEARL, 1.0),
                }
            } else if age < 0.83
                && (old.is_some_and(|c| c.has_contents()) || new.is_some_and(|c| c.has_contents()))
            {
                let density = (8.0 * ((age - 0.50).abs() / 0.33)).round() as usize;
                let mut grain = Pixel::new();
                for (j, &threshold) in GRAIN.iter().enumerate() {
                    if (threshold + i * 3) % 8 <= density {
                        grain.set((j % 2) as i32, (j / 2) as i32);
                    }
                }
                self.ink(x, y, Glyph::Block(grain.to_char()), [213, 213, 202], 0.95);
            } else if age >= 0.83 {
                self.ink(x, y, Glyph::Tint, PEARL, 0.94);
            }
        }
    }

    fn flipboard(&mut self, span: &CellSpan, t: f32, cols: u16) {
        let duration = flipboard_millis(span) as f32;
        let step = (duration - FLAP_MS as f32) / span.cells.len().saturating_sub(1).max(1) as f32;
        for (i, cell) in span.cells.iter().enumerate() {
            if !cell.has_contents() || cell.contents() == " " || cell.is_wide_continuation() {
                continue;
            }
            let ms = t * duration - i as f32 * step;
            // Idle seam, two hinged faces, then a brief flash of the real letter.
            // The placeholders are ASCII or single-column block elements.
            let (glyph, color) = if ms < 0.0 {
                (Glyph::Flap('-'), [146, 112, 79])
            } else if ms < 32.0 {
                (Glyph::Flap('▀'), AMBER)
            } else if ms < 72.0 {
                let face = b"Q5K39RX7"[(i + cell.contents().as_bytes()[0] as usize) % 8];
                (Glyph::Flap(char::from(face)), PEARL)
            } else if ms < 108.0 {
                (Glyph::Flap('▄'), AMBER)
            } else if ms < FLAP_MS as f32 {
                (Glyph::Tint, PEARL)
            } else {
                continue;
            };
            let (x, y) = span.point(i, cols);
            self.ink(x, y, glyph, color, 1.0);
        }
    }

    fn zipper(
        &mut self,
        span: &CellSpan,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
    ) {
        let cols = screen.size().1.get();
        let last = span.cells.len() - 1;
        // Start the slider before the span so even a single tooth travels inward.
        const OPEN: f32 = 6.0;
        let slider = (t / 0.76).min(1.0) * (last as f32 + OPEN) - OPEN;
        let head = slider.max(0.0) as usize;
        let light = 1.0 - t.powi(4);
        for i in head.saturating_sub(7)..=(head + OPEN as usize).min(last) {
            let (x, y) = span.point(i, cols);
            let ahead = i as f32 - slider;
            if ahead <= 0.0 {
                let cell = &span.cells[i];
                if cell.has_contents() {
                    let lag = head.saturating_sub(i + usize::from(cell.is_wide()));
                    let tint = if lag == 0 { PEARL } else { VIOLET };
                    self.ink(x, y, Glyph::Tint, tint, light / (1.0 + 0.22 * lag as f32));
                }
            } else {
                // Two staggered rows of hooked teeth funnel into the text baseline.
                let gap = (ahead / OPEN).min(1.0) * 9.0;
                for (side, tip) in [(-1.0, 0), (1.0, 1)] {
                    let dot_y = (4.0 * f32::from(y) + 1.5 + side * gap).round() as i32;
                    let Ok(row) = u16::try_from(dot_y.div_euclid(4)) else {
                        continue;
                    };
                    if row == y || !Self::can_paint(screen, x, row, 1, cover) {
                        continue;
                    }
                    let h = 3 - dot_y.rem_euclid(4);
                    let mut tooth = Pixel::new();
                    tooth
                        .set(tip, h)
                        .set(tip, (h + side as i32).clamp(0, 3))
                        .set(1 - tip, h);
                    self.ink(x, row, Glyph::Dots(tooth), ICE, light * (1.0 - 0.035 * gap));
                }
            }
        }
        if t >= 0.76 {
            let (x, y) = span.point(last, cols);
            if let Some(row) = Self::adjacent_row(screen, x, y, 1, cover) {
                self.ink(x, row, Glyph::Block('✦'), PEARL, light);
            }
        }
    }

    fn portal(&mut self, (cx, cy): Point, cols: u16, rows: u16, t: f32, arrival: bool) {
        let phase = if arrival { (t - 0.22) / 0.78 } else { t / 0.86 };
        if !(0.0..1.0).contains(&phase) {
            return;
        }
        // Open quickly, hold the full silhouette, then dim while the rim contracts.
        let opening = 1.0 - (1.0 - (phase / 0.20).min(1.0)).powi(2);
        let closing = ((phase - 0.62) / 0.38).clamp(0.0, 1.0);
        let radius = 1.3 + 5.0 * opening * (1.0 - 0.55 * closing * closing);
        let light = 1.0 - closing * closing * (3.0 - 2.0 * closing);
        let side = if cx < cols / 2 { 1.0 } else { -1.0 };
        let pearl = side * 8.0 * if arrival { phase } else { 1.0 - phase };
        let rim = if arrival {
            [116, 255, 198]
        } else {
            [205, 158, 255]
        };

        // Center the ellipse on the cursor baseline, clipping its rim at screen edges.
        let half_width = radius * 0.64;
        let half_height = radius * 0.90;
        for y in cy.saturating_sub(1)..=cy.saturating_add(1).min(rows - 1) {
            let row_offset = 4.0 * (f32::from(cy) - f32::from(y));
            for x in cx.saturating_sub(4)..=cx.saturating_add(4).min(cols - 1) {
                let mut dots = Pixel::new();
                let mut color = rim;
                for col in 0..2 {
                    let dx = 2.0 * (f32::from(x) - f32::from(cx)) + col as f32 - 0.5;
                    for h in 0..4 {
                        let dy = row_offset + h as f32 - 1.5;
                        if dy.abs() < 1.0 && (dx - pearl).abs() <= 0.90 {
                            dots.set(col, h);
                            color = PEARL;
                        } else if (dx / half_width).powi(2) + (dy / half_height).powi(2) <= 1.0
                            && (dx / (half_width * 0.64)).powi(2)
                                + (dy / (half_height * 0.72)).powi(2)
                                >= 1.0
                        {
                            dots.set(col, h);
                        }
                    }
                }
                if dots != Pixel::new() {
                    self.ink(x, y, Glyph::Dots(dots), color, light);
                }
            }
        }
    }

    fn chomp(
        &mut self,
        span: &CellSpan,
        swallow: bool,
        t: f32,
        screen: &rsille_overlay::vt100::Screen,
        cover: bool,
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
        // or a soft wrap, perch in two empty cells just above or below it,
        // falling back to covering neighboring output when enabled.
        let fits = |row: u16, require_blank: bool| {
            let (Some(left), Some(right)) = (screen.cell(row, x), screen.cell(row, x + 1)) else {
                return false;
            };
            !(left.is_wide_continuation()
                || right.is_wide()
                || (cy == row && (x..=x + 1).contains(&cx.min(cols - 1)))
                || (x + 2 == cols && screen.row_wrapped(row))
                || (require_blank
                    && [left, right]
                        .iter()
                        .any(|c| c.has_contents() && c.contents() != " ")))
        };
        let perch = fits(y, false)
            .then_some(y)
            .or_else(|| adjacent_rows(y).find(|&row| fits(row, true)))
            .or_else(|| {
                cover
                    .then(|| adjacent_rows(y).find(|&row| fits(row, false)))
                    .flatten()
            });
        if let Some(row) = perch {
            self.ink(x, row, Glyph::Crocodile, color, 1.0);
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
    blank_only: Option<&'a rsille_overlay::vt100::Screen>,
}

impl<'a> Brush<'a> {
    fn new(frame: &'a mut Frame, (x, y): Point, cols: u16, rows: u16, t: f32) -> Self {
        Self {
            frame,
            cols,
            rows,
            origin: (2.0 * f32::from(x) + 0.5, 4.0 * f32::from(y) + 1.5),
            vertical: if prefer_below(y, rows, 3) { 1.0 } else { -1.0 },
            blank_only: None,
            exposure: (1.0 - t.powi(3)).max(0.0),
        }
    }

    fn maybe_on_blank(mut self, screen: &'a rsille_overlay::vt100::Screen, enabled: bool) -> Self {
        if enabled {
            self.blank_only = Some(screen);
        }
        self
    }

    fn dot(&mut self, (x, y): Dot, color: Color, intensity: f32) {
        let x = (self.origin.0 + x).round() as i32;
        let y = (self.origin.1 + self.vertical * y).round() as i32;
        let light = self.exposure * intensity;
        if x < 0
            || x >= i32::from(self.cols) * 2
            || y < 0
            || y >= i32::from(self.rows) * 4
            || self
                .blank_only
                .is_some_and(|s| !Frame::blank_run(s, (x / 2) as u16, (y / 4) as u16, 1))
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

    fn grapple(&mut self, from: u16, to: u16, t: f32) {
        let start = 2.0 * (f32::from(from) - f32::from(to));
        let hook = (t / 0.28).min(1.0);
        let pull = ((t - 0.44) / 0.40).clamp(0.0, 1.0);
        let slack =
            (1.0 - ((t - 0.28) / 0.16).clamp(0.0, 1.0)) * start.abs().mul_add(0.10, 2.0).min(8.0);
        let handle = start * (1.0 - pull * pull);
        let tip = start * (1.0 - hook);
        let bounce = 2.0 * (PI * ((t - 0.84) / 0.16).clamp(0.0, 1.0)).sin();
        let steps = ((handle - tip).abs() as usize).clamp(6, 200);
        self.filament(steps, ICE, |u| {
            (
                handle + (tip - handle) * u,
                3.0 + slack * (PI * u).sin() + bounce,
            )
        });
        self.filament(7, PEARL, |u| {
            (tip + start.signum() * 2.5 * u, 3.0 + bounce + 3.5 * u)
        });
        if t >= 0.28 {
            self.star((handle, 3.0 + bounce), 2.0, AMBER);
        }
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
        // The arrow sits just off the caret so repeated steps stay legible.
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
    fn fountain_prefers_below_and_turns_up_near_the_bottom() {
        let shell = Screen::new(9, 24, (1, 1)).unwrap();
        for (row, below) in [(0, true), (5, true), (6, false), (8, false)] {
            let stroke = Stroke {
                from: (7, row),
                to: (8, row),
                start: std::time::Instant::now(),
                effect: Effect::Fountain,
            };
            let mut frame = Frame::default();
            frame.paint(&stroke, 0.45, shell.grid(), true);
            let mut off_line = frame.cells().map(|((_, y), _, _)| y).filter(|&y| y != row);
            assert!(off_line.next().is_some_and(|y| (y > row) == below));
            assert!(off_line.all(|y| (y > row) == below));
        }
    }

    #[test]
    fn portals_light_the_departure_before_the_arrival_without_a_connecting_trail() {
        let shell = Screen::new(8, 60, (1, 1)).unwrap();
        let stroke = Stroke {
            from: (1, 0),
            to: (58, 7),
            start: std::time::Instant::now(),
            effect: Effect::Portals,
        };
        for (t, departure, arrival) in [
            (0.2, true, false),
            (0.5, true, true),
            (0.75, true, true),
            (0.92, false, true),
        ] {
            let mut frame = Frame::default();
            frame.paint(&stroke, t, shell.grid(), true);
            let points: Vec<_> = frame.cells().map(|(p, _, _)| p).collect();
            assert!(points
                .iter()
                .all(|&(x, y)| (x < 8 && y <= 1) || (x > 51 && (6..=7).contains(&y))));
            assert_eq!(points.iter().any(|&(x, y)| x < 8 && y < 4), departure);
            assert_eq!(points.iter().any(|&(x, y)| x > 51 && y > 3), arrival);
        }
    }

    #[test]
    fn arrival_portal_holds_its_three_row_rim_before_fading() {
        for ms in [500, 800, 1080] {
            let t = ms as f32 / Effect::Portals.lifetime().as_millis() as f32;
            let mut frame = Frame::default();
            frame.portal((12, 1), 24, 3, t, true);
            let rim = &frame.cells[&(0, 12)];
            if ms <= 800 {
                assert!(frame.cells.contains_key(&(1, 10)) && frame.cells.contains_key(&(1, 14)));
                assert!(frame.cells.keys().all(|&(_, x)| (10..=14).contains(&x)));
                assert!(frame.cells.contains_key(&(0, 12)) && frame.cells.contains_key(&(2, 12)));
                assert_eq!(rim.light, 1.0);
            } else {
                assert!(rim.light > 0.1 && rim.light < 0.8);
            }
        }
    }

    #[test]
    fn even_a_single_completed_letter_draws_both_teeth_inward() {
        let mut shell = Screen::new(7, 20, (1, 1)).unwrap();
        shell.feed(b"\x1b[4;1Hcd p");
        let before = CellSpan::capture(shell.grid(), Gesture::Complete);
        shell.feed(b"/");
        let span = before.edit(shell.grid(), Gesture::Complete).unwrap();
        for (t, rows) in [(0.0, [1, 5]), (0.5, [2, 4])] {
            let mut frame = Frame::default();
            frame.zipper(&span, t, shell.grid(), true);
            let teeth: Vec<_> = frame
                .cells()
                .filter_map(|((x, y), glyph, _)| {
                    assert_eq!(x, 4);
                    matches!(glyph, Glyph::Dots(_)).then_some(y)
                })
                .collect();
            assert_eq!(teeth, rows);
        }
        let mut closed = Frame::default();
        closed.zipper(&span, 0.8, shell.grid(), true);
        assert!(matches!(closed.cells[&(3, 4)].glyph, Glyph::Tint));
    }

    #[test]
    fn zipper_clasps_at_the_end_of_a_wrapped_wide_completion() {
        let mut shell = Screen::new(4, 8, (1, 1)).unwrap();
        shell.feed(b"abcde");
        let before = CellSpan::capture(shell.grid(), Gesture::Complete);
        shell.feed("def水".as_bytes());
        let span = before.edit(shell.grid(), Gesture::Complete).unwrap();
        let mut frame = Frame::default();
        frame.zipper(&span, 0.80, shell.grid(), true);
        // The text above 水 occupies the first row. The clasp falls below it.
        assert!(matches!(frame.cells[&(2, 1)].glyph, Glyph::Block('✦')));
        assert!(matches!(frame.cells[&(1, 0)].glyph, Glyph::Tint));
        assert!(!frame.cells.contains_key(&(1, 1))); // wide continuation
    }

    #[test]
    fn completion_tints_only_letters_and_yank_reveals_them_behind_the_emoji() {
        let mut shell = Screen::new(3, 24, (1, 1)).unwrap();
        shell.feed(b"say ");
        let before = CellSpan::capture(shell.grid(), Gesture::Complete);
        shell.feed("ab水cd".as_bytes());
        let screen = shell.grid();
        let span = before.edit(screen, Gesture::Complete).unwrap();
        let mut flash = Frame::default();
        flash.zipper(&span, 0.5, screen, true);
        let cells: Vec<_> = flash.cells().collect();
        assert!(cells.iter().all(|((x, _), _, _)| (4..10).contains(x)));
        assert!(cells
            .iter()
            .any(|((_, y), g, _)| *y == 0 && matches!(g, Glyph::Tint)));
        assert!(cells
            .iter()
            .any(|((_, y), g, _)| *y == 1 && matches!(g, Glyph::Dots(_))));

        let mut frame = Frame::default();
        frame.chomp(&span, false, 0.5, screen, true);
        assert!(matches!(frame.cells[&(0, 4)].glyph, Glyph::Tint));
        assert!(matches!(frame.cells[&(0, 6)].glyph, Glyph::Crocodile));
        assert!(matches!(frame.cells[&(0, 8)].glyph, Glyph::Block(' ')));
    }
}
