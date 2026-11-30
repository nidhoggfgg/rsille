//! Buffered terminal output with cell-level and line-level frame comparison.

use crossterm::{
    cursor::{MoveTo, MoveToColumn, MoveToNextLine, MoveToPreviousLine},
    style::{Attribute, Attributes, Color, Colors, Print, ResetColor, SetAttributes, SetColors},
    terminal::{Clear, ClearType, EndSynchronizedUpdate},
};
#[cfg(feature = "raster")]
use crossterm::{
    cursor::{RestorePosition, SavePosition},
    terminal::BeginSynchronizedUpdate,
};
use log::debug;

use crate::{
    area::{Position, Size},
    buffer::Buffer,
    chunk::Chunk,
    style::Stylized,
    Builder, Draw, DrawErr, DrawUpdate,
};

/// Tracks the style actually written to the terminal within one frame.
/// Missing cell colors mean terminal defaults, not inheritance from the
/// previously emitted cell (which may be far away during a sparse diff).
#[derive(Default)]
struct TerminalStyleState {
    foreground: Option<Color>,
    background: Option<Color>,
    attributes: Attributes,
}

impl TerminalStyleState {
    fn reset(&mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        crossterm::queue!(out, ResetColor)?;
        *self = Self::default();
        Ok(())
    }

    fn queue(&mut self, cell: &Stylized, out: &mut impl std::io::Write) -> std::io::Result<()> {
        if cell.is_empty() || cell.width() == 0 {
            return Ok(());
        }

        let attributes = cell.style.attr.unwrap_or_default();
        if attributes != self.attributes || attributes.has(Attribute::Reset) {
            // SGR 0 also clears colors. Apply attributes first and reapply
            // colors afterwards, including when the cell explicitly resets.
            if !self.attributes.is_empty() || attributes.has(Attribute::Reset) {
                self.reset(out)?;
            }
            crossterm::queue!(out, SetAttributes(attributes))?;
            self.attributes = attributes;
        }

        let foreground = cell
            .style
            .colors
            .and_then(|c| c.foreground)
            .filter(|c| *c != Color::Reset);
        let background = cell
            .style
            .colors
            .and_then(|c| c.background)
            .filter(|c| *c != Color::Reset);
        let changes = Colors {
            foreground: (foreground != self.foreground)
                .then_some(foreground.unwrap_or(Color::Reset)),
            background: (background != self.background)
                .then_some(background.unwrap_or(Color::Reset)),
        };
        crossterm::queue!(out, SetColors(changes))?;
        self.foreground = foreground;
        self.background = background;
        cell.queue_symbol(out)
    }
}

/// Draws `T` into a reusable buffer and writes terminal commands to `W`.
///
/// Construct with [`Builder::build_render`]. Absolute rendering emits changed
/// cells; inline rendering compares whole lines and uses relative cursor
/// movement. This type does not set up or restore terminal modes.
#[derive(Debug, Clone, Default)]
pub struct Render<W, T> {
    pub(crate) pos: Position,
    pub(crate) buffer: Buffer,
    pub(crate) thing: T,
    out: W,
    clear: bool,
    append_newline: bool,
    inline_mode: bool,
    previous_inline_height: u16,
    inline_viewport_height: Option<u16>,
    #[cfg(feature = "raster")]
    inline_raster_padding: u16,
    // Saved bottom-row anchor while a native inline frame is being written.
    // Retained after I/O failure so recovery never needs an absolute position.
    #[cfg(feature = "raster")]
    inline_raster_checkpoint: Option<u16>,
    // Output may have stopped between cursor commands; cleanup must not erase
    // relative to an unknown anchor after a failed write or flush.
    output_uncertain: bool,
    used_height: u16,
    #[cfg(feature = "raster")]
    inline_clipped_height: u16, // Restored before the next draw, which may be text-only.
    #[cfg(feature = "raster")]
    raster: super::raster::RasterPresenter,
}

impl<W, T> Render<W, T>
where
    W: std::io::Write,
    T: Draw,
{
    /// Draws a complete frame, writes its changes, and flushes the writer.
    ///
    /// Resets terminal colors and attributes before any drawing or clearing.
    /// Each emitted cell uses its resolved buffer style; unspecified colors
    /// and attributes use terminal defaults rather than the preceding cell.
    ///
    /// On success, saves the frame for comparison and clears the working
    /// buffer. The size returned by [`Draw::draw`] is ignored.
    ///
    /// Inline drawing runs once at the requested height, bounded by the viewport.
    /// If that frame contains native raster content, bottom rows are clipped as
    /// needed to reserve Sixel guard rows. This preserves drawing side effects
    /// and raster sampling geometry rather than invoking a second layout pass.
    ///
    /// # Errors
    ///
    /// Returns drawing failures converted to [`std::io::Error`], or errors
    /// from writing or flushing output. Raster frames require a compiled backend,
    /// verified terminal capabilities and valid physical cell metrics.
    /// Unsupported composition, output modes and resource limits are rejected
    /// before frame output; raster content never falls back to characters.
    /// A preflight error preserves the last displayed frame for the next diff.
    /// A write or flush error invalidates that history for repaint.
    pub fn render(&mut self) -> std::io::Result<()> {
        #[cfg(debug_assertions)]
        let start = std::time::Instant::now();

        if let Err(error) = self.draw_frame() {
            self.buffer.discard_frame();
            return Err(error);
        }
        #[cfg(feature = "raster")]
        let result = {
            let plan = match self.prepare_raster_frame() {
                Ok(plan) => plan,
                Err(error) => {
                    self.buffer.discard_frame();
                    return Err(error);
                }
            };
            self.write_raster_frame(plan)
        };
        #[cfg(not(feature = "raster"))]
        let result = self.write_text_frame();
        if let Err(error) = result {
            // A partial write can invalidate the displayed frame. Repaint from scratch
            // on retry; the presenter separately remembers uncertain graphics.
            self.buffer.clear_content();
            #[cfg(feature = "raster")]
            if self.raster.needs_protocol_recovery() {
                // Cancel partial DCS/CSI before releasing a synchronized frame.
                // Keep the presenter uncertain: a failed writer may reject this
                // cleanup too, so the next frame must repeat it and fully repaint.
                let _ = self.out.write_all(b"\x18\x1b\\");
                if let Some(height) = self.inline_raster_checkpoint {
                    let _ = crossterm::queue!(self.out, RestorePosition);
                    self.previous_inline_height = height;
                    self.inline_raster_padding = 0;
                }
                let _ = crossterm::queue!(self.out, EndSynchronizedUpdate, ResetColor);
                let _ = self.out.flush();
            }
            return Err(error);
        }
        #[cfg(debug_assertions)]
        debug!(
            target: "render",
            "render complete: duration={:.2?}",
            start.elapsed()
        );
        Ok(())
    }

    fn draw_frame(&mut self) -> std::io::Result<()> {
        debug!(
            target: "render",
            "render start: mode={}, size={}x{}",
            if self.inline_mode { "inline" } else { "fullscreen" },
            self.buffer.size().width,
            self.buffer.size().height
        );

        // the position in chunk should be (0, 0), the render already move to the target position
        let buffer_size = self.buffer.size();
        #[cfg(feature = "raster")]
        if self.inline_mode {
            self.used_height = self
                .used_height
                .saturating_add(self.inline_clipped_height)
                .min(self.inline_height_limit());
            self.inline_clipped_height = 0;
        }
        // In inline mode, use used_height to ensure borders render within visible area
        let render_size = if self.inline_mode {
            Size {
                width: buffer_size.width,
                height: self.used_height,
            }
        } else {
            buffer_size
        };
        let chunk = Chunk::new(&mut self.buffer, render_size.into())?;
        self.thing.draw(chunk)?;
        Ok(())
    }

    #[cfg(feature = "raster")]
    fn prepare_raster_frame(&mut self) -> std::io::Result<super::raster::RasterPlan> {
        if self.inline_mode && !self.append_newline {
            // Draw exactly once: Draw may advance application state. Decide from
            // this frame's ownership, not capabilities or the previous frame.
            let padding = self.raster.inline_padding_rows(&self.buffer)?;
            let height = self.inline_height_limit().saturating_sub(padding);
            if padding > 0 && height == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "inline viewport is too short for raster content and Sixel padding",
                ));
            }
            self.inline_clipped_height = self.used_height.saturating_sub(height);
            self.used_height = self.used_height.min(height);
            self.buffer.clip_inline_rows(self.used_height);
        }

        // Inline tiles are anchored relative to the cursor after reserving rows,
        // not to the startup screen coordinates (which can move during scrolling).
        let raster_origin = if self.inline_mode {
            Position::default()
        } else {
            self.pos
        };
        self.raster.prepare(
            &self.buffer,
            raster_origin,
            self.inline_mode
                .then_some(self.previous_inline_height.max(self.used_height).max(1)),
            self.append_newline,
            self.inline_mode && self.previous_inline_height > self.used_height,
        )
    }

    fn write_text_frame(&mut self) -> std::io::Result<()> {
        self.output_uncertain = true;
        crossterm::queue!(self.out, ResetColor)?;
        if self.clear && self.buffer.previous().is_none() {
            crossterm::queue!(self.out, Clear(ClearType::All))?;
        }
        if self.inline_mode {
            self.render_inline()?;
        } else {
            self.render_fullscreen(false)?;
        }
        if self.append_newline {
            crossterm::queue!(self.out, Print("\n"))?;
        }
        self.out.flush()?;
        self.output_uncertain = false;
        self.buffer.clear();
        Ok(())
    }

    #[cfg(feature = "raster")]
    fn write_raster_frame(
        &mut self,
        raster_plan: super::raster::RasterPlan,
    ) -> std::io::Result<()> {
        let recovering = self.raster.needs_protocol_recovery();
        let synchronized = raster_plan.native || raster_plan.clear || raster_plan.overlay_frame;
        if !synchronized && !recovering && !raster_plan.has_commands() {
            self.write_text_frame()?;
            self.raster.commit(raster_plan);
            return Ok(());
        }
        if raster_plan.overlay_frame
            && !raster_plan.clear
            && !raster_plan.has_commands()
            && !self.output_uncertain
            && !self.append_newline
            && (!self.inline_mode
                || (self.previous_inline_height == self.used_height
                    && self.inline_raster_padding == raster_plan.inline_padding))
            && if raster_plan.uses_kitty() {
                self.buffer.text_diff()
            } else {
                self.buffer.native_diff(raster_plan.damage_pixels)
            }
            .is_some_and(|mut diff| diff.next().is_none())
        {
            self.raster.commit(raster_plan);
            self.buffer.clear();
            return Ok(());
        }
        self.output_uncertain = true;
        if recovering {
            // A prior writer failure may have prevented even the best-effort
            // terminator from reaching the terminal. Cancel an incomplete DCS
            // before issuing SGR/ED commands on the recovered writer.
            self.out.write_all(b"\x18\x1b\\")?;
            crossterm::queue!(self.out, EndSynchronizedUpdate)?;
            if let Some(height) = self.inline_raster_checkpoint {
                crossterm::queue!(self.out, RestorePosition)?;
                self.previous_inline_height = height;
                self.inline_raster_padding = 0;
            }
            self.inline_raster_checkpoint = None;
            self.raster.cleanup_kitty(&mut self.out)?;
        }
        self.raster.begin(&raster_plan);
        // A flush is not an atomic terminal repaint. Hide the intermediate
        // clear/text/tile passes on terminals supporting DEC mode 2026, including
        // cleanup when raster content is removed from the frame.
        if synchronized {
            crossterm::queue!(self.out, BeginSynchronizedUpdate)?;
        }

        // Match the frame-local style cache to the real terminal before
        // drawing or erasing. Cursor movement and clearing do not reset SGR.
        crossterm::queue!(self.out, ResetColor)?;

        let inline_raster = self.inline_mode
            && (raster_plan.native || raster_plan.clear || raster_plan.overlay_frame);
        if !inline_raster
            && (raster_plan.clear
                || (self.clear
                    && self.buffer.previous().is_none()
                    && !(recovering && raster_plan.uses_kitty())))
        {
            // Native output is enabled only for hosts that verified ED 2 erases
            // graphics. Spaces/EL are not assumed to remove old Sixel pixels.
            crossterm::queue!(self.out, Clear(ClearType::All))?;
        }
        if raster_plan.clear {
            self.buffer.reset_diff();
        }

        // Inline mode: use relative positioning with line-level differential rendering
        if inline_raster {
            self.render_inline_raster(&raster_plan)?;
        } else if self.inline_mode {
            self.render_inline()?;
        } else if !raster_plan.uses_kitty() && (raster_plan.native || raster_plan.overlay_frame) {
            self.render_raster_characters(&raster_plan)?;
        } else {
            self.render_fullscreen(raster_plan.uses_kitty())?;
        }
        if !inline_raster && !raster_plan.sixel_tiles().is_empty() {
            crossterm::queue!(self.out, SavePosition)?;
            for (x, y, bytes) in raster_plan.sixel_tiles() {
                crossterm::queue!(self.out, MoveTo(self.pos.x + x, self.pos.y + y))?;
                if let Err(error) = self.out.write_all(bytes) {
                    // Best effort DCS termination and cursor restoration on a
                    // recoverable writer failure. The next frame fully clears.
                    let _ = self.out.write_all(b"\x1b\\");
                    let _ = crossterm::queue!(self.out, RestorePosition, ResetColor);
                    let _ = self.out.flush();
                    return Err(error);
                }
            }
            crossterm::queue!(self.out, RestorePosition, ResetColor)?;
        }

        if !inline_raster && !raster_plan.kitty_commands().is_empty() {
            self.out.write_all(raster_plan.kitty_commands())?;
        }

        if self.append_newline {
            crossterm::queue!(self.out, Print("\n"))?;
        }

        if synchronized {
            crossterm::queue!(self.out, EndSynchronizedUpdate)?;
        }
        // Commit display history only after the entire synchronized frame flushes.
        self.out.flush()?;
        if inline_raster {
            self.previous_inline_height = self.used_height;
            self.inline_raster_padding = raster_plan.inline_padding;
            self.inline_raster_checkpoint = None;
        }
        self.raster.commit(raster_plan);
        self.output_uncertain = false;

        // Save current buffer for next frame's diff
        self.buffer.clear();

        Ok(())
    }

    /// Leaves the successfully rendered inline region in terminal history and
    /// starts a fresh region below it. Native graphics history is terminal-dependent.
    ///
    /// Does not draw. Call after a successful `render`; failures propagate without
    /// forgetting display history. A partially written newline is not retry-safe.
    pub fn commit_frame(&mut self) -> std::io::Result<()> {
        if !self.inline_mode || self.append_newline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "frame commits require inline mode without appended newlines",
            ));
        }
        let uncertain = self.output_uncertain;
        #[cfg(feature = "raster")]
        let uncertain = uncertain || self.raster.needs_protocol_recovery();
        if uncertain {
            return Err(std::io::Error::other("cannot commit an uncertain frame"));
        }
        // The cursor is on the last content row, not the last padding row.
        // Real LF (rather than CNL) scrolls correctly at the viewport bottom.
        self.output_uncertain = true;
        for _ in 0..=self.inline_bottom_padding() {
            crossterm::queue!(self.out, Print("\r\n"))?;
        }
        self.out.flush()?;
        let extent = self
            .previous_inline_height
            .max(1)
            .saturating_add(self.inline_bottom_padding());
        self.pos.x = 0;
        self.pos.y = self.pos.y.saturating_add(extent);
        if let Some(height) = self.inline_viewport_height {
            self.pos.y = self.pos.y.min(height.saturating_sub(1));
        }
        self.previous_inline_height = 0;
        self.buffer.reset_diff();
        #[cfg(feature = "raster")]
        {
            self.inline_raster_padding = 0;
            self.inline_raster_checkpoint = None;
            self.raster.forget_region();
        }
        self.output_uncertain = false;
        Ok(())
    }

    /// Erases the addressable inline region, including native raster guard rows.
    ///
    /// Call after updating the physical viewport height. Leaves the cursor at
    /// the first owned row. This does not restore terminal modes. After failed
    /// output, only resets protocol/style state: an unknown cursor must never
    /// be used to erase the caller's history. Repeated successful calls are safe.
    pub fn clear_inline(&mut self) -> std::io::Result<()> {
        if !self.inline_mode || self.append_newline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "inline cleanup requires inline mode without appended newlines",
            ));
        }
        let uncertain = self.output_uncertain;
        self.output_uncertain = true;
        #[cfg(feature = "raster")]
        self.raster.cleanup_kitty(&mut self.out)?;
        if uncertain {
            self.out.write_all(b"\x18\x1b\\")?;
            crossterm::queue!(self.out, EndSynchronizedUpdate, ResetColor)?;
        } else {
            let rows = self
                .previous_inline_height
                .saturating_add(self.inline_bottom_padding())
                .min(self.inline_height_limit());
            crossterm::queue!(self.out, ResetColor)?;
            if rows > 0 {
                #[cfg(feature = "raster")]
                if self.inline_raster_padding > 0 {
                    crossterm::queue!(self.out, MoveToNextLine(self.inline_raster_padding))?;
                }
                crossterm::queue!(self.out, MoveToColumn(0))?;
                for row in 0..rows {
                    crossterm::queue!(self.out, Clear(ClearType::CurrentLine))?;
                    if row + 1 < rows {
                        crossterm::queue!(self.out, MoveToPreviousLine(1))?;
                    }
                }
            }
        }
        self.out.flush()?;
        self.previous_inline_height = 0;
        self.buffer.reset_diff();
        #[cfg(feature = "raster")]
        {
            self.inline_raster_padding = 0;
            self.inline_raster_checkpoint = None;
            self.raster.forget_region();
        }
        self.output_uncertain = false;
        Ok(())
    }

    pub(crate) fn force_inline_viewport_follow(&mut self) -> std::io::Result<()> {
        if !self.inline_mode || self.used_height == 0 {
            return Ok(());
        }

        crossterm::queue!(self.out, Print("\r\n"), MoveToPreviousLine(1))?;
        self.out.flush()
    }

    // Ownership was resolved during drawing/blitting, so these cells cannot
    // overlap any native tile. This is not a fixed text-before-images z-order.
    #[cfg(feature = "raster")]
    fn render_raster_characters(
        &mut self,
        plan: &super::raster::RasterPlan,
    ) -> std::io::Result<()> {
        let width = self.buffer.size().width;
        let mut style = TerminalStyleState::default();
        let mut cursor: Option<(u16, u16)> = None;
        let mut paint = |x: u16, y: u16, cell: &crate::buffer::Cell| -> std::io::Result<()> {
            if !plan.paints_text_at(&self.buffer, (x, y).into())
                || cell.content.is_empty()
                || cell.content.width() == 0
            {
                return Ok(());
            }
            if cursor != Some((x, y)) {
                crossterm::queue!(self.out, MoveTo(self.pos.x + x, self.pos.y + y))?;
            }
            style.queue(&cell.content, &mut self.out)?;
            cursor = if cell.content.width() == 1 && x.saturating_add(1) < width {
                Some((x + 1, y))
            } else {
                None
            };
            Ok(())
        };
        if let Some(diff) = self.buffer.native_diff(plan.damage_pixels) {
            for (x, y, cell) in diff {
                paint(x, y, cell)?;
            }
        } else {
            for (x, y, cell) in self.buffer.all_cells() {
                paint(x, y, cell)?;
            }
        }
        Ok(())
    }

    /// Updates capabilities or metrics when using the legacy Sixel output configuration.
    /// Raster frames with missing capabilities or invalid metrics fail without
    /// replacing the last successful frame. Removing raster content clears its
    /// old graphics on the next successful frame.
    #[cfg(feature = "raster")]
    pub fn set_raster_output(&mut self, config: super::raster_output::RasterOutput) {
        self.raster.set_output(config);
    }

    /// Release this writer's active Kitty resources. Committed inline images stay in history.
    /// Managed event loops do this automatically. A later raster frame reuploads
    /// the visible resources. Call on the same writer after a known terminal cache
    /// invalidation. A failed cleanup can be retried.
    #[cfg(feature = "raster")]
    pub fn release_raster_resources(&mut self) -> std::io::Result<()> {
        self.raster.cleanup_kitty(&mut self.out)
    }

    #[cfg(feature = "raster")]
    pub(super) fn negotiate_raster(&mut self) -> std::io::Result<()> {
        self.raster.negotiate(self.inline_mode, self.append_newline)
    }

    /// Returns Sixel work counters and bounded cache occupancy.
    #[cfg(feature = "raster")]
    pub fn raster_stats(&self) -> super::raster_output::RasterStats {
        self.raster.stats()
    }

    fn inline_height_limit(&self) -> u16 {
        self.inline_viewport_height.unwrap_or(u16::MAX)
    }

    pub(crate) fn inline_bottom_padding(&self) -> u16 {
        #[cfg(feature = "raster")]
        {
            self.inline_raster_padding
        }
        #[cfg(not(feature = "raster"))]
        {
            0
        }
    }

    /// Updates the physical viewport height for inline positioning.
    ///
    /// Managed event loops call this on startup and terminal resize. Standalone
    /// inline hosts should do the same before rendering: buffer size alone does
    /// not describe which old rows remain addressable after a terminal shrink.
    /// Zero is treated as one row. This does not resize the drawing buffer.
    pub fn set_inline_viewport_height(&mut self, height: u16) {
        if !self.inline_mode {
            return;
        }
        let height = height.max(1);
        if self.inline_viewport_height != Some(height) {
            #[cfg(feature = "raster")]
            if self.inline_viewport_height.is_some_and(|old| height < old) {
                // The terminal can clip the rows below the content cursor while
                // leaving that cursor unchanged. Re-reserve padding with LF;
                // CNL would clamp at the new bottom and give us a false anchor.
                self.inline_raster_padding = 0;
            }
            self.inline_viewport_height = Some(height);
            self.used_height = self.used_height.min(self.inline_height_limit());
            self.previous_inline_height = self.previous_inline_height.min(height);
            #[cfg(feature = "raster")]
            {
                self.inline_raster_padding = self
                    .inline_raster_padding
                    .min(height - self.previous_inline_height);
                self.inline_raster_checkpoint =
                    self.inline_raster_checkpoint.map(|h| h.min(height));
            }
            self.buffer.reset_diff();
        }
    }

    #[cfg(feature = "raster")]
    pub(crate) fn set_alternate_screen(&mut self, enabled: bool) {
        self.raster.alternate_screen = enabled;
    }

    fn render_fullscreen(&mut self, text_only: bool) -> std::io::Result<()> {
        let buffer_size = self.buffer.size();
        // Fullscreen mode: use absolute positioning with differential rendering
        #[cfg(feature = "raster")]
        let diff = if text_only {
            self.buffer.text_diff()
        } else {
            self.buffer.diff()
        };
        #[cfg(not(feature = "raster"))]
        let diff = {
            let _ = text_only;
            self.buffer.diff()
        };
        if let Some(diff_iter) = diff {
            // We have previous frame, do differential rendering
            debug!(
                target: "render::diff",
                "using differential rendering (fullscreen)"
            );
            let mut style = TerminalStyleState::default();
            let mut cursor: Option<(u16, u16)> = None;
            for (x, y, cell) in diff_iter {
                if y >= buffer_size.height {
                    break;
                }
                if cell.content.is_empty() || cell.content.width() == 0 {
                    continue;
                }
                if cursor != Some((x, y)) {
                    crossterm::queue!(self.out, MoveTo(self.pos.x + x, self.pos.y + y))?;
                }
                style.queue(&cell.content, &mut self.out)?;
                cursor = if cell.content.width() == 1 && x.saturating_add(1) < buffer_size.width {
                    Some((x + 1, y))
                } else {
                    None
                };
            }
        } else {
            // First render or no previous buffer, do full render
            debug!(
                target: "render::diff",
                "using full rendering (fullscreen)"
            );
            // Optimize by rendering line by line instead of cell by cell
            let mut style = TerminalStyleState::default();
            let mut current_line = 0u16;
            let mut need_move = true;

            for (_x, y, cell) in self.buffer.all_cells() {
                if y >= buffer_size.height {
                    break;
                }

                // Move to the start of a new line when y changes
                if y != current_line {
                    current_line = y;
                    need_move = true;
                }

                // Only move cursor when starting a new line
                if need_move {
                    crossterm::queue!(self.out, MoveTo(self.pos.x, self.pos.y + y))?;
                    need_move = false;
                }

                style.queue(&cell.content, &mut self.out)?;
            }
        }
        Ok(())
    }

    #[cfg(feature = "raster")]
    fn render_inline_raster(&mut self, plan: &super::raster::RasterPlan) -> std::io::Result<()> {
        // Reserve new rows before painting any pixels. LF may scroll existing
        // output; the saved anchor must describe the viewport AFTER that scroll.
        let displayed_height = self.previous_inline_height;
        let previous_extent = displayed_height
            .max(1)
            .saturating_add(self.inline_bottom_padding());
        let current_extent = self.used_height.max(1).saturating_add(plan.inline_padding);
        let extent = previous_extent.max(current_extent);
        crossterm::queue!(self.out, Print("\r"))?;
        if self.inline_raster_padding > 0 {
            // Successful frames leave the cursor on the last content row. The
            // already-reserved padding below it must not generate another LF.
            crossterm::queue!(self.out, MoveToNextLine(self.inline_raster_padding))?;
        }
        self.previous_inline_height = previous_extent;
        self.inline_raster_padding = 0;
        for height in previous_extent..extent {
            crossterm::queue!(self.out, Print("\r\n"))?;
            self.previous_inline_height = height + 1;
            if let Some(viewport_height) = self.inline_viewport_height {
                // Reservation can scroll before the frame flush succeeds. Keep
                // mouse/input coordinates aligned even if a smaller frame is
                // retried after a write failure.
                self.pos.y = self.pos.y.min(viewport_height.saturating_sub(height + 1));
            }
        }
        crossterm::queue!(self.out, SavePosition)?;
        self.inline_raster_checkpoint = Some(extent);
        self.previous_inline_height = extent;

        // EL 2 graphics erasure is a separate host assertion from ED 2.
        // New rows also need initialization: away from the viewport bottom,
        // LF only moves the cursor and does not erase existing contents.
        let clear_from = if plan.clear {
            0
        } else if extent > previous_extent || self.used_height > displayed_height {
            displayed_height
        } else if plan.uses_kitty() {
            self.used_height
        } else {
            extent
        };
        for y in clear_from..extent {
            Self::position_inline(&mut self.out, extent, 0, y)?;
            crossterm::queue!(self.out, Clear(ClearType::CurrentLine))?;
        }

        let width = self.buffer.size().width;
        let mut style = TerminalStyleState::default();
        let mut cursor: Option<(u16, u16)> = None;
        let mut paint = |x: u16, y: u16, cell: &crate::buffer::Cell| -> std::io::Result<()> {
            if y >= self.used_height
                || !plan.paints_text_at(&self.buffer, (x, y).into())
                || cell.content.is_empty()
                || cell.content.width() == 0
            {
                return Ok(());
            }
            if cursor != Some((x, y)) {
                Self::position_inline(&mut self.out, extent, x, y)?;
                // DECRC may restore SGR as well as the cursor, so each restore
                // invalidates the style cache. Do not leak a previous cell's style.
                style.reset(&mut self.out)?;
            }
            style.queue(&cell.content, &mut self.out)?;
            cursor = if cell.content.width() == 1 && x.saturating_add(1) < width {
                Some((x + 1, y))
            } else {
                None
            };
            Ok(())
        };
        let diff = if plan.uses_kitty() {
            self.buffer.text_diff()
        } else {
            self.buffer.native_diff(plan.damage_pixels)
        };
        if let Some(diff) = diff {
            for (x, y, cell) in diff {
                if y < displayed_height {
                    paint(x, y, cell)?;
                }
            }
            // Capacity rows can compare equal even though they were never
            // displayed. Paint their spaces too, rather than trusting the diff.
            for (x, y, cell) in self.buffer.all_cells() {
                if y >= displayed_height {
                    paint(x, y, cell)?;
                }
            }
        } else {
            for (x, y, cell) in self.buffer.all_cells() {
                paint(x, y, cell)?;
            }
        }
        for (x, y, bytes) in plan.sixel_tiles() {
            Self::position_inline(&mut self.out, extent, *x, *y)?;
            self.out.write_all(bytes)?;
        }
        self.out.write_all(plan.kitty_commands())?;
        crossterm::queue!(self.out, RestorePosition, ResetColor)?;
        let current_extent = self.used_height.max(1);
        if extent > current_extent {
            crossterm::queue!(self.out, MoveToPreviousLine(extent - current_extent))?;
        }
        Ok(())
    }

    #[cfg(feature = "raster")]
    fn position_inline(out: &mut W, height: u16, x: u16, y: u16) -> std::io::Result<()> {
        crossterm::queue!(out, RestorePosition)?;
        if y < height - 1 {
            crossterm::queue!(out, MoveToPreviousLine(height - 1 - y))?;
        }
        crossterm::queue!(out, MoveToColumn(x))
    }

    fn render_inline(&mut self) -> std::io::Result<()> {
        let current_height = self.used_height;

        debug!(
            target: "render::inline",
            "inline render: lines={}, prev_lines={}",
            current_height,
            self.previous_inline_height
        );

        // Move cursor back to the start position first
        // NOTE: After rendering, cursor is at the end of the last line (not next line's start)
        // because we skip MoveToNextLine for the last line to prevent scrolling.
        // Buffer history can be invalidated by a resize while the cursor still
        // sits at the previous inline bottom.
        if self.previous_inline_height > 0 {
            // Move to line start first
            crossterm::queue!(self.out, Print("\r"))?;
            // Then move up to first line (if not already there)
            if self.previous_inline_height > 1 {
                crossterm::queue!(
                    self.out,
                    MoveToPreviousLine(self.previous_inline_height - 1)
                )?;
            }
        }

        // If height decreased, clear the extra lines from previous frame
        // Cursor is now at the start of line 0, so we need to:
        // 1. Move down to where the extra lines start (line current_height)
        // 2. Clear those lines
        if self.previous_inline_height > current_height {
            let extra_lines = self.previous_inline_height - current_height;
            // Move down to line current_height
            if current_height > 0 {
                crossterm::queue!(self.out, MoveToNextLine(current_height))?;
            }
            // Clear extra lines (be careful not to move past the last line)
            for i in 0..extra_lines {
                crossterm::queue!(self.out, Clear(ClearType::CurrentLine))?;
                // Don't move to next line after clearing the last extra line
                if i < extra_lines - 1 {
                    crossterm::queue!(self.out, MoveToNextLine(1))?;
                }
            }
            // Move back to line 0
            let lines_to_move_back = current_height + extra_lines - 1;
            if lines_to_move_back > 0 {
                crossterm::queue!(self.out, Print("\r"))?;
                crossterm::queue!(self.out, MoveToPreviousLine(lines_to_move_back))?;
            }
        }

        // Render with line-level diffing
        let mut style = TerminalStyleState::default();
        for line_diff in self.buffer.diff_lines() {
            if line_diff.line_num >= current_height {
                break;
            }

            let is_last_line = line_diff.line_num == current_height - 1;

            match line_diff.state {
                crate::buffer::LineState::Unchanged => {
                    // Line hasn't changed, just move to next line without re-rendering
                    // Skip MoveToNextLine for the last line to prevent terminal scrolling
                    if !is_last_line {
                        crossterm::queue!(self.out, MoveToNextLine(1))?;
                    }
                }
                crate::buffer::LineState::Changed {
                    cells,
                    current_len,
                    previous_len,
                } => {
                    // Line has changed, render it with smart overwrite
                    for cell in cells {
                        style.queue(&cell.content, &mut self.out)?;
                    }

                    // If current line is shorter than previous, clear trailing spaces
                    if current_len < previous_len {
                        style.reset(&mut self.out)?;
                        let trailing_spaces = previous_len - current_len;
                        for _ in 0..trailing_spaces {
                            crossterm::queue!(self.out, Print(' '))?;
                        }
                    }

                    // Move to next line, but skip for the last line to prevent terminal scrolling
                    // CRITICAL: When rendering at the bottom of the terminal, MoveToNextLine
                    // would cause the terminal to scroll up, breaking cursor position tracking
                    if !is_last_line {
                        // in inline mode, "\n" could make the terminal scroll up
                        // i know this is wired, but the "\n" doesn't move cursor
                        // println!("position: {:?}", cursor::position().unwrap()); // --> position: (0, x)
                        // crossterm::queue!(stdout(), Print("\r\n")).unwrap();                // --> empty line
                        // println!("position: {:?}", cursor::position().unwrap()); // --> position: (0, x) <- this is not x+1!
                        crossterm::queue!(self.out, Print("\r\n"))?;
                        crossterm::queue!(self.out, MoveToPreviousLine(1))?;
                        crossterm::queue!(self.out, MoveToNextLine(1))?;
                    }
                }
            }
        }

        // Update previous height for next frame
        self.previous_inline_height = current_height;
        Ok(())
    }

    pub(crate) fn from_builder(builder: &Builder, thing: T, writer: W) -> Self
    where
        T: Draw,
        W: std::io::Write,
    {
        Self {
            pos: builder.pos,
            buffer: Buffer::new(builder.size),
            thing,
            out: writer,
            clear: builder.clear,
            append_newline: builder.append_newline,
            inline_mode: builder.inline_mode,
            previous_inline_height: 0,
            inline_viewport_height: None,
            #[cfg(feature = "raster")]
            inline_raster_padding: 0,
            #[cfg(feature = "raster")]
            inline_raster_checkpoint: None,
            output_uncertain: false,
            used_height: builder.size.height, // Initialize to buffer capacity
            #[cfg(feature = "raster")]
            inline_clipped_height: 0,
            #[cfg(feature = "raster")]
            raster: super::raster::RasterPresenter::new(
                builder.raster_config,
                builder.enable_alt_screen,
            ),
        }
    }
}

// do not impl DrawUpdate for Render, it's not a drawable thing
impl<W, T> Render<W, T>
where
    W: std::io::Write,
    T: DrawUpdate,
{
    /// Advances the application, returning whether it requests a redraw.
    ///
    /// Forwards errors from [`crate::Update::update`].
    pub fn update(&mut self) -> Result<bool, DrawErr> {
        self.thing.update()
    }

    /// Forwards events unchanged to the application and propagates its errors.
    ///
    /// This method does not translate inline mouse coordinates.
    pub fn on_events(&mut self, events: &[crossterm::event::Event]) -> Result<(), DrawErr> {
        self.thing.on_events(events)
    }
}

impl<W: std::io::Write, T: Draw> Render<W, T> {
    /// Resizes the buffer and resets the used height to the new height.
    ///
    /// If dimensions change, current and previous frame contents are discarded.
    pub fn resize(&mut self, new_size: Size) {
        self.buffer.resize(new_size);
        self.set_used_height(new_size.height);
    }

    /// Set the used height for rendering (inline mode optimization)
    ///
    /// This changes the actual height rendered without reallocating the buffer.
    /// Used in inline mode to avoid frequent buffer reallocations.
    /// Heights are clamped to the buffer capacity and, when supplied, the
    /// physical inline viewport height. After drawing, native raster frames
    /// are clipped further if Sixel band-padding rows need space.
    pub fn set_used_height(&mut self, height: u16) {
        let max_height = self.buffer.size().height.min(self.inline_height_limit());
        #[cfg(feature = "raster")]
        {
            self.inline_clipped_height = 0;
        }
        self.used_height = height.min(max_height);
    }

    /// Get current render size
    pub fn size(&self) -> Size {
        self.buffer.size()
    }

    pub(crate) fn inline_origin(&self) -> Position {
        self.pos
    }

    pub(crate) fn inline_width(&self) -> u16 {
        self.buffer.size().width
    }

    pub(crate) fn inline_used_height(&self) -> u16 {
        self.used_height
    }

    pub(crate) fn set_inline_origin_y(&mut self, y: u16) {
        self.pos.y = y;
    }

    /// Get reference to the drawable thing
    pub fn thing(&self) -> &T {
        &self.thing
    }

    /// Get mutable reference to the drawable thing
    pub fn thing_mut(&mut self) -> &mut T {
        &mut self.thing
    }

    /// Check if the render buffer has pending changes that need to be rendered
    pub fn has_pending_changes(&self) -> bool {
        self.buffer.has_pending_changes()
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod style_tests;

#[cfg(all(test, feature = "raster"))]
#[path = "raster/render_tests.rs"]
mod raster_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{area::Size, style::Stylized, Draw, DrawErr};

    struct Text {
        lines: Vec<String>,
    }

    impl Text {
        fn new(text: &str) -> Self {
            Self {
                lines: text.split("\n").map(|x| x.to_string()).collect(),
            }
        }
    }

    impl Draw for Text {
        fn draw(&mut self, mut chunk: Chunk) -> Result<Size, DrawErr> {
            let mut width = 0;
            let mut height = 0;
            for (y, line) in self.lines.iter().enumerate() {
                let mut x = 0;
                for c in line.chars() {
                    if let Ok(w) = chunk.set(x as u16, y as u16, Stylized::plain(c)) {
                        x += w;
                    } else {
                        break;
                    }
                }
                if x > width {
                    width = x;
                }
                height = y + 1;
            }
            Ok((width as u16, height as u16).into())
        }
    }

    #[test]
    fn commit_frame_advances_without_erasing_and_starts_fresh_diff() {
        let mut render = Builder::new()
            .inline_mode(true)
            .size((8, 2))
            .build_render(Text::new("result\nvalue"), Vec::new());
        render.set_inline_viewport_height(4);
        render.pos.y = 2;
        render.render().unwrap();
        render.out.clear();
        render.commit_frame().unwrap();
        assert_eq!(render.out, b"\r\n");
        assert_eq!(render.pos, (0, 3).into());
        assert!(render.buffer.previous().is_none());
        assert_eq!(render.previous_inline_height, 0);
        render.out.clear();
        render.thing = Text::new("next");
        render.used_height = 1;
        render.render().unwrap();
        let bytes = String::from_utf8(render.out).unwrap();
        assert!(bytes.contains("next"));
        assert!(!bytes.contains("\x1b[1F"));
        assert!(!bytes.contains("\x1b[2K"));
        assert!(!bytes.contains("\x1b[2J"));
    }

    #[test]
    fn commit_frame_rejects_fullscreen_without_writing() {
        let mut render = Builder::new()
            .size((8, 1))
            .build_render(Text::new("result"), Vec::new());
        assert_eq!(
            render.commit_frame().unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        assert!(render.out.is_empty());
    }

    #[test]
    fn test_render_simple() {
        let thing = Text::new("Hello, world!\nHello, world!");
        let mut buffer = Vec::new();
        let mut render = Builder::new()
            .size((10, 2))
            .clear(false)
            .build_render(thing, &mut buffer);
        render.render().unwrap();

        let result = String::from_utf8(buffer).unwrap();

        assert_eq!(
            result,
            "\u{1b}[0m\u{1b}[1;1HHello, wor\u{1b}[2;1HHello, wor"
        );
    }

    #[test]
    fn test_render_clear() {
        let thing = Text::new("Hello, world!");
        let mut buffer = Vec::new();
        let mut render = Builder::new()
            .size((20, 1))
            .clear(true)
            .build_render(thing, &mut buffer);
        render.render().unwrap();

        let result = String::from_utf8(buffer).unwrap();
        assert_eq!(result, "\u{1b}[0m\u{1b}[2J\u{1b}[1;1HHello, world!       ");
    }

    #[test]
    fn test_render_cut_off() {
        let thing = Text::new("你好啊啊啊");
        let mut buffer = Vec::new();
        let mut render = Builder::new()
            .size((5, 1))
            .clear(false)
            .build_render(thing, &mut buffer);
        render.render().unwrap();

        let result = String::from_utf8(buffer).unwrap();
        assert_eq!(result, "\u{1b}[0m\u{1b}[1;1H你好 ");
    }

    #[test]
    fn test_render_position() {
        let thing = Text::new("test line 1\ntest line 2");
        let mut buffer = Vec::new();
        let mut render = Builder::new()
            .size((10, 2))
            .clear(false)
            .pos((10, 10))
            .build_render(thing, &mut buffer);
        render.render().unwrap();

        let result = String::from_utf8(buffer).unwrap();
        assert_eq!(
            result,
            "\u{1b}[0m\u{1b}[11;11Htest line \u{1b}[12;11Htest line "
        );
    }
}
