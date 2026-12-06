//! Giant high-contrast Tab completion banner rendered with Unifont bitmaps.
use super::{CellSpan, Color, Frame, Glyph, PEARL};
use rsille_overlay::vt100::Screen;
use std::ops::Range;

const QUADRANTS: [char; 16] = [
    ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
];

const PANEL_BG: Color = [14, 17, 24];
const PANEL_BORDER: Color = [96, 212, 255];
const PREFIX_INK: Color = [160, 222, 255];
const INSERT_INK: Color = [255, 238, 72];

fn scale_color(color: Color, factor: f32) -> Color {
    let f = factor.clamp(0.0, 1.0);
    color.map(|c| (f32::from(c) * f) as u8)
}

#[derive(Clone, Copy)]
enum GlyphScale {
    HalfBlock, // 1 px/col, 2 px/row (8 cols per narrow Unifont glyph)
    Quadrant,  // 2 px/col, 2 px/row (4 cols per narrow Unifont glyph)
}

struct BannerChar {
    ch: char,
    inserted: bool,
    glyph: &'static unifont::Glyph,
}

impl BannerChar {
    fn new(ch: char, inserted: bool) -> Self {
        let glyph = unifont::get_glyph(ch)
            .or_else(|| unifont::get_glyph('\u{fffd}'))
            .or_else(|| unifont::get_glyph('?'))
            .expect("unifont includes ASCII fallback");
        Self {
            ch,
            inserted,
            glyph,
        }
    }

    fn cols(&self, scale: GlyphScale) -> u16 {
        let px = self.glyph.get_width() as u16;
        match scale {
            GlyphScale::HalfBlock => px,
            GlyphScale::Quadrant => px.div_ceil(2),
        }
    }
}

fn banner_width(chars: &[BannerChar], scale: GlyphScale) -> u16 {
    chars.iter().map(|c| c.cols(scale)).sum()
}

fn select_banner(
    text: &str,
    inserted: &Range<usize>,
    max_cols: u16,
    rows: u16,
) -> (Vec<BannerChar>, GlyphScale) {
    let all: Vec<BannerChar> = text
        .chars()
        .enumerate()
        .map(|(i, ch)| BannerChar::new(ch, inserted.contains(&i)))
        .collect();
    if all.is_empty() {
        return (all, GlyphScale::HalfBlock);
    }

    // On short viewports (such as the compact picker preview), Quadrant keeps
    // proportional room horizontally alongside the vertically fitted glyphs.
    if rows >= 8 && banner_width(&all, GlyphScale::HalfBlock) <= max_cols {
        return (all, GlyphScale::HalfBlock);
    }

    // For deep paths, prefer showing the completed tail component at giant
    // HalfBlock size before stepping down to Quadrant.
    if rows >= 8 {
        if let Some(slash) = text
            .char_indices()
            .enumerate()
            .take(inserted.start)
            .filter(|&(_, (_, ch))| ch == '/')
            .map(|(idx, _)| idx)
            .last()
        {
            let mut trimmed = Vec::with_capacity(all.len() - slash + 1);
            trimmed.push(BannerChar::new('…', false));
            trimmed.extend(
                all[slash..]
                    .iter()
                    .map(|c| BannerChar::new(c.ch, c.inserted)),
            );
            if banner_width(&trimmed, GlyphScale::HalfBlock) <= max_cols {
                return (trimmed, GlyphScale::HalfBlock);
            }
        }
    }

    if banner_width(&all, GlyphScale::Quadrant) <= max_cols {
        return (all, GlyphScale::Quadrant);
    }

    // Still wider than the viewport: focus on the newly inserted portion first,
    // or keep head + ellipsis + tail so both the start and ending remain visible.
    let scale = GlyphScale::Quadrant;
    let ellipsis = BannerChar::new('…', false);
    let ellipsis_w = ellipsis.cols(scale);
    if max_cols <= ellipsis_w {
        return (vec![ellipsis], scale);
    }

    if inserted.start > 0 && inserted.start < all.len() {
        let mut focus = vec![BannerChar::new('…', false)];
        focus.extend(
            all[inserted.start..]
                .iter()
                .map(|c| BannerChar::new(c.ch, c.inserted)),
        );
        if banner_width(&focus, scale) <= max_cols {
            return (focus, scale);
        }
    }

    let budget = max_cols - ellipsis_w;
    let head_budget = budget / 2;
    let tail_budget = budget - head_budget;
    let mut head = Vec::new();
    let mut used = 0;
    for item in &all {
        let w = item.cols(scale);
        if used + w > head_budget {
            break;
        }
        head.push(BannerChar::new(item.ch, item.inserted));
        used += w;
    }
    let mut tail = Vec::new();
    let mut tail_used = 0;
    for item in all[head.len()..].iter().rev() {
        let w = item.cols(scale);
        if tail_used + w > tail_budget {
            break;
        }
        tail.push(BannerChar::new(item.ch, item.inserted));
        tail_used += w;
    }
    tail.reverse();
    head.push(ellipsis);
    head.extend(tail);
    (head, scale)
}

impl Frame {
    pub(super) fn magnify(&mut self, text: &str, inserted: &Range<usize>, t: f32, screen: &Screen) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        if cols < 4 || rows < 3 {
            return;
        }

        let fade = if t < 0.80 {
            1.0
        } else {
            (1.0 - (t - 0.80) / 0.20).clamp(0.0, 1.0)
        };
        if fade <= 0.05 {
            return;
        }

        let bordered = rows >= 8 && cols >= 8;
        let pad_x: u16 = if bordered { 2 } else { 1 };
        let max_text_cols = cols.saturating_sub(pad_x * 2);
        if max_text_cols == 0 {
            return;
        }

        let (chars, scale) = select_banner(text, inserted, max_text_cols, rows);
        if chars.is_empty() {
            return;
        }

        // Measure tight vertical pixel bounds across the selected glyphs (at least rows 2..14).
        let mut y_top = 2usize;
        let mut y_bot = 14usize;
        for item in &chars {
            let gw = item.glyph.get_width();
            if y_top > 0 && (0..2).any(|py| (0..gw).any(|px| item.glyph.get_pixel(px, py))) {
                y_top = 0;
            }
            if y_bot < 16 && (14..16).any(|py| (0..gw).any(|px| item.glyph.get_pixel(px, py))) {
                y_bot = 16;
            }
        }
        let px_h = y_bot - y_top;
        let max_text_rows = if bordered {
            rows.saturating_sub(2)
        } else {
            rows
        };
        let text_rows = ((px_h / 2) as u16).min(max_text_rows).max(1);
        let text_cols = banner_width(&chars, scale);

        let box_w = (text_cols + pad_x * 2).min(cols);
        let box_h = if bordered { text_rows + 2 } else { text_rows }.min(rows);
        let left = (cols - box_w) / 2;
        let top = (rows - box_h) / 2;

        let bg = scale_color(PANEL_BG, 0.55 + 0.45 * fade);
        let border_fg = scale_color(
            if t < 0.12 { PEARL } else { PANEL_BORDER },
            0.35 + 0.65 * fade,
        );
        let prefix_fg = scale_color(PREFIX_INK, 0.35 + 0.65 * fade);
        let insert_fg = scale_color(
            if t < 0.14 { PEARL } else { INSERT_INK },
            0.35 + 0.65 * fade,
        );

        // Paint solid dark backdrop + optional crisp high-contrast border.
        for dy in 0..box_h {
            let row = top + dy;
            for dx in 0..box_w {
                let col = left + dx;
                let ch = if bordered {
                    match (dx == 0, dx + 1 == box_w, dy == 0, dy + 1 == box_h) {
                        (true, _, true, _) => '┏',
                        (_, true, true, _) => '┓',
                        (true, _, _, true) => '┗',
                        (_, true, _, true) => '┛',
                        (_, _, true, _) | (_, _, _, true) => '━',
                        (true, _, _, _) | (_, true, _, _) => '┃',
                        _ => ' ',
                    }
                } else {
                    ' '
                };
                self.ink(col, row, Glyph::Tile(ch, bg), border_fg, 1.0);
            }
        }

        // Rasterize each Unifont glyph into crisp HalfBlock or Quadrant tiles.
        let inner_top = top + u16::from(bordered);
        let mut cursor_x = left + pad_x;
        let out_px_h = usize::from(text_rows) * 2;
        let sample_y = |py: usize| -> usize {
            if out_px_h == px_h {
                y_top + py
            } else {
                (y_top + py * px_h / out_px_h).min(15)
            }
        };

        for item in &chars {
            let fg = if item.inserted { insert_fg } else { prefix_fg };
            let gw = item.glyph.get_width();
            let cw = item.cols(scale);
            for dy in 0..text_rows {
                let row = inner_top + dy;
                let sy0 = sample_y(usize::from(dy) * 2);
                let sy1 = sample_y(usize::from(dy) * 2 + 1);
                for dx in 0..cw {
                    let col = cursor_x + dx;
                    if col >= left + box_w.saturating_sub(u16::from(bordered)) {
                        break;
                    }
                    let ch = match scale {
                        GlyphScale::HalfBlock => {
                            let px = usize::from(dx);
                            let top_on = px < gw && item.glyph.get_pixel(px, sy0);
                            let bot_on = px < gw && item.glyph.get_pixel(px, sy1);
                            match (top_on, bot_on) {
                                (false, false) => ' ',
                                (true, false) => '▀',
                                (false, true) => '▄',
                                (true, true) => '█',
                            }
                        }
                        GlyphScale::Quadrant => {
                            let px0 = usize::from(dx) * 2;
                            let px1 = px0 + 1;
                            let mut mask = 0usize;
                            if px0 < gw && item.glyph.get_pixel(px0, sy0) {
                                mask |= 1;
                            }
                            if px1 < gw && item.glyph.get_pixel(px1, sy0) {
                                mask |= 2;
                            }
                            if px0 < gw && item.glyph.get_pixel(px0, sy1) {
                                mask |= 4;
                            }
                            if px1 < gw && item.glyph.get_pixel(px1, sy1) {
                                mask |= 8;
                            }
                            QUADRANTS[mask]
                        }
                    };
                    if ch != ' ' {
                        self.ink(col, row, Glyph::Tile(ch, bg), fg, 1.0);
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(cw);
        }
    }
}

pub(in crate::spark) fn completed_word(
    span: &CellSpan,
    screen: &Screen,
) -> Option<(String, Range<usize>)> {
    let cols = screen.size().1.get();
    let cols_u32 = u32::from(cols);
    let mut inserted = String::new();
    for cell in &span.cells {
        if cell.is_wide_continuation() {
            continue;
        }
        inserted.push_str(cell.contents());
    }
    if inserted.trim().is_empty() {
        return None;
    }
    if inserted.starts_with(char::is_whitespace) {
        let trimmed = inserted.trim().to_owned();
        let len = trimmed.chars().count();
        return (len > 0).then_some((trimmed, 0..len));
    }

    let (start_col, start_row) = span.point(0, cols);
    let span_start = u32::from(start_row) * cols_u32 + u32::from(start_col);
    let line_first = u32::from(super::super::span::first_row(screen, start_row)) * cols_u32;

    // Walk backward across soft-wrapped rows to include the word's typed prefix.
    let mut prefix_cells = Vec::new();
    let mut pos = span_start;
    while pos > line_first {
        pos -= 1;
        let (x, y) = ((pos % cols_u32) as u16, (pos / cols_u32) as u16);
        let Some(cell) = screen.cell(y, x) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        if !cell.has_contents() || text.trim().is_empty() {
            break;
        }
        prefix_cells.push(text.to_owned());
    }
    prefix_cells.reverse();
    let prefix: String = prefix_cells.into_iter().collect();

    let ends_with_space = inserted.ends_with(char::is_whitespace);
    let inserted = inserted.trim_end();

    // Also include any trailing part of the same word when completing mid-word.
    let mut suffix = String::new();
    if !ends_with_space {
        let (end_col, end_row) = span.point(span.cells.len() - 1, cols);
        let line_last = (u32::from(super::super::span::last_row(screen, end_row)) + 1) * cols_u32;
        let mut pos = u32::from(end_row) * cols_u32 + u32::from(end_col) + 1;
        while pos < line_last {
            let (x, y) = ((pos % cols_u32) as u16, (pos / cols_u32) as u16);
            pos += 1;
            let Some(cell) = screen.cell(y, x) else { break };
            if cell.is_wide_continuation() {
                continue;
            }
            let text = cell.contents();
            if !cell.has_contents() || text.trim().is_empty() {
                break;
            }
            suffix.push_str(text);
        }
    }

    let inserted_start = prefix.chars().count();
    let inserted_end = inserted_start + inserted.chars().count();
    let full = format!("{prefix}{inserted}{suffix}");
    Some((full, inserted_start..inserted_end))
}
