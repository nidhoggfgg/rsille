//! Local interactive PTY session for an ANSI-compatible terminal.
mod history;
use crate::{
    boundary::Boundary,
    mouse::{Buttons, Mouse},
    sys::{self, Pty, TerminalMode},
    Attach, CellPixels, Context, Graphics, InlineRasterSession, Overlay, Pointer, Screen, Session,
};
use history::History;
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const CLEAR_VIEWPORT: &[u8] = b"\x1b[2J\x1b[H";
/// Overlays redraw at least this often while visible. Resizes are noticed per tick.
const TICK: Duration = Duration::from_millis(100);

struct Terminal {
    cleanup: Vec<u8>,
    _mode: TerminalMode,
    alt_screen: bool,
    child_alternate: bool,
    viewing_history: bool,
}
impl Drop for Terminal {
    fn drop(&mut self) {
        // The detach key can also interrupt a child application that enabled
        // mouse tracking or synchronized updates.
        let mut out = io::stdout().lock();
        let _ = out
            .write_all(b"\x18\x1b[?2026l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1016l");
        #[cfg(windows)]
        let _ = out.write_all(b"\x1b[?9001l\x1b[?1004l");
        let _ = out.write_all(&self.cleanup);
        let _ = out.write_all(b"\x1b[0m");
        if self.viewing_history {
            let _ = out.write_all(b"\x1b[?25h");
        }
        if self.alt_screen || self.child_alternate || self.viewing_history {
            let _ = out.write_all(b"\x1b[?1049l");
        }
        let _ = out.flush();
    }
}

fn measured_pixels() -> Option<CellPixels> {
    CellPixels::from_terminal().and_then(|p| CellPixels::resolve(Some(p)).ok())
}

/// Requires exclusive use of stdin, stdout and the spawned child's wait status.
pub fn run<O: Overlay + ?Sized>(
    options: Session,
    overlay: &mut O,
    widget_input: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
) -> io::Result<i32> {
    let direct = !options.command.is_empty();
    let program = options
        .command
        .first()
        .cloned()
        .unwrap_or_else(sys::default_shell);
    if program.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty program path",
        ));
    }
    #[cfg(unix)]
    let mut hooks = if !direct && options.shell_events {
        sys::Hooks::prepare(
            program.as_ref(),
            options.mark_output,
            options.prompt_bottom_margin > 0,
        )?
    } else {
        None
    };
    let raster = match (options.raster, options.backend) {
        (Some(session), _) => Some(session),
        (None, Some(backend)) => Some(
            backend
                .negotiate_inline(None, Duration::from_millis(500))
                .map_err(|e| {
                    io::Error::new(e.kind(), format!("cannot start terminal graphics: {e}"))
                })?,
        ),
        (None, None) => None,
    };
    let (graphics, mut pixels) = match raster {
        None => (
            Graphics::Text,
            measured_pixels().unwrap_or(CellPixels {
                width: 0,
                height: 0,
            }),
        ),
        Some(InlineRasterSession::Kitty(p)) => (Graphics::Kitty, p),
        Some(InlineRasterSession::Sixel(p)) => (Graphics::Sixel, p),
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported inline graphics session",
            ))
        }
    };
    // Kitty placements float above the text, so the pointer can be shared and
    // the overlay can stay on the child's alternate screen.
    let shared = graphics == Graphics::Kitty;
    let prioritize_child = shared && options.prioritize_child_io;
    let batch_delay = if prioritize_child {
        Duration::ZERO
    } else {
        Duration::from_millis(20)
    };
    let mut s = sys::size()?;
    let epoch = Instant::now();
    overlay.attach(&Attach {
        epoch,
        graphics,
        cell: pixels,
        cols: s.cols,
        rows: s.rows,
        #[cfg(unix)]
        shell: hooks.as_ref().map(sys::Hooks::shell),
        #[cfg(windows)]
        shell: None,
    })?;
    let mut cleanup = Vec::new();
    overlay.cleanup(&mut cleanup);

    let mode = TerminalMode::save()?;
    let spawn = sys::Spawn {
        program: &program,
        args: options.command.get(1..).unwrap_or_default(),
        size: s,
        #[cfg(unix)]
        direct,
        #[cfg(unix)]
        name: &options.name,
    };
    #[cfg(unix)]
    let mut pty = Pty::spawn(&spawn, hooks.as_mut(), &mode)?;
    #[cfg(windows)]
    let mut pty = Pty::spawn(&spawn)?;
    mode.enter_raw()?;
    let mut terminal = Terminal {
        cleanup,
        _mode: mode,
        alt_screen: options.alt_screen,
        child_alternate: false,
        viewing_history: false,
    };
    let capture_mouse = options.mouse;
    let new_history = |size: sys::Size| {
        if capture_mouse {
            History::new(size.rows, size.cols, options.alt_screen)
        } else {
            None
        }
    };
    let mut history = new_history(s);
    let mut decoder = Mouse::default();
    let mut buttons = Buttons::default();
    let mut input_deadline = None;
    let mut screen = if options.restore_text {
        Screen::new(s.rows, s.cols, (1, 1))
    } else {
        None
    };
    macro_rules! cx {
        ($now:expr, $alternate:expr) => {
            Context {
                now: $now,
                epoch,
                cols: s.cols,
                rows: s.rows,
                cell: pixels,
                graphics,
                alternate: $alternate,
                screen: &mut screen,
            }
        };
    }
    let mut out = io::BufWriter::with_capacity(64 * 1024, io::stdout().lock());
    if options.alt_screen {
        out.write_all(b"\x1b[?1049h")?;
    }
    out.write_all(CLEAR_VIEWPORT)?;
    if capture_mouse {
        out.write_all(b"\x1b[?1006h\x1b[?1003h")?;
    }
    let mut pending = std::collections::VecDeque::<u8>::new();
    let mut delivered = Vec::new();
    let mut input = [0u8; 4096];
    let mut output = [0u8; 8192];
    #[cfg(unix)]
    let mut event = vec![0u8; crate::shell::MAX_EVENT];
    let mut forwarded = Vec::new();
    let mut sync_resets = Vec::new();
    let mut update = Vec::new();
    let mut sprite = Vec::new();
    let mut last_tick = None;
    const CAP: usize = 64 * 1024;
    let mut batch = Vec::with_capacity(CAP);
    let mut due = None;
    let mut boundary = Boundary::default();
    let mut alt_repaint_pending = false;
    let mut child_eof = false;
    loop {
        let now = Instant::now();
        if input_deadline.is_some_and(|d| now >= d) {
            decoder.flush(&mut pending);
            input_deadline = None;
        }
        #[cfg(unix)]
        if let Some(hooks) = &hooks {
            for _ in 0..64 {
                match hooks.recv(&mut event) {
                    Ok(n) => {
                        if let Some(event) = crate::shell::parse(&event[..n]) {
                            overlay.shell(event);
                        }
                    }
                    Err(e) if retry(&e) => break,
                    // Darwin reports a reset when the shell closes its event socket.
                    // The PTY can still have output to drain.
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => break,
                    Err(e) => return Err(e),
                }
            }
        }
        let tick_index = now.duration_since(epoch).as_nanos() / TICK.as_nanos();
        let tick = last_tick != Some(tick_index);
        if tick {
            let new = sys::size()?;
            if s != new {
                if let Some(history) = &mut history {
                    history.uncover(&mut out, screen.as_ref())?;
                }
                terminal.viewing_history = false;
                if !history
                    .as_mut()
                    .is_some_and(|h| h.resize(new.rows, new.cols))
                {
                    history = new_history(new);
                    if boundary.alternate {
                        if let Some(history) = &mut history {
                            history.feed(b"\x1b[?1049h");
                        }
                    }
                }
                pty.resize(new)?;
                s = new;
                if let Some(measured) = measured_pixels() {
                    pixels = measured;
                }
                boundary.resized();
                if screen
                    .as_mut()
                    .is_some_and(|screen| !screen.resize(s.rows, s.cols))
                {
                    screen = None;
                }
                overlay.resized(s.cols, s.rows);
                overlay.invalidate();
            }
            last_tick = Some(tick_index);
        }
        if !pending.is_empty() {
            if let Some(history) = &mut history {
                history.bottom();
            }
        }
        let browsing = history.as_ref().is_some_and(History::browsing);
        if let Some(history) = history
            .as_mut()
            .filter(|h| boundary.can_draw() && h.changed())
        {
            out.write_all(b"\x1b[?2026h")?;
            if browsing && !history.painted() {
                update.clear();
                overlay.interrupt_upload(&mut update);
                overlay.hide(&mut cx!(now, boundary.alternate), &mut update);
                cursor_update(&mut out, &update)?;
                overlay.pointer_reset();
                buttons = Buttons::default();
                overlay.invalidate();
            }
            terminal.viewing_history = browsing;
            history.present(&mut out, screen.as_ref())?;
            out.write_all(b"\x1b[?2026l")?;
        }
        let mut wake = None;
        if !browsing
            && batch.is_empty()
            && (!prioritize_child || pending.is_empty())
            && boundary.can_draw()
            && (!boundary.alternate || shared)
        {
            wake = overlay.wake_at(now);
        }
        let woken = wake.is_some_and(|w| now >= w);
        if tick || woken || due.is_some_and(|d| now >= d) || batch.len() == CAP {
            let start = boundary.can_draw();
            let was_sync = boundary.synchronized();
            let was_alternate = boundary.alternate;
            let was_child_mouse = boundary.child_mouse();
            forwarded.clear();
            let relay = relay_modes(
                &mut boundary,
                &mut batch,
                capture_mouse,
                shared,
                &mut forwarded,
                &mut sync_resets,
            );
            if relay.bell {
                overlay.bell();
            }
            if !shared
                && (boundary.screen_selected
                    || (!boundary.alternate && was_child_mouse != boundary.child_mouse()))
            {
                buttons = Default::default();
                decoder.flush(&mut pending);
                input_deadline = None;
                overlay.pointer_reset();
            }
            let end = boundary.can_draw();
            // Keep background output on the physical live screen (including its
            // native scrollback), then put the anchored history view back in
            // the same presentation so streaming output cannot flash through.
            let refresh_history = browsing
                && start
                && !batch.is_empty()
                && end
                && !boundary.screen_selected
                && !relay.split_sync_reset;
            if refresh_history {
                out.write_all(b"\x1b[?2026h")?;
            }
            if !batch.is_empty() {
                if let Some(history) = &mut history {
                    history.uncover(&mut out, screen.as_ref())?;
                    terminal.viewing_history = false;
                }
            }
            update.clear();
            if !browsing && !batch.is_empty() && start {
                if boundary.screen_selected || (!prioritize_child && !was_alternate) {
                    overlay.hide(&mut cx!(now, was_alternate), &mut update);
                } else if prioritize_child
                    && (!end
                        || boundary.graphics_command
                        || boundary.graphics_deleted
                        || boundary.placement_disturbed)
                {
                    // Ordinary text may pass between Kitty chunks. Cancel before
                    // a child graphics command or an unfinished escape sequence.
                    overlay.interrupt_upload(&mut update);
                }
            }
            if was_alternate || prioritize_child {
                // Only scrolling, clearing or graphics deletes disturb Kitty placements.
                if boundary.graphics_deleted
                    || (prioritize_child && (boundary.screen_selected || boundary.display_erased))
                {
                    overlay.invalidate();
                    alt_repaint_pending = true;
                } else if boundary.placement_disturbed
                    || (prioritize_child && !was_alternate && !batch.is_empty())
                {
                    overlay.invalidate_placements();
                    alt_repaint_pending = true;
                }
            }
            if !batch.is_empty() {
                if let Some(history) = &mut history {
                    history.feed(&batch);
                    if boundary.child_mouse() || boundary.screen_selected {
                        history.bottom();
                    }
                }
                if let Some(screen) = &mut screen {
                    screen.feed(&batch);
                }
                overlay.output(&batch, &mut cx!(now, boundary.alternate));
                if options.prompt_bottom_margin > 0 && end && !boundary.alternate {
                    if let Some(screen) = &mut screen {
                        let start = forwarded.len();
                        screen.reserve_prompt_rows(options.prompt_bottom_margin, &mut forwarded);
                        if let Some(history) = &mut history {
                            history.feed(&forwarded[start..]);
                        }
                    }
                }
            }
            if !boundary.alternate || boundary.screen_selected {
                alt_repaint_pending = false;
            }
            sprite.clear();
            terminal.child_alternate = boundary.alternate;
            // Forward the screen switch first. Resume drawing on a later batch.
            // A full batch can be followed immediately by more child output.
            // During a flood, cap repaints at the tick rate.
            let browsing = history.as_ref().is_some_and(History::browsing);
            if !browsing
                && end
                && (!prioritize_child || (batch.is_empty() && pending.is_empty()))
                && (!boundary.alternate || shared)
                && !boundary.screen_selected
                && (tick
                    || (woken && batch.is_empty())
                    || ((!boundary.alternate || alt_repaint_pending) && batch.len() < CAP))
            {
                overlay.draw(&mut cx!(now, boundary.alternate), &mut sprite)?;
                if let Some(keys) = overlay.take_edit_keys() {
                    if pending.is_empty() && !decoder.has_partial_report() {
                        pending.extend(keys);
                    }
                }
                alt_repaint_pending = false;
            }
            // Keep a scroll or synchronized editor clear and its placement repair
            // in the same presentation. A new video frame still waits for idle I/O.
            if !browsing
                && prioritize_child
                && end
                && !batch.is_empty()
                && !boundary.screen_selected
            {
                overlay.restore_placements(&mut sprite)?;
            }
            let sync_mode = if start && end && !boundary.screen_selected && !relay.split_sync_reset
            {
                SyncMode::WrapAll
            } else if was_sync
                && end
                && !boundary.screen_selected
                && !sprite.is_empty()
                && !relay.split_sync_reset
            {
                SyncMode::ContinueOpen
            } else {
                SyncMode::Separate
            };
            if refresh_history {
                write_deferring_sync_resets(&mut out, &forwarded, &sync_resets)?;
                cursor_update(&mut out, &sprite)?;
            } else {
                render_batch(
                    &mut out,
                    &update,
                    &forwarded,
                    &sprite,
                    sync_mode,
                    &sync_resets,
                )?;
            }
            if let Some(history) = history.as_mut().filter(|_| end) {
                terminal.viewing_history = browsing;
                history.present(&mut out, screen.as_ref())?;
            }
            if refresh_history {
                out.write_all(b"\x1b[?2026l")?;
            }
            batch.clear();
            due = None;
            wake = None;
            if !browsing
                && (!prioritize_child || pending.is_empty())
                && boundary.can_draw()
                && (!boundary.alternate || shared)
            {
                wake = overlay.wake_at(Instant::now());
            }
        }
        out.flush()?;
        if pending.is_empty() {
            if let Some(bytes) = widget_input.as_ref().and_then(|rx| rx.try_recv().ok()) {
                pending.extend(bytes);
                if browsing && !pending.is_empty() {
                    continue;
                }
            }
        }
        let reading = pending.is_empty();
        let next_tick = epoch + TICK * (tick_index as u32 + 1);
        let timeout = [due, wake, input_deadline]
            .into_iter()
            .flatten()
            .fold(next_tick, Instant::min)
            .saturating_duration_since(Instant::now());
        let ready = pty.poll(reading, !reading, timeout)?;
        if ready.output {
            let room = output.len().min(CAP - batch.len());
            match pty.read_output(&mut output[..room]) {
                Ok(0) => {
                    child_eof = true;
                    break;
                }
                Ok(n) => {
                    batch.extend_from_slice(&output[..n]);
                    due.get_or_insert_with(|| Instant::now() + batch_delay);
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if ready.writable {
            match pty.write_input(pending.as_slices().0) {
                Ok(n) => {
                    delivered.clear();
                    delivered.extend(pending.drain(..n));
                    if !delivered.is_empty() {
                        overlay.input(&delivered);
                    }
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if ready.input {
            #[cfg(windows)]
            let read = pty.read_input(&mut input, options.detach_key);
            #[cfg(unix)]
            let read = pty.read_input(&mut input);
            let n = match read {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if retry(&e) => continue,
                Err(e) => return Err(e),
            };
            let bytes = &input[..n];
            #[cfg(unix)]
            if options.detach_key.is_some_and(|key| bytes.contains(&key)) {
                break;
            }
            if capture_mouse && (shared || !boundary.child_mouse()) {
                let (cols, rows) = (s.cols, s.rows);
                decoder.feed(bytes, &mut pending, |report, out| {
                    let pointer = |col, row, pixel| Pointer {
                        kind: report.kind(),
                        col,
                        row,
                        pixel,
                        button: report.button,
                    };
                    // ConPTY translates SGR cell reports into the child's input mode.
                    let modes = if cfg!(windows) {
                        crate::mouse::MouseModes {
                            tracking: 1003,
                            encoding: 1006,
                        }
                    } else {
                        boundary.mouse
                    };
                    let encoding = if shared { modes.encoding } else { 1006 };
                    let (col, row) = report.cell(encoding, (pixels.width, pixels.height));
                    let pixel = (encoding == 1016).then_some((report.x, report.y));
                    let p = pointer(col, row, pixel);
                    if !boundary.child_mouse() && boundary.can_draw() {
                        if let Some(history) = &mut history {
                            if let Some(direction) = p.scroll() {
                                if !history.browsing() && overlay.hit(&p) {
                                    overlay.pointer(p);
                                } else {
                                    history.scroll(direction);
                                }
                                return;
                            }
                            if history.browsing() {
                                return;
                            }
                        }
                    }
                    if shared || cfg!(windows) {
                        let hit = overlay.hit(&p);
                        // Text widgets scroll in cells on both PTY backends.
                        // Shared Kitty images leave the wheel with the child.
                        let widget_scroll = cfg!(windows) && !shared && hit && p.scroll().is_some();
                        if widget_scroll || buttons.overlay_owns(report, hit) {
                            overlay.pointer(p);
                        } else {
                            if report.is_hover() {
                                overlay.pointer(p);
                            } else {
                                overlay.pointer_passed(p);
                            }
                            report.forward(modes, out);
                        }
                    } else if report.is_hover() && (report.x > cols || report.y > rows) {
                        overlay.pointer(pointer(report.x, report.y, None));
                    } else if cols > 1 && rows > 0 {
                        overlay.pointer(pointer(report.x.min(cols - 1), report.y.min(rows), None));
                    }
                });
                input_deadline = decoder
                    .has_partial_report()
                    .then(|| Instant::now() + Duration::from_millis(100));
            } else {
                pending.extend(bytes);
            }
        }
    }
    if let Some(history) = &mut history {
        history.uncover(&mut out, screen.as_ref())?;
        terminal.viewing_history = false;
    }
    update.clear();
    let start = boundary.can_draw();
    if start {
        overlay.hide(&mut cx!(Instant::now(), boundary.alternate), &mut update);
    }
    forwarded.clear();
    let relay = relay_modes(
        &mut boundary,
        &mut batch,
        false,
        shared,
        &mut forwarded,
        &mut sync_resets,
    );
    terminal.child_alternate = boundary.alternate;
    let sync_mode =
        if start && boundary.can_draw() && !boundary.screen_selected && !relay.split_sync_reset {
            SyncMode::WrapAll
        } else {
            SyncMode::Separate
        };
    render_batch(&mut out, &update, &forwarded, &[], sync_mode, &sync_resets)?;
    if !boundary.ready() {
        out.write_all(b"\x18")?; // Cancel unfinished child output before terminal teardown.
    }
    out.flush()?;
    drop(out);
    drop(terminal);
    if direct && child_eof {
        pty.wait()
    } else {
        Ok(0)
    }
}

struct SyncReset {
    start: usize,
    end: usize,
    replacement: Option<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    Separate,
    WrapAll,
    ContinueOpen,
}

struct Relay {
    bell: bool,
    split_sync_reset: bool,
}

// Relay the child output, inserting mouse handoffs and resize clears at their
// exact terminal sequence boundaries, even when a sequence spans two reads.
fn relay_modes(
    boundary: &mut crate::boundary::Boundary,
    bytes: &mut Vec<u8>,
    capture: bool,
    kitty: bool,
    out: &mut Vec<u8>,
    sync_resets: &mut Vec<SyncReset>,
) -> Relay {
    let mut start = 0;
    let mut was_child = boundary.child_mouse();
    let mut clears = Vec::new();
    let mut split_sync_reset = false;
    sync_resets.clear();
    let bell = boundary.feed_with(bytes, |end, state, event| match event {
        crate::boundary::Event::Clear => {
            out.extend_from_slice(&bytes[start..end]);
            out.extend_from_slice(CLEAR_VIEWPORT);
            start = end;
            clears.push(end);
        }
        crate::boundary::Event::SyncReset {
            csi_start,
            replacement,
        } => {
            if let Some(csi_start) = csi_start {
                out.extend_from_slice(&bytes[start..csi_start]);
                let fwd_start = out.len();
                out.extend_from_slice(&bytes[csi_start..end]);
                let fwd_end = out.len();
                start = end;
                sync_resets.push(SyncReset {
                    start: fwd_start,
                    end: fwd_end,
                    replacement,
                });
            } else {
                split_sync_reset = true;
            }
        }
        crate::boundary::Event::MouseHandoff => {
            if capture && (kitty || !state.child_mouse() || !was_child) {
                let (tracking, encoding) = if kitty {
                    let encoding = if state.mouse.encoding == 1016 {
                        1016
                    } else {
                        1006
                    };
                    (1003, encoding)
                } else if state.child_mouse() {
                    (state.mouse.tracking, state.mouse.encoding)
                } else {
                    (1003, 1006)
                };
                out.extend_from_slice(&bytes[start..end]);
                start = end;

                out.extend_from_slice(b"\x1b[?1003l\x1b[?1006l");
                for mode in [encoding, tracking] {
                    if mode != 0 {
                        write!(out, "\x1b[?{mode}h").expect("Vec write");
                    }
                }
            }
            was_child = state.child_mouse();
        }
    });
    out.extend_from_slice(&bytes[start..]);
    // Replay the same clears in the text and forage models, in PTY output order.
    for offset in clears.into_iter().rev() {
        bytes.splice(offset..offset, CLEAR_VIEWPORT.iter().copied());
    }
    Relay {
        bell,
        split_sync_reset,
    }
}

fn render_batch(
    out: &mut impl Write,
    erase: &[u8],
    bytes: &[u8],
    sprite: &[u8],
    sync_mode: SyncMode,
    sync_resets: &[SyncReset],
) -> io::Result<()> {
    match sync_mode {
        SyncMode::Separate => {
            write_update(out, erase)?;
            out.write_all(bytes)?;
            write_update(out, sprite)
        }
        SyncMode::WrapAll => {
            if erase.is_empty() && sprite.is_empty() {
                return out.write_all(bytes);
            }
            out.write_all(b"\x1b[?2026h")?;
            cursor_update(out, erase)?;
            write_deferring_sync_resets(out, bytes, sync_resets)?;
            cursor_update(out, sprite)?;
            out.write_all(b"\x1b[?2026l")
        }
        SyncMode::ContinueOpen => {
            write_deferring_sync_resets(out, bytes, sync_resets)?;
            cursor_update(out, sprite)?;
            out.write_all(b"\x1b[?2026l")
        }
    }
}

fn write_deferring_sync_resets(
    out: &mut impl Write,
    bytes: &[u8],
    sync_resets: &[SyncReset],
) -> io::Result<()> {
    let mut pos = 0;
    for reset in sync_resets {
        out.write_all(&bytes[pos..reset.start])?;
        if let Some(replacement) = &reset.replacement {
            out.write_all(replacement)?;
        }
        pos = reset.end;
    }
    out.write_all(&bytes[pos..])
}

fn retry(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

fn write_update(out: &mut impl Write, update: &[u8]) -> io::Result<()> {
    if !update.is_empty() {
        out.write_all(b"\x1b[?2026h")?;
        cursor_update(out, update)?;
        out.write_all(b"\x1b[?2026l")?;
    }
    Ok(())
}

fn cursor_update(out: &mut impl Write, update: &[u8]) -> io::Result<()> {
    if !update.is_empty() {
        out.write_all(b"\x1b7")?;
        out.write_all(update)?;
        out.write_all(b"\x1b8")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kitty_tracks_hover_across_screen_switches_and_preserves_child_encoding() {
        let mut b = crate::boundary::Boundary::default();
        let mut out = Vec::new();
        let mut sync = Vec::new();
        relay_modes(
            &mut b,
            &mut b"\x1b[?1049h".to_vec(),
            true,
            true,
            &mut out,
            &mut sync,
        );
        assert!(out.ends_with(b"\x1b[?1006h\x1b[?1003h"));
        assert_eq!(b.mouse.tracking, 0);
        relay_modes(
            &mut b,
            &mut b"\x1b[?1000h\x1b[?1016h".to_vec(),
            true,
            true,
            &mut out,
            &mut sync,
        );
        assert!(out.ends_with(b"\x1b[?1016h\x1b[?1003h"));
        relay_modes(
            &mut b,
            &mut b"\x1b[?1016l\x1b[?1049l".to_vec(),
            true,
            true,
            &mut out,
            &mut sync,
        );
        assert!(out.ends_with(b"\x1b[?1006h\x1b[?1003h"));
        assert_eq!(b.mouse.tracking, 1000);
    }

    #[test]
    fn mouse_handoff_survives_split_switches_and_vims_teardown_order() {
        let mut b = crate::boundary::Boundary::default();
        let mut out = Vec::new();
        let mut sync = Vec::new();
        for byte in b"\x1b[?1049h\x1b[?1002h\x1b[?1006h" {
            relay_modes(&mut b, &mut vec![*byte], true, false, &mut out, &mut sync);
        }
        assert!(b.child_mouse());
        assert_eq!(
            out,
            b"\x1b[?1049h\x1b[?1003l\x1b[?1006l\x1b[?1002h\x1b[?1006h"
        );
        out.clear();
        relay_modes(
            &mut b,
            &mut b"\x1b[?1049l\x1b[?1002l\x1b[?1006l".to_vec(),
            true,
            false,
            &mut out,
            &mut sync,
        );
        assert!(!b.child_mouse());
        assert!(out.ends_with(b"\x1b[?1006h\x1b[?1003h"));
    }

    #[test]
    fn resize_clears_after_split_output_and_before_new_text_on_each_screen() {
        let mut boundary = crate::boundary::Boundary::default();
        boundary.feed(b"primary\x1b[?1049halt\x1b[3");
        boundary.resized();
        let mut batch = b"1mnew alt\x1b[?1049lnew primary".to_vec();
        let mut out = Vec::new();
        let mut sync = Vec::new();
        relay_modes(&mut boundary, &mut batch, false, false, &mut out, &mut sync);
        assert_eq!(
            out,
            b"1m\x1b[2J\x1b[Hnew alt\x1b[?1049l\x1b[2J\x1b[Hnew primary"
        );
        assert_eq!(batch, out);
    }

    #[test]
    fn idle_resize_clears_once_even_without_child_output() {
        let mut boundary = crate::boundary::Boundary::default();
        boundary.resized();
        let mut out = Vec::new();
        let mut sync = Vec::new();
        for _ in 0..2 {
            relay_modes(
                &mut boundary,
                &mut Vec::new(),
                false,
                false,
                &mut out,
                &mut sync,
            );
        }
        assert_eq!(out, CLEAR_VIEWPORT);
    }

    #[test]
    fn editing_and_scrolling_share_one_transaction() {
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"erase",
            b"\x1b[K\r\n",
            b"draw",
            SyncMode::WrapAll,
            &[],
        )
        .unwrap();
        assert_eq!(
            out,
            b"\x1b[?2026h\x1b7erase\x1b8\x1b[K\r\n\x1b7draw\x1b8\x1b[?2026l"
        );
    }

    #[test]
    fn split_sequences_are_contiguous_between_updates() {
        for (a, b) in [
            (b"\x1b[".as_slice(), b"K".as_slice()),
            (&[0xe9][..], &[0xb2, 0xb8][..]),
        ] {
            let mut out = Vec::new();
            render_batch(&mut out, b"erase", a, b"", SyncMode::Separate, &[]).unwrap();
            render_batch(&mut out, b"", b, b"draw", SyncMode::Separate, &[]).unwrap();
            let raw = [b"\x1b[?2026l".as_slice(), a, b, b"\x1b[?2026h"].concat();
            assert!(out.windows(raw.len()).any(|w| w == raw));
        }
    }

    #[test]
    fn wraps_raw_update_but_skips_empty_frame() {
        let mut out = Vec::new();
        write_update(&mut out, b"").unwrap();
        assert!(out.is_empty());
        write_update(&mut out, b"\x1bP\xff\x1b\\").unwrap();
        assert_eq!(out, b"\x1b[?2026h\x1b7\x1bP\xff\x1b\\\x1b8\x1b[?2026l");
    }

    #[test]
    fn defers_child_sync_end_until_after_overlay_draw_in_single_and_split_batches() {
        // Single-batch synchronized Vim redraw with a compound ?25;2026l reset.
        let mut b = crate::boundary::Boundary::default();
        b.feed(b"\x1b[?1049h");
        let mut forwarded = Vec::new();
        let mut sync = Vec::new();
        let mut batch = b"\x1b[?2026h\x1b[2Jvim\x1b[?25;2026l".to_vec();
        let relay = relay_modes(&mut b, &mut batch, true, true, &mut forwarded, &mut sync);
        assert!(!relay.split_sync_reset);
        assert!(b.placement_disturbed);
        assert!(!b.graphics_deleted);
        let mut out = Vec::new();
        render_batch(&mut out, b"", &forwarded, b"PET", SyncMode::WrapAll, &sync).unwrap();
        assert_eq!(
            out,
            b"\x1b[?2026h\x1b[?2026h\x1b[2Jvim\x1b[?25l\x1b7PET\x1b8\x1b[?2026l"
        );

        // Multi-batch synchronized Vim redraw: batch 1 opens ?2026h, batch 2 closes it.
        forwarded.clear();
        let mut part1 = b"\x1b[?2026h\x1b[2Jhalf1".to_vec();
        relay_modes(&mut b, &mut part1, true, true, &mut forwarded, &mut sync);
        assert!(b.synchronized());
        assert!(b.placement_disturbed);
        let mut wire = Vec::new();
        render_batch(&mut wire, b"", &forwarded, b"", SyncMode::Separate, &sync).unwrap();

        forwarded.clear();
        let mut part2 = b"half2\x1b[?2026l".to_vec();
        let relay2 = relay_modes(&mut b, &mut part2, true, true, &mut forwarded, &mut sync);
        assert!(!b.synchronized());
        assert!(!relay2.split_sync_reset);
        render_batch(
            &mut wire,
            b"",
            &forwarded,
            b"PET",
            SyncMode::ContinueOpen,
            &sync,
        )
        .unwrap();
        assert_eq!(
            wire,
            b"\x1b[?2026h\x1b[2Jhalf1half2\x1b7PET\x1b8\x1b[?2026l"
        );
    }

    #[test]
    fn compound_mouse_and_sync_reset_preserves_mouse_handoff() {
        let mut b = crate::boundary::Boundary::default();
        b.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?2026h");
        let mut forwarded = Vec::new();
        let mut sync = Vec::new();
        let mut batch = b"body\x1b[?1000;2026l".to_vec();
        let relay = relay_modes(&mut b, &mut batch, true, true, &mut forwarded, &mut sync);
        assert!(!relay.split_sync_reset);
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"",
            &forwarded,
            b"PET",
            SyncMode::ContinueOpen,
            &sync,
        )
        .unwrap();
        assert_eq!(
            out,
            b"body\x1b[?1000l\x1b[?1003l\x1b[?1006l\x1b[?1006h\x1b[?1003h\x1b7PET\x1b8\x1b[?2026l"
        );
    }
}
