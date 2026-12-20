//! Local interactive PTY session for an ANSI-compatible terminal.
mod history;
use crate::{
    boundary::{Boundary, ChildModes},
    input::{DecodedInput, InputDecoder, DEFAULT_DETACH_KEY},
    mouse::{Buttons, MouseModes, Report},
    sys::{self, Pty, TerminalMode},
    AltScreenText, Attach, CellPixels, Context, Graphics, InlineRasterSession, InputContext,
    MouseSharing, Overlay, Pointer, Screen, ScreenSupport, Session,
};
use history::History;
use std::{
    collections::VecDeque,
    io::{self, Write},
    time::{Duration, Instant},
};

const CLEAR_VIEWPORT: &[u8] = b"\x1b[2J\x1b[H";
const BATCH_CAP: usize = 64 * 1024;
/// Overlays redraw at least this often while visible. Resizes are noticed per tick.
const TICK: Duration = Duration::from_millis(100);

struct Terminal {
    cleanup: Vec<u8>,
    _mode: TerminalMode,
    alt_screen: bool,
    child_alternate: bool,
    viewing_history: bool,
    modes: ChildModes,
}

fn reset_kitty_keyboard(out: &mut impl Write, depth: u16, set: bool) {
    if depth > 0 {
        let _ = write!(out, "\x1b[<{depth}u");
    }
    if set {
        let _ = out.write_all(b"\x1b[=0u");
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The detach key can interrupt a child application before it restores
        // mouse tracking, keyboard protocols, cursor visibility or alt screen.
        let mut out = io::stdout().lock();
        let _ = out
            .write_all(b"\x18\x1b[?2026l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1016l");
        #[cfg(windows)]
        let _ = out.write_all(b"\x1b[?9001l\x1b[?1004l");
        #[cfg(not(windows))]
        if self.modes.focus_events {
            let _ = out.write_all(b"\x1b[?1004l");
        }
        if self.modes.bracketed_paste {
            let _ = out.write_all(b"\x1b[?2004l");
        }
        if self.modes.color_scheme_events {
            let _ = out.write_all(b"\x1b[?2031l");
        }
        if self.modes.hyperlink {
            let _ = out.write_all(b"\x1b]8;;\x1b\\");
        }
        if self.modes.modify_other_keys {
            let _ = out.write_all(b"\x1b[>4;0m");
        }
        if self.child_alternate {
            reset_kitty_keyboard(
                &mut out,
                self.modes.kitty_keyboard_depth[1],
                self.modes.kitty_keyboard_set[1],
            );
        }
        let _ = out.write_all(&self.cleanup);
        let _ = out.write_all(b"\x1b[0m");
        if self.alt_screen || self.child_alternate || self.viewing_history {
            let _ = out.write_all(b"\x1b[?1049l");
        }
        reset_kitty_keyboard(
            &mut out,
            self.modes.kitty_keyboard_depth[0],
            self.modes.kitty_keyboard_set[0],
        );
        if self.modes.reset_charsets {
            let _ = out.write_all(b"\x0f\x1b(B\x1b)B");
        }
        if self.modes.origin_mode[0] {
            let _ = out.write_all(b"\x1b[?6l");
        }
        if self.modes.scroll_region[0] {
            let _ = out.write_all(b"\x1b[r");
        }
        if self.modes.autowrap_disabled {
            let _ = out.write_all(b"\x1b[?7h");
        }
        if self.modes.application_cursor {
            let _ = out.write_all(b"\x1b[?1l");
        }
        if self.modes.application_keypad {
            let _ = out.write_all(b"\x1b>");
        }
        if self.viewing_history || self.modes.cursor_hidden {
            let _ = out.write_all(b"\x1b[?25h");
        }
        let _ = out.flush();
    }
}

impl crate::foreground::ForegroundProbe for Pty {
    fn foreground_pgid(&self) -> Option<i32> {
        Pty::foreground_pgid(self)
    }

    fn foreground_pgrp_pids(&self, pgid: i32) -> Vec<i32> {
        Pty::foreground_pgrp_pids(self, pgid)
    }

    fn foreground_command(&self, pgid: i32, pids: &[i32]) -> Option<Vec<String>> {
        Pty::foreground_command(self, pgid, pids)
    }
}

enum AltGate {
    Disabled,
    Always,
    AllowList(Vec<String>),
}

impl AltGate {
    fn new(policy: &AltScreenText, shared: bool) -> Self {
        if shared {
            return Self::Always;
        }
        match policy {
            AltScreenText::Disabled => Self::Disabled,
            AltScreenText::Always => Self::Always,
            AltScreenText::AllowList(raw) => {
                let names = crate::foreground::normalize_allowlist(raw);
                if names.is_empty() {
                    Self::Disabled
                } else {
                    Self::AllowList(names)
                }
            }
        }
    }

    fn allows(&self, foreground: Option<&str>) -> bool {
        match self {
            Self::Disabled => false,
            Self::Always => true,
            Self::AllowList(names) => {
                foreground.is_some_and(|cmd| crate::foreground::matches_allowlist_name(cmd, names))
            }
        }
    }
}

fn cursor_visible(screen: Option<&Screen>, boundary: &Boundary) -> bool {
    screen.map_or_else(
        || !boundary.child_modes().cursor_hidden,
        |s| !s.grid().hide_cursor(),
    )
}

fn lossless_restore(boundary: &Boundary, screen: Option<&Screen>) -> bool {
    screen.is_some() && !boundary.degraded()
}

fn screen_support(
    alternate: bool,
    shared: bool,
    alt_allowed: bool,
    lossless_restore: bool,
) -> ScreenSupport {
    if !alternate {
        return ScreenSupport::Primary;
    }
    if shared {
        return ScreenSupport::Full;
    }
    if !alt_allowed {
        return ScreenSupport::Unsupported;
    }
    if lossless_restore {
        ScreenSupport::Full
    } else {
        ScreenSupport::Partial
    }
}

// A split frame can leave the previous focused widget visible until the
// synchronized update commits. Don't leak its keystrokes to the child during
// that interval. A child waiting for input with a saved cursor, on the other
// hand, can prevent painting indefinitely.
#[derive(Default)]
enum InputPause {
    #[default]
    Live,
    Waiting(Instant),
    Paused,
}

impl InputPause {
    fn paused(&self) -> bool {
        matches!(self, Self::Paused)
    }

    /// True only on the transition that must release keyboard focus.
    fn update(&mut self, boundary: &Boundary, now: Instant) -> bool {
        if boundary.can_draw() {
            *self = Self::Live;
            return false;
        }
        if self.paused() {
            return false;
        }
        if boundary.synchronized() || !boundary.ready() {
            match *self {
                Self::Live => {
                    *self = Self::Waiting(now + TICK);
                    return false;
                }
                Self::Waiting(deadline) if now < deadline => return false,
                _ => {}
            }
        }
        *self = Self::Paused;
        true
    }
}

fn can_wake_draw(
    browsing: bool,
    batch_empty: bool,
    prioritize_child: bool,
    pending_empty: bool,
    can_draw: bool,
    supported: bool,
) -> bool {
    !browsing && batch_empty && (!prioritize_child || pending_empty) && can_draw && supported
}

#[allow(clippy::too_many_arguments)]
fn should_draw(
    browsing: bool,
    end_can_draw: bool,
    prioritize_child: bool,
    batch_len: usize,
    batch_cap: usize,
    pending_empty: bool,
    end_supported: bool,
    screen_selected: bool,
    tick: bool,
    woken: bool,
    external_woken: bool,
    alternate: bool,
    alt_text_active: bool,
    alt_repaint_pending: bool,
) -> bool {
    !browsing
        && end_can_draw
        && (!prioritize_child || (batch_len == 0 && pending_empty))
        && end_supported
        && !screen_selected
        && (tick
            || (woken && batch_len == 0)
            || ((!alternate || alt_text_active || alt_repaint_pending || external_woken)
                && batch_len < batch_cap))
}

fn measured_pixels() -> Option<CellPixels> {
    CellPixels::from_terminal().and_then(|p| CellPixels::resolve(Some(p)).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OuterMouse {
    active: bool,
    encoding: u16,
    sync_pending: bool,
}

impl OuterMouse {
    fn new(capture: bool) -> Self {
        Self {
            active: capture,
            encoding: 1006,
            sync_pending: false,
        }
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn encoding(&self) -> u16 {
        self.encoding
    }

    /// Synchronize the outer terminal's mouse mode with `desired` (`Some(1006 | 1016)`
    /// while the session controls mouse input, `None` while native control belongs to
    /// the child). Returns `true` when the session just lost mouse control.
    fn sync(
        &mut self,
        desired: Option<u16>,
        child_mouse: MouseModes,
        child_touched_mouse: bool,
        ready: bool,
        out: &mut Vec<u8>,
    ) -> bool {
        let was_active = self.active;
        let lost = was_active && desired.is_none();
        let needs_emit = match desired {
            Some(enc) => {
                let changed = !was_active || self.encoding != enc;
                self.active = true;
                self.encoding = enc;
                changed || child_touched_mouse || self.sync_pending
            }
            None => {
                self.active = false;
                was_active || self.sync_pending
            }
        };
        if !needs_emit {
            return lost;
        }
        if !ready {
            self.sync_pending = true;
            return lost;
        }
        self.sync_pending = false;
        out.extend_from_slice(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l");
        match desired {
            Some(enc) => {
                write!(out, "\x1b[?{enc}h\x1b[?1003h").expect("Vec write");
            }
            None => {
                for mode in [child_mouse.encoding, child_mouse.tracking] {
                    if mode != 0 {
                        write!(out, "\x1b[?{mode}h").expect("Vec write");
                    }
                }
            }
        }
        lost
    }
}

fn desired_outer_mouse(
    capture: bool,
    share_mouse: bool,
    support: ScreenSupport,
    alternate: bool,
    child_mouse: MouseModes,
    pixels: CellPixels,
    allow_pixel_encoding: bool,
) -> Option<u16> {
    if !capture {
        return None;
    }
    if share_mouse {
        if !support.is_supported() {
            return None;
        }
        let encoding = if allow_pixel_encoding
            && child_mouse.encoding == 1016
            && pixels.width > 0
            && pixels.height > 0
        {
            1016
        } else {
            1006
        };
        Some(encoding)
    } else if alternate || child_mouse.tracking != 0 {
        None
    } else {
        Some(1006)
    }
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
    crate::env::validate_ops(&options.env)?;
    #[cfg(unix)]
    let mut hooks = if !direct && options.shell_events {
        sys::Hooks::prepare(
            program.as_ref(),
            options.mark_output,
            options.prompt_bottom_margin > 0,
            options.report_cwd,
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
    // Only an independent Kitty layer is exempt from hiding before writes
    // to an alternate screen. Mixed layers also need text repair.
    let kitty = graphics == Graphics::Kitty;
    let shared = kitty && !options.kitty_text_overlay;
    let share_mouse = kitty || options.mouse_sharing == MouseSharing::SupportedScreens;
    let prioritize_child = shared && options.prioritize_child_io;
    let alt_gate = AltGate::new(&options.alt_screen_text, shared);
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
        env: &options.env,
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
    if let Some(waker) = &options.waker {
        pty.attach_waker(waker)?;
    }
    #[cfg(unix)]
    let has_hooks = hooks.is_some();
    #[cfg(windows)]
    let has_hooks = false;
    let mut foreground = crate::foreground::ForegroundTracker::new(
        &options.command,
        direct,
        pty.child_pgid(),
        has_hooks,
        epoch,
    );
    mode.enter_raw()?;
    let mut terminal = Terminal {
        cleanup,
        _mode: mode,
        alt_screen: options.alt_screen,
        child_alternate: false,
        viewing_history: false,
        modes: ChildModes::default(),
    };
    let capture_mouse = options.mouse;
    let mut outer_mouse = OuterMouse::new(capture_mouse);
    let new_history = |size: sys::Size| {
        if capture_mouse {
            History::new(size.rows, size.cols, options.alt_screen)
        } else {
            None
        }
    };
    let mut history = new_history(s);
    let mut decoder = InputDecoder::default();
    let mut paste_forwarder = PasteForwarder::default();
    let mut buttons = Buttons::default();
    let mut input_deadline = None;
    let mut input_pause = InputPause::default();
    let mut screen = if options.restore_text {
        Screen::new(s.rows, s.cols, (1, 1))
    } else {
        None
    };
    macro_rules! cx {
        ($now:expr, $alternate:expr, $support:expr, $cursor_visible:expr, $lossless_restore:expr) => {
            Context {
                now: $now,
                epoch,
                cols: s.cols,
                rows: s.rows,
                cell: pixels,
                graphics,
                alternate: $alternate,
                support: $support,
                foreground: foreground.command(),
                cursor_visible: $cursor_visible,
                lossless_restore: $lossless_restore,
                screen: &mut screen,
                pending_output: None,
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
    let mut pending = VecDeque::<u8>::new();
    let mut delivered = Vec::new();
    let mut intercept_buf = Vec::new();
    let mut input = [0u8; 4096];
    let mut output = [0u8; 8192];
    #[cfg(unix)]
    let mut event = vec![0u8; crate::shell::MAX_EVENT];
    let mut forwarded = Vec::new();
    let mut sync_resets = Vec::new();
    let mut mouse_sync = Vec::new();
    let mut update = Vec::new();
    let mut sprite = Vec::new();
    let mut last_tick = None;
    let mut batch = Vec::with_capacity(BATCH_CAP);
    let mut tail = Vec::new();
    let mut sync_repaint_pending = false;
    let mut due = None;
    let mut boundary = Boundary::default();
    let mut current_support = ScreenSupport::Primary;
    let mut alt_repaint_pending = false;
    let mut external_woken = false;
    let mut input_consumed = false;
    let mut child_eof = false;
    loop {
        let now = Instant::now();
        if input_deadline.is_some_and(|d| now >= d) {
            input_deadline = None;
            if current_support.is_supported() {
                foreground.refresh(&pty, now, false);
                let alt_ok = !boundary.alternate || shared || alt_gate.allows(foreground.command());
                if !alt_ok {
                    due.get_or_insert(now);
                }
                let info = InputDispatch {
                    alternate: boundary.alternate,
                    support: current_support,
                    foreground: foreground.command(),
                    bypass_intercept: !alt_ok || input_pause.paused(),
                    cols: s.cols,
                    rows: s.rows,
                    pixels,
                    mouse_encoding: outer_mouse.encoding(),
                    share_mouse,
                    child_mouse: boundary.mouse,
                    can_history_scroll: !boundary.alternate
                        && !boundary.child_mouse_tracking()
                        && boundary.can_draw(),
                };
                decoder.flush(|ev| {
                    dispatch_decoded_input(
                        ev,
                        &info,
                        overlay,
                        &mut buttons,
                        &mut history,
                        &mut paste_forwarder,
                        &mut intercept_buf,
                        &mut pending,
                        &mut input_consumed,
                    );
                });
            } else {
                decoder.drain_raw_reset(|raw, in_paste| {
                    if in_paste {
                        paste_forwarder.on_payload(raw, &mut pending);
                    } else {
                        pending.extend(raw);
                    }
                });
                paste_forwarder.flush_to_bypass(&mut pending);
            }
        }
        #[cfg(unix)]
        if let Some(hooks) = &hooks {
            for _ in 0..64 {
                match hooks.recv(&mut event) {
                    Ok(n) => {
                        if let Some(event) = crate::shell::parse(&event[..n]) {
                            foreground.note_shell_event(event);
                            overlay.shell(event);
                        } else if options.report_cwd {
                            if let Some(directory) = crate::shell::parse_cwd(&event[..n]) {
                                overlay.shell_cwd(directory);
                            }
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
                let cur = cursor_visible(screen.as_ref(), &boundary);
                let loss = lossless_restore(&boundary, screen.as_ref());
                overlay.hide(
                    &mut cx!(now, boundary.alternate, current_support, cur, loss),
                    &mut update,
                );
                boundary.charsets.protect(&mut update);
                cursor_update(&mut out, &update, boundary.origin_mode())?;
                overlay.pointer_reset();
                overlay.focus_reset();
                buttons = Buttons::default();
                overlay.invalidate();
            }
            terminal.viewing_history = browsing;
            history.present(&mut out, screen.as_ref())?;
            out.write_all(b"\x1b[?2026l")?;
        }
        let can_wake = can_wake_draw(
            browsing,
            batch.is_empty(),
            prioritize_child,
            pending.is_empty(),
            boundary.can_draw(),
            current_support.is_supported(),
        );
        let mut wake = if can_wake { overlay.wake_at(now) } else { None };
        let redraw_requested = external_woken || input_consumed;
        let woken = wake.is_some_and(|w| now >= w) || (redraw_requested && can_wake);
        if tick || woken || due.is_some_and(|d| now >= d) || batch.len() == BATCH_CAP {
            // Keep the entire CSI available for rewriting a compound sync
            // reset, even when a tick or the batch cap splits its bytes.
            let prefix = batch_prefix_len(&batch);
            tail.extend_from_slice(&batch[prefix..]);
            batch.truncate(prefix);
            let start = boundary.can_draw();
            let was_sync = boundary.synchronized();
            let was_alternate = boundary.alternate;
            let was_origin = boundary.origin_mode();
            let was_charsets = boundary.charsets;
            let was_support = current_support;
            let was_cursor_visible = cursor_visible(screen.as_ref(), &boundary);
            let was_lossless_restore = lossless_restore(&boundary, screen.as_ref());
            forwarded.clear();
            let relay = relay_modes(&mut boundary, &mut batch, &mut forwarded, &mut sync_resets);
            terminal.modes = boundary.child_modes();
            if relay.bell {
                overlay.bell();
            }
            if !batch.is_empty() {
                foreground.note_child_output();
            }
            if tick || boundary.screen_selected || !batch.is_empty() || foreground.needs_refresh() {
                foreground.refresh(&pty, now, boundary.screen_selected);
            }
            let alt_allowed = boundary.alternate && alt_gate.allows(foreground.command());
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
            let pre_alt_text = !shared && was_alternate && was_support.is_supported();
            let lost_support =
                was_support.is_supported() && boundary.alternate && !shared && !alt_allowed;
            update.clear();
            if !browsing && start && (!batch.is_empty() || lost_support) {
                if (boundary.screen_selected && was_support.is_supported())
                    || lost_support
                    || (!prioritize_child && (!was_alternate || pre_alt_text))
                {
                    let mut cx = cx!(
                        now,
                        was_alternate,
                        was_support,
                        was_cursor_visible,
                        was_lossless_restore
                    );
                    if end
                        && !lost_support
                        && !boundary.screen_selected
                        && !shared
                        && boundary.simple_writes()
                        && (was_alternate || options.prompt_bottom_margin == 0)
                    {
                        cx.pending_output = Some(&batch);
                    }
                    overlay.hide(&mut cx, &mut update);
                } else if prioritize_child
                    && !batch.is_empty()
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
            if (was_alternate && shared) || prioritize_child || (kitty && !shared) {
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
                    if boundary.alternate
                        || boundary.child_mouse_tracking()
                        || boundary.screen_selected
                    {
                        history.bottom();
                    }
                }
                if let Some(screen) = &mut screen {
                    screen.feed(&batch);
                }
            }
            let end_cursor_visible = cursor_visible(screen.as_ref(), &boundary);
            let end_lossless_restore = lossless_restore(&boundary, screen.as_ref());
            let end_support = screen_support(
                boundary.alternate,
                shared,
                alt_allowed,
                end_lossless_restore,
            );
            current_support = end_support;
            let pause = input_pause.update(&boundary, now);
            if was_support.is_supported() && (!end_support.is_supported() || pause) {
                overlay.focus_reset();
            }
            if was_support.is_supported() && !end_support.is_supported() {
                // A focus handoff is not a paste terminator. Keep decoding
                // until the real end so its payload cannot become hotkeys.
                if !decoder.in_paste() {
                    decoder.drain_raw_reset(|raw, _| pending.extend(raw));
                    paste_forwarder.flush_to_bypass(&mut pending);
                }
                input_deadline = None;
            }
            let desired_mouse = desired_outer_mouse(
                capture_mouse,
                share_mouse,
                end_support,
                boundary.alternate,
                boundary.mouse,
                pixels,
                !cfg!(windows),
            );
            mouse_sync.clear();
            let was_mouse_active = outer_mouse.is_active();
            let lost_mouse = outer_mouse.sync(
                desired_mouse,
                boundary.mouse,
                relay.mouse_changed || boundary.screen_selected,
                boundary.ready(),
                &mut mouse_sync,
            );
            if lost_mouse || (was_mouse_active && !shared && boundary.screen_selected) {
                buttons = Buttons::default();
                overlay.pointer_reset();
            }
            if !batch.is_empty() {
                overlay.output(
                    &batch,
                    &mut cx!(
                        now,
                        boundary.alternate,
                        end_support,
                        end_cursor_visible,
                        end_lossless_restore
                    ),
                );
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
            let alt_text_active = !shared && boundary.alternate && end_support.is_supported();
            let browsing = history.as_ref().is_some_and(History::browsing);
            // A synchronized presentation must not lose its repair just
            // because the last read filled the batch exactly.
            let commit = !shared && (sync_repaint_pending || !sync_resets.is_empty());
            if should_draw(
                browsing,
                end,
                prioritize_child,
                batch.len(),
                BATCH_CAP,
                pending.is_empty(),
                end_support.is_supported(),
                boundary.screen_selected,
                tick || commit,
                woken,
                redraw_requested,
                boundary.alternate,
                alt_text_active,
                alt_repaint_pending,
            ) {
                overlay.draw(
                    &mut cx!(
                        now,
                        boundary.alternate,
                        end_support,
                        end_cursor_visible,
                        end_lossless_restore
                    ),
                    &mut sprite,
                )?;
                if let Some(keys) = overlay.take_edit_keys() {
                    if pending.is_empty() && !decoder.has_pending() && !decoder.in_paste() {
                        pending.extend(keys);
                    }
                }
                alt_repaint_pending = false;
                external_woken = false;
                input_consumed = false;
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
            // A child reset can be followed by a partial OSC/DCS in the
            // same batch. Hold the outer update until it's safe to write
            // again, even though the child's sync flag is already clear.
            let sync_mode = if !shared
                && (sync_repaint_pending || !update.is_empty())
                && (boundary.synchronized() || (commit && !boundary.ready()))
            {
                SyncMode::KeepOpen
            } else if sync_repaint_pending {
                SyncMode::ContinueOpen
            } else if start && end && !boundary.screen_selected && !relay.split_sync_reset {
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
            sync_repaint_pending = sync_mode == SyncMode::KeepOpen;
            let end_origin = boundary.origin_mode();
            was_charsets.protect(&mut update);
            boundary.charsets.protect(&mut sprite);
            if refresh_history {
                write_deferring_sync_resets(&mut out, &forwarded, &sync_resets)?;
                cursor_update(&mut out, &sprite, end_origin)?;
            } else {
                render_batch(
                    &mut out,
                    &update,
                    was_origin,
                    &forwarded,
                    &sprite,
                    end_origin,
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
            if !mouse_sync.is_empty() {
                out.write_all(&mouse_sync)?;
            }
            batch.clear();
            batch.append(&mut tail);
            due = None;
            wake = None;
            if can_wake_draw(
                browsing,
                batch.is_empty(),
                prioritize_child,
                pending.is_empty(),
                boundary.can_draw(),
                current_support.is_supported(),
            ) {
                wake = if external_woken || input_consumed {
                    Some(Instant::now())
                } else {
                    overlay.wake_at(Instant::now())
                };
            }
        }
        out.flush()?;
        if pending.is_empty() {
            if let Some(rx) = widget_input.as_ref() {
                while pending.is_empty() {
                    let Ok(bytes) = rx.try_recv() else {
                        break;
                    };
                    pending.extend(bytes);
                }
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
        if ready.woken {
            external_woken = true;
        }
        if ready.output {
            let room = output.len().min(BATCH_CAP - batch.len());
            match pty.read_output(&mut output[..room]) {
                Ok(0) => {
                    child_eof = true;
                    break;
                }
                Ok(n) => {
                    batch.extend_from_slice(&output[..n]);
                    if batch_delay.is_zero() || crate::boundary::ends_with_sync_end(&batch) {
                        due = Some(Instant::now());
                    } else {
                        due.get_or_insert_with(|| Instant::now() + batch_delay);
                    }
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
            // Custom detach keys keep their byte-level semantics. The
            // default chord is checked after decoding (including paste).
            if options
                .detach_key
                .is_some_and(|key| key != DEFAULT_DETACH_KEY && bytes.contains(&key))
            {
                break;
            }
            // Even on unsupported screens, recognize the default detach
            // chord in enhanced keyboard protocols. Interception stays off.
            if current_support.is_supported()
                || options.detach_key == Some(DEFAULT_DETACH_KEY)
                || decoder.in_paste()
            {
                let input_now = Instant::now();
                foreground.refresh(&pty, input_now, false);
                let alt_ok = !boundary.alternate || shared || alt_gate.allows(foreground.command());
                if !alt_ok {
                    due.get_or_insert(input_now);
                }
                let info = InputDispatch {
                    alternate: boundary.alternate,
                    support: current_support,
                    foreground: foreground.command(),
                    bypass_intercept: !alt_ok || input_pause.paused(),
                    cols: s.cols,
                    rows: s.rows,
                    pixels,
                    mouse_encoding: outer_mouse.encoding(),
                    share_mouse,
                    child_mouse: boundary.mouse,
                    can_history_scroll: !boundary.alternate
                        && !boundary.child_mouse_tracking()
                        && boundary.can_draw(),
                };
                let mut detach = false;
                decoder.feed(bytes, outer_mouse.is_active(), |ev| {
                    if detach || ev.is_detach(options.detach_key) {
                        detach = true;
                        return;
                    }
                    dispatch_decoded_input(
                        ev,
                        &info,
                        overlay,
                        &mut buttons,
                        &mut history,
                        &mut paste_forwarder,
                        &mut intercept_buf,
                        &mut pending,
                        &mut input_consumed,
                    );
                });
                if detach {
                    break;
                }
                input_deadline = decoder.pending_timeout().map(|d| Instant::now() + d);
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
    let was_origin = boundary.origin_mode();
    if start && current_support.is_supported() {
        let cur = cursor_visible(screen.as_ref(), &boundary);
        let loss = lossless_restore(&boundary, screen.as_ref());
        overlay.hide(
            &mut cx!(
                Instant::now(),
                boundary.alternate,
                current_support,
                cur,
                loss
            ),
            &mut update,
        );
    }
    boundary.charsets.protect(&mut update);
    forwarded.clear();
    let relay = relay_modes(&mut boundary, &mut batch, &mut forwarded, &mut sync_resets);
    terminal.child_alternate = boundary.alternate;
    terminal.modes = boundary.child_modes();
    let sync_mode =
        if start && boundary.can_draw() && !boundary.screen_selected && !relay.split_sync_reset {
            SyncMode::WrapAll
        } else {
            SyncMode::Separate
        };
    render_batch(
        &mut out,
        &update,
        was_origin,
        &forwarded,
        &[],
        false,
        sync_mode,
        &sync_resets,
    )?;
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

#[derive(Default)]
struct PasteForwarder {
    start_deferred: bool,
    child_open: bool,
    saw_payload: bool,
    discard: bool,
}

impl PasteForwarder {
    fn on_start(&mut self, raw: &[u8], bypass: bool, pending: &mut VecDeque<u8>) {
        if bypass {
            pending.extend(raw);
            self.start_deferred = false;
            self.child_open = true;
            self.saw_payload = false;
        } else {
            self.start_deferred = true;
            self.child_open = false;
            self.saw_payload = false;
        }
    }

    fn on_payload(&mut self, forwarded: &[u8], pending: &mut VecDeque<u8>) {
        if self.discard {
            return;
        }
        self.saw_payload = true;
        if !forwarded.is_empty() {
            if self.start_deferred {
                pending.extend(b"\x1b[200~");
                self.start_deferred = false;
                self.child_open = true;
            }
            pending.extend(forwarded);
        }
    }

    fn on_end(&mut self, raw: &[u8], bypass: bool, pending: &mut VecDeque<u8>) {
        if self.child_open {
            pending.extend(raw);
        } else if self.start_deferred && (bypass || !self.saw_payload) {
            pending.extend(b"\x1b[200~");
            pending.extend(raw);
        }
        *self = Self::default();
    }

    fn flush_to_bypass(&mut self, pending: &mut VecDeque<u8>) {
        if self.start_deferred {
            pending.extend(b"\x1b[200~");
        }
        *self = Self::default();
    }
}

struct InputDispatch<'a> {
    alternate: bool,
    support: ScreenSupport,
    foreground: Option<&'a str>,
    bypass_intercept: bool,
    cols: u16,
    rows: u16,
    pixels: CellPixels,
    mouse_encoding: u16,
    share_mouse: bool,
    child_mouse: MouseModes,
    can_history_scroll: bool,
}

#[allow(clippy::too_many_arguments)]
fn dispatch_decoded_input<O: Overlay + ?Sized>(
    event: DecodedInput<'_>,
    info: &InputDispatch<'_>,
    overlay: &mut O,
    buttons: &mut Buttons,
    history: &mut Option<History>,
    paste: &mut PasteForwarder,
    intercept_buf: &mut Vec<u8>,
    pending: &mut VecDeque<u8>,
    input_consumed: &mut bool,
) {
    let bypass = info.bypass_intercept
        || !info.support.is_supported()
        || history.as_ref().is_some_and(History::browsing);
    match event {
        DecodedInput::Mouse(report) => {
            dispatch_mouse_report(report, info, overlay, buttons, history, pending);
        }
        DecodedInput::Passthrough(raw) => {
            pending.extend(raw);
        }
        DecodedInput::PasteStart(raw) => {
            if !bypass && overlay.discard_paste() {
                paste.discard = true;
                *input_consumed = true;
            } else {
                paste.on_start(raw, bypass, pending);
            }
        }
        DecodedInput::PasteEnd(raw) => {
            paste.on_end(raw, bypass, pending);
        }
        DecodedInput::Chunk { chunk, in_paste } => {
            if in_paste && paste.discard {
                return;
            }
            if bypass {
                if in_paste {
                    paste.on_payload(chunk.raw, pending);
                } else {
                    pending.extend(chunk.raw);
                }
                return;
            }
            intercept_buf.clear();
            let cx = InputContext {
                alternate: info.alternate,
                support: info.support,
                foreground: info.foreground,
                in_paste,
            };
            overlay.intercept_input(chunk, &cx, intercept_buf);
            if intercept_buf.as_slice() != chunk.raw {
                *input_consumed = true;
            }
            if in_paste {
                paste.on_payload(intercept_buf, pending);
            } else {
                pending.extend(intercept_buf.iter().copied());
            }
        }
    }
}

fn dispatch_mouse_report<O: Overlay + ?Sized>(
    report: Report<'_>,
    info: &InputDispatch<'_>,
    overlay: &mut O,
    buttons: &mut Buttons,
    history: &mut Option<History>,
    out: &mut VecDeque<u8>,
) {
    let pointer = |col, row, pixel| Pointer {
        kind: report.kind(),
        col,
        row,
        pixel,
        button: report.button,
    };
    // ConPTY translates SGR cell reports into the child's input mode.
    let modes = if cfg!(windows) {
        MouseModes {
            tracking: 1003,
            encoding: 1006,
        }
    } else {
        info.child_mouse
    };
    let (col, row) = report.cell(info.mouse_encoding, (info.pixels.width, info.pixels.height));
    let pixel = (info.mouse_encoding == 1016).then_some((report.x, report.y));
    let p = pointer(col, row, pixel);
    if info.can_history_scroll {
        if let Some(history) = history {
            if report.is_wheel() {
                if !history.browsing() && overlay.captures_scroll(&p) {
                    overlay.pointer(p);
                } else if let Some(direction) = p.scroll() {
                    history.scroll(direction);
                }
                return;
            }
            if history.browsing() {
                return;
            }
        }
    }
    if info.share_mouse || cfg!(windows) {
        if report.is_wheel() {
            if overlay.captures_scroll(&p) {
                overlay.pointer(p);
            } else {
                overlay.pointer_passed(p);
                report.forward(modes, out);
            }
        } else {
            let hit = overlay.hit(&p);
            if buttons.overlay_owns(report, hit) {
                overlay.pointer(p);
            } else {
                if report.is_hover() {
                    overlay.pointer(p);
                } else {
                    overlay.pointer_passed(p);
                }
                report.forward(modes, out);
            }
        }
    } else if report.is_wheel() {
        if overlay.captures_scroll(&p) {
            overlay.pointer(p);
        }
    } else if report.is_hover() && (report.x > info.cols || report.y > info.rows) {
        overlay.pointer(pointer(report.x, report.y, None));
    } else if info.cols > 1 && info.rows > 0 {
        overlay.pointer(pointer(
            report.x.min(info.cols - 1),
            report.y.min(info.rows),
            None,
        ));
    }
}

/// Hold only an unfinished CSI or UTF-8 suffix, never a whole child frame.
/// A bare ESC is ambiguous until the introducer arrives. A C1 CSI byte can
/// also be the last byte of a UTF-8 character.
fn batch_prefix_len(bytes: &[u8]) -> usize {
    let len = crate::input::complete_utf8_len(bytes);
    let bytes = &bytes[..len];
    let offset = len.saturating_sub(130); // ESC [ and Boundary's 128-byte limit
    let Some(pos) = bytes[offset..]
        .iter()
        .rposition(|&b| matches!(b, 0x1b | 0x9b))
    else {
        return len;
    };
    let pos = offset + pos;
    let params = match &bytes[pos..] {
        [0x1b] => return pos,
        [0x1b, b'[', rest @ ..] => rest,
        [0x9b, rest @ ..] if crate::input::complete_utf8_len(&bytes[..pos]) == pos => rest,
        _ => return len,
    };
    if params.iter().all(|b| (0x20..=0x3f).contains(b)) {
        pos
    } else {
        len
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
    KeepOpen,
    ContinueOpen,
}

struct Relay {
    bell: bool,
    split_sync_reset: bool,
    mouse_changed: bool,
}

// Relay child output, inserting resize clears at exact terminal sequence
// boundaries and tracking synchronized updates and mouse mode changes.
fn relay_modes(
    boundary: &mut crate::boundary::Boundary,
    bytes: &mut Vec<u8>,
    out: &mut Vec<u8>,
    sync_resets: &mut Vec<SyncReset>,
) -> Relay {
    let mut start = 0;
    let mut clears = Vec::new();
    let mut split_sync_reset = false;
    let mut mouse_changed = false;
    sync_resets.clear();
    let bell = boundary.feed_with(bytes, |end, _state, event| match event {
        crate::boundary::Event::Sgr
        | crate::boundary::Event::DecGraphic(_)
        | crate::boundary::Event::Reset
        | crate::boundary::Event::RestorePen
        | crate::boundary::Event::Hyperlink => {}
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
        crate::boundary::Event::MouseHandoff | crate::boundary::Event::ScreenChange(_) => {
            mouse_changed = true;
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
        mouse_changed,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_batch(
    out: &mut impl Write,
    erase: &[u8],
    erase_origin: bool,
    bytes: &[u8],
    sprite: &[u8],
    sprite_origin: bool,
    sync_mode: SyncMode,
    sync_resets: &[SyncReset],
) -> io::Result<()> {
    match sync_mode {
        SyncMode::Separate => {
            write_update(out, erase, erase_origin)?;
            out.write_all(bytes)?;
            write_update(out, sprite, sprite_origin)
        }
        SyncMode::WrapAll => {
            if erase.is_empty() && sprite.is_empty() {
                return out.write_all(bytes);
            }
            out.write_all(b"\x1b[?2026h")?;
            cursor_update(out, erase, erase_origin)?;
            write_deferring_sync_resets(out, bytes, sync_resets)?;
            cursor_update(out, sprite, sprite_origin)?;
            out.write_all(b"\x1b[?2026l")
        }
        SyncMode::KeepOpen => {
            // Start the presentation *before* erasing the overlay. The
            // child can open/close multiple updates before the final batch.
            if !erase.is_empty() {
                out.write_all(b"\x1b[?2026h")?;
                cursor_update(out, erase, erase_origin)?;
            }
            write_deferring_sync_resets(out, bytes, sync_resets)
        }
        SyncMode::ContinueOpen => {
            write_deferring_sync_resets(out, bytes, sync_resets)?;
            cursor_update(out, sprite, sprite_origin)?;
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

fn write_update(out: &mut impl Write, update: &[u8], origin_mode: bool) -> io::Result<()> {
    if !update.is_empty() {
        out.write_all(b"\x1b[?2026h")?;
        cursor_update(out, update, origin_mode)?;
        out.write_all(b"\x1b[?2026l")?;
    }
    Ok(())
}

fn cursor_update(out: &mut impl Write, update: &[u8], origin_mode: bool) -> io::Result<()> {
    if !update.is_empty() {
        out.write_all(b"\x1b7")?;
        if origin_mode {
            out.write_all(b"\x1b[?6l")?;
        }
        out.write_all(update)?;
        out.write_all(b"\x1b8")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_sync_preserves_focus_but_a_stalled_frame_yields_once() {
        let mut boundary = Boundary::default();
        let mut pause = InputPause::default();
        let now = Instant::now();
        boundary.feed(b"\x1b[?2026h\x1b7");
        assert!(!pause.update(&boundary, now));
        assert!(!pause.paused());
        boundary.feed(b"\x1b8\x1b[?2026l");
        assert!(!pause.update(&boundary, now + TICK / 2));
        assert!(!pause.paused());
        boundary.feed(b"\x1b[?2026h");
        assert!(!pause.update(&boundary, now + TICK));
        assert!(pause.update(&boundary, now + 2 * TICK));
        assert!(pause.paused());
        assert!(!pause.update(&boundary, now + 3 * TICK));
        boundary.feed(b"\x1b[?2026l");
        assert!(!pause.update(&boundary, now + 4 * TICK));
        assert!(!pause.paused());
    }

    #[test]
    fn restoration_loss_stays_with_the_grid_that_has_the_styled_text() {
        let screen = Screen::new(12, 60, (1, 1)).unwrap();
        let mut b = Boundary::default();
        for seq in [
            b"\x1b[9mstruck".as_slice(),
            b"\x1b]8;;https://example.org\x07link\x1b]8;;\x07",
            b"\x1b_Ga=T;data\x1b\\",
        ] {
            b.feed(seq);
            assert!(!lossless_restore(&b, Some(&screen)));
            b.feed(b"\x1b[?1049h");
            assert!(lossless_restore(&b, Some(&screen)));
            b.feed(b"\x1b[?1049l");
            assert!(!lossless_restore(&b, Some(&screen)));
            b.feed(b"\x1b[2J");
            assert!(lossless_restore(&b, Some(&screen)));
        }
    }

    #[test]
    fn kitty_tracks_hover_across_screen_switches_and_preserves_child_encoding() {
        let mut b = crate::boundary::Boundary::default();
        let mut outer = OuterMouse::new(true);
        let mut out = Vec::new();
        let mut sync = Vec::new();
        let pixels = CellPixels {
            width: 8,
            height: 16,
        };

        let relay = relay_modes(&mut b, &mut b"\x1b[?1049h".to_vec(), &mut out, &mut sync);
        let desired = desired_outer_mouse(
            true,
            true,
            ScreenSupport::Full,
            b.alternate,
            b.mouse,
            pixels,
            true,
        );
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(out.ends_with(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"));
        assert_eq!(outer.encoding(), 1006);
        assert_eq!(b.mouse.tracking, 0);

        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1000h\x1b[?1016h".to_vec(),
            &mut out,
            &mut sync,
        );
        let desired = desired_outer_mouse(
            true,
            true,
            ScreenSupport::Full,
            b.alternate,
            b.mouse,
            pixels,
            true,
        );
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(out.ends_with(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1016h\x1b[?1003h"));
        assert_eq!(outer.encoding(), 1016);

        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1016l\x1b[?1049l".to_vec(),
            &mut out,
            &mut sync,
        );
        let desired = desired_outer_mouse(
            true,
            true,
            ScreenSupport::Primary,
            b.alternate,
            b.mouse,
            pixels,
            true,
        );
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(out.ends_with(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"));
        assert_eq!(outer.encoding(), 1006);
        assert_eq!(b.mouse.tracking, 1000);
    }

    #[test]
    fn mouse_handoff_survives_split_switches_and_vims_teardown_order() {
        let mut b = crate::boundary::Boundary::default();
        let mut outer = OuterMouse::new(true);
        let mut out = Vec::new();
        let mut sync = Vec::new();
        let zero_pixels = CellPixels {
            width: 0,
            height: 0,
        };
        let mut lost_count = 0;
        for byte in b"\x1b[?1049h\x1b[?1002h\x1b[?1006h" {
            let relay = relay_modes(&mut b, &mut vec![*byte], &mut out, &mut sync);
            let support = if b.alternate {
                ScreenSupport::Unsupported
            } else {
                ScreenSupport::Primary
            };
            let desired = desired_outer_mouse(
                true,
                false,
                support,
                b.alternate,
                b.mouse,
                zero_pixels,
                true,
            );
            if outer.sync(
                desired,
                b.mouse,
                relay.mouse_changed || b.screen_selected,
                b.ready(),
                &mut out,
            ) {
                lost_count += 1;
            }
        }
        assert_eq!(lost_count, 1);
        assert!(!outer.is_active());
        assert!(b.alternate && b.child_mouse_tracking());
        assert_eq!(
            out,
            b"\x1b[?1049h\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1002h\x1b[?1006h"
        );
        out.clear();

        // Vim tears down ?1049l before ?1002l?1006l: under KittyOnly, control
        // stays with the child until tracking is also disabled.
        let relay = relay_modes(&mut b, &mut b"\x1b[?1049l".to_vec(), &mut out, &mut sync);
        let desired = desired_outer_mouse(
            true,
            false,
            ScreenSupport::Primary,
            b.alternate,
            b.mouse,
            zero_pixels,
            true,
        );
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(!outer.is_active());
        assert_eq!(out, b"\x1b[?1049l");

        out.clear();
        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1002l\x1b[?1006l".to_vec(),
            &mut out,
            &mut sync,
        );
        let desired = desired_outer_mouse(
            true,
            false,
            ScreenSupport::Primary,
            b.alternate,
            b.mouse,
            zero_pixels,
            true,
        );
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(outer.is_active());
        assert!(!b.child_mouse_tracking());
        assert!(out.ends_with(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"));
    }

    #[test]
    fn outer_mouse_guards_pixel_mode_and_syncs_supported_to_unsupported_transitions() {
        let zero_pixels = CellPixels {
            width: 0,
            height: 0,
        };
        let real_pixels = CellPixels {
            width: 10,
            height: 20,
        };
        let child_pixel_mouse = MouseModes {
            tracking: 1002,
            encoding: 1016,
        };

        // Never negotiate 1016 when cell pixel size is unknown (0x0) or on Windows.
        assert_eq!(
            desired_outer_mouse(
                true,
                true,
                ScreenSupport::Full,
                true,
                child_pixel_mouse,
                zero_pixels,
                true,
            ),
            Some(1006)
        );
        assert_eq!(
            desired_outer_mouse(
                true,
                true,
                ScreenSupport::Full,
                true,
                child_pixel_mouse,
                real_pixels,
                false,
            ),
            Some(1006)
        );
        assert_eq!(
            desired_outer_mouse(
                true,
                true,
                ScreenSupport::Full,
                true,
                child_pixel_mouse,
                real_pixels,
                true,
            ),
            Some(1016)
        );

        // Child asks for ?1016h while pixels == (0, 0): outer stays 1006 and cancels 1016.
        let mut b = Boundary::default();
        let mut outer = OuterMouse::new(true);
        let mut out = Vec::new();
        let mut sync = Vec::new();
        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1049h\x1b[?1002h\x1b[?1016h".to_vec(),
            &mut out,
            &mut sync,
        );
        let desired = desired_outer_mouse(
            true,
            true,
            ScreenSupport::Full,
            b.alternate,
            b.mouse,
            zero_pixels,
            true,
        );
        assert_eq!(desired, Some(1006));
        assert!(!outer.sync(
            desired,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(outer.is_active());
        assert_eq!(outer.encoding(), 1006);
        assert!(out.ends_with(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"));

        // Same-screen foreground change (Full -> Unsupported) with no child bytes:
        // disables 1003/1006/1016 and restores child's 1016 + 1002.
        out.clear();
        let desired = desired_outer_mouse(
            true,
            true,
            ScreenSupport::Unsupported,
            b.alternate,
            b.mouse,
            zero_pixels,
            true,
        );
        assert_eq!(desired, None);
        assert!(outer.sync(desired, b.mouse, false, true, &mut out));
        assert!(!outer.is_active());
        assert_eq!(
            out,
            b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1016h\x1b[?1002h"
        );

        // Subsequent child mouse changes while Unsupported are untouched.
        out.clear();
        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1002l\x1b[?1016l".to_vec(),
            &mut out,
            &mut sync,
        );
        assert!(!outer.sync(None, b.mouse, relay.mouse_changed, b.ready(), &mut out));
        assert_eq!(out, b"\x1b[?1002l\x1b[?1016l");

        // Returning to Supported regains outer mouse control.
        out.clear();
        assert!(!outer.sync(Some(1006), b.mouse, false, true, &mut out));
        assert!(outer.is_active());
        assert_eq!(
            out,
            b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"
        );

        // Mid-sequence split defers emitting sync bytes until boundary.ready() is true.
        out.clear();
        let relay = relay_modes(
            &mut b,
            &mut b"\x1b[?1049h\x1b[3".to_vec(),
            &mut out,
            &mut sync,
        );
        assert!(!b.ready());
        assert!(outer.sync(
            None,
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        ));
        assert!(!outer.is_active());
        assert_eq!(out, b"\x1b[?1049h\x1b[3");
        let relay = relay_modes(&mut b, &mut b"1m".to_vec(), &mut out, &mut sync);
        assert!(b.ready());
        assert!(!outer.sync(None, b.mouse, relay.mouse_changed, b.ready(), &mut out));
        assert_eq!(out, b"\x1b[?1049h\x1b[31m\x1b[?1003l\x1b[?1006l\x1b[?1016l");
    }

    #[test]
    fn resize_clears_after_split_output_and_before_new_text_on_each_screen() {
        let mut boundary = crate::boundary::Boundary::default();
        boundary.feed(b"primary\x1b[?1049halt\x1b[3");
        boundary.resized();
        let mut batch = b"1mnew alt\x1b[?1049lnew primary".to_vec();
        let mut out = Vec::new();
        let mut sync = Vec::new();
        relay_modes(&mut boundary, &mut batch, &mut out, &mut sync);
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
            relay_modes(&mut boundary, &mut Vec::new(), &mut out, &mut sync);
        }
        assert_eq!(out, CLEAR_VIEWPORT);
    }

    #[test]
    fn editing_and_scrolling_share_one_transaction() {
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"erase",
            false,
            b"\x1b[K\r\n",
            b"draw",
            false,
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
            render_batch(
                &mut out,
                b"erase",
                false,
                a,
                b"",
                false,
                SyncMode::Separate,
                &[],
            )
            .unwrap();
            render_batch(
                &mut out,
                b"",
                false,
                b,
                b"draw",
                false,
                SyncMode::Separate,
                &[],
            )
            .unwrap();
            let raw = [b"\x1b[?2026l".as_slice(), a, b, b"\x1b[?2026h"].concat();
            assert!(out.windows(raw.len()).any(|w| w == raw));
        }
    }

    #[test]
    fn wraps_raw_update_but_skips_empty_frame() {
        let mut out = Vec::new();
        write_update(&mut out, b"", false).unwrap();
        assert!(out.is_empty());
        write_update(&mut out, b"\x1bP\xff\x1b\\", false).unwrap();
        assert_eq!(out, b"\x1b[?2026h\x1b7\x1bP\xff\x1b\\\x1b8\x1b[?2026l");
    }

    #[test]
    fn origin_mode_uses_absolute_coordinates_for_overlay_and_restores_child_state() {
        let mut term = Screen::new(6, 20, (1, 1)).unwrap();
        // Child sets scroll region rows 3..5 and enables Origin Mode (?6h), then writes at relative (1,1) = row 3.
        term.feed(b"\x1b[3;5r\x1b[?6hA");
        assert_eq!(term.grid().cursor_position(), (2, 1));
        assert_eq!(term.grid().cell(2, 0).unwrap().contents(), "A");

        // Overlay draws at absolute row 1, col 1 inside origin_mode=true cursor_update.
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"",
            true,
            b"",
            b"\x1b[1;1HOVL",
            true,
            SyncMode::WrapAll,
            &[],
        )
        .unwrap();
        term.feed(&out);
        assert_eq!(term.grid().contents_between(0, 0, 0, 3), "OVL");
        assert_eq!(term.grid().cursor_position(), (2, 1));

        // Child still writes relative to Origin Mode; CUP 1;3 lands on row 3 (index 2), col 3 (index 2).
        term.feed(b"B\x1b[1;3HC");
        assert_eq!(term.grid().contents_between(2, 0, 2, 3), "ABC");
    }

    #[test]
    fn classifies_screen_support_levels() {
        let mut screen = Screen::new(4, 20, (1, 1)).unwrap();
        let mut boundary = Boundary::default();
        assert_eq!(
            screen_support(false, false, false, true),
            ScreenSupport::Primary
        );
        assert_eq!(
            screen_support(false, false, false, false),
            ScreenSupport::Primary
        );
        assert_eq!(
            screen_support(true, true, false, false),
            ScreenSupport::Full
        );
        assert_eq!(
            screen_support(true, false, false, true),
            ScreenSupport::Unsupported
        );
        assert_eq!(screen_support(true, false, true, true), ScreenSupport::Full);
        assert_eq!(
            screen_support(true, false, true, false),
            ScreenSupport::Partial
        );

        // Hiding the hardware cursor (?25l) keeps Full support while reporting cursor_visible=false.
        screen.feed(b"\x1b[?1049h\x1b[?25l");
        boundary.feed(b"\x1b[?1049h\x1b[?25l");
        assert!(!cursor_visible(Some(&screen), &boundary));
        assert!(!cursor_visible(None, &boundary));
        let lossless = lossless_restore(&boundary, Some(&screen));
        assert!(lossless);
        assert_eq!(
            screen_support(boundary.alternate, false, true, lossless),
            ScreenSupport::Full
        );

        // Disabling restore_text (screen=None) degrades alt-screen restoration to Partial.
        assert!(!lossless_restore(&boundary, None));
        assert_eq!(
            screen_support(boundary.alternate, false, true, false),
            ScreenSupport::Partial
        );

        // Restoring the hardware cursor (?25h) updates both shadow-screen and Boundary fallback.
        screen.feed(b"\x1b[?25h");
        boundary.feed(b"\x1b[?25h");
        assert!(cursor_visible(Some(&screen), &boundary));
        assert!(cursor_visible(None, &boundary));

        // Lossy SGR (4:3m) / OSC 8 triggers Partial with lossless_restore=false.
        boundary.feed(b"\x1b[4:3m");
        assert!(!lossless_restore(&boundary, Some(&screen)));
        assert_eq!(
            screen_support(boundary.alternate, false, true, false),
            ScreenSupport::Partial
        );
        boundary.feed(b"\x1b[2J");
        assert!(lossless_restore(&boundary, Some(&screen)));
        boundary.feed(b"\x1b]8;;https://example.com\x07");
        assert!(!lossless_restore(&boundary, Some(&screen)));
    }

    #[test]
    fn at_the_batch_cap_csi_prefixes_stay_with_their_final_byte() {
        for csi in [
            b"\x1b[?2026h".as_slice(),
            b"\x1b[?25;2026l",
            b"\x9b?2026;25l",
        ] {
            for cut in 1..csi.len() {
                let mut batch = vec![b'x'; BATCH_CAP - cut];
                batch.extend_from_slice(&csi[..cut]);
                let prefix = batch_prefix_len(&batch);
                assert_eq!(prefix, BATCH_CAP - cut);
                let mut tail = batch.split_off(prefix);
                tail.extend_from_slice(&csi[cut..]);
                assert_eq!(batch_prefix_len(&tail), csi.len());
                let mut b = Boundary::default();
                let mut resets = Vec::new();
                let mut forwarded = Vec::new();
                let relay = relay_modes(&mut b, &mut tail, &mut forwarded, &mut resets);
                assert!(!relay.split_sync_reset);
                assert_eq!(forwarded, csi);
                assert_eq!(b.synchronized(), csi.ends_with(b"h"));
                if csi.ends_with(b"l") {
                    assert_eq!(resets.len(), 1);
                    assert_eq!(resets[0].start, 0);
                    assert_eq!(resets[0].end, csi.len());
                }
            }
        }
        // The UTF-8 continuation 0x9b must not be mistaken for C1 CSI,
        // including when a cap splits the scalar itself.
        assert_eq!(batch_prefix_len(b"\xe4\xb8"), 0);
        assert_eq!(batch_prefix_len(b"\xc3\x9b?2026"), 7);
        assert_eq!(batch_prefix_len(b"\xe4\xb8\x9b?2026"), 8);
        let unterminated = [b"\x1b[".as_slice(), &[b'0'; 512]].concat();
        assert_eq!(batch_prefix_len(&unterminated), unterminated.len());
    }

    #[test]
    fn a_full_synchronized_batch_does_not_present_until_the_repair() {
        let mut boundary = Boundary::default();
        let mut wire = Vec::new();
        let mut resets = Vec::new();
        let mut batch = b"\x1b[?2026hA\x1b[?25;2026l\x1b[?2026h".to_vec();
        batch.resize(BATCH_CAP, b'x');
        let mut forwarded = Vec::new();
        relay_modes(&mut boundary, &mut batch, &mut forwarded, &mut resets);
        assert!(boundary.synchronized());
        render_batch(
            &mut wire,
            b"erase",
            false,
            &forwarded,
            &[],
            false,
            SyncMode::KeepOpen,
            &resets,
        )
        .unwrap();
        assert!(wire.starts_with(b"\x1b[?2026h\x1b7erase\x1b8\x1b[?2026hA\x1b[?25l"));
        assert!(!wire.windows(8).any(|s| s == b"\x1b[?2026l"));

        let reset = b"\x1b[?2026l";
        let mut batch = vec![b'y'; BATCH_CAP - reset.len()];
        batch.extend_from_slice(reset);
        forwarded.clear();
        relay_modes(&mut boundary, &mut batch, &mut forwarded, &mut resets);
        assert!(boundary.can_draw());
        assert!(should_draw(
            false,
            boundary.can_draw(),
            false,
            batch.len(),
            BATCH_CAP,
            true,
            true,
            false,
            !resets.is_empty(),
            false,
            false,
            true,
            true,
            false
        ));
        render_batch(
            &mut wire,
            &[],
            false,
            &forwarded,
            b"panel",
            false,
            SyncMode::ContinueOpen,
            &resets,
        )
        .unwrap();
        assert!(wire.ends_with(b"y\x1b7panel\x1b8\x1b[?2026l"));
        assert_eq!(wire.windows(reset.len()).filter(|s| *s == reset).count(), 1);
    }

    #[test]
    fn defers_child_sync_end_until_after_overlay_draw_in_single_and_split_batches() {
        // Single-batch synchronized Vim redraw with a compound ?25;2026l reset.
        let mut b = crate::boundary::Boundary::default();
        b.feed(b"\x1b[?1049h");
        let mut forwarded = Vec::new();
        let mut sync = Vec::new();
        let mut batch = b"\x1b[?2026h\x1b[2Jvim\x1b[?25;2026l".to_vec();
        let relay = relay_modes(&mut b, &mut batch, &mut forwarded, &mut sync);
        assert!(!relay.split_sync_reset);
        assert!(b.placement_disturbed);
        assert!(!b.graphics_deleted);
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"",
            false,
            &forwarded,
            b"PET",
            false,
            SyncMode::WrapAll,
            &sync,
        )
        .unwrap();
        assert_eq!(
            out,
            b"\x1b[?2026h\x1b[?2026h\x1b[2Jvim\x1b[?25l\x1b7PET\x1b8\x1b[?2026l"
        );

        // Multi-batch synchronized Vim redraw: batch 1 opens ?2026h, batch 2 closes it.
        forwarded.clear();
        let mut part1 = b"\x1b[?2026h\x1b[2Jhalf1".to_vec();
        relay_modes(&mut b, &mut part1, &mut forwarded, &mut sync);
        assert!(b.synchronized());
        assert!(b.placement_disturbed);
        let mut wire = Vec::new();
        render_batch(
            &mut wire,
            b"",
            false,
            &forwarded,
            b"",
            false,
            SyncMode::Separate,
            &sync,
        )
        .unwrap();

        forwarded.clear();
        let mut part2 = b"half2\x1b[?2026l".to_vec();
        let relay2 = relay_modes(&mut b, &mut part2, &mut forwarded, &mut sync);
        assert!(!b.synchronized());
        assert!(!relay2.split_sync_reset);
        render_batch(
            &mut wire,
            b"",
            false,
            &forwarded,
            b"PET",
            false,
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
        let mut outer = OuterMouse::new(true);
        let mut forwarded = Vec::new();
        let mut sync = Vec::new();
        let mut batch = b"body\x1b[?1000;2026l".to_vec();
        let relay = relay_modes(&mut b, &mut batch, &mut forwarded, &mut sync);
        assert!(!relay.split_sync_reset);
        assert!(relay.mouse_changed);
        let mut out = Vec::new();
        render_batch(
            &mut out,
            b"",
            false,
            &forwarded,
            b"PET",
            false,
            SyncMode::ContinueOpen,
            &sync,
        )
        .unwrap();
        outer.sync(
            Some(1006),
            b.mouse,
            relay.mouse_changed || b.screen_selected,
            b.ready(),
            &mut out,
        );
        assert_eq!(
            out,
            b"body\x1b[?1000l\x1b7PET\x1b8\x1b[?2026l\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1003h"
        );
    }

    #[test]
    fn session_run_rejects_invalid_env_before_touching_terminal() {
        struct Noop;
        impl Overlay for Noop {
            fn draw(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) -> io::Result<()> {
                Ok(())
            }
            fn hide(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) {}
        }

        let base = Session::new().command(["/bin/sh", "-c", "true"]);
        for invalid in [
            base.clone().env("", "1"),
            base.clone().env("BAD=KEY", "1"),
            base.clone().env("BAD\0KEY", "1"),
            base.clone().env("OK", "BAD\0VAL"),
            base.clone().env_remove(""),
            base.clone().env_remove("BAD=KEY"),
            base.clone().env_remove("BAD\0KEY"),
            base.clone().envs([("OK", "1"), ("ALSO=BAD", "2")]),
        ] {
            let err = invalid.run(Noop).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn external_woken_respects_draw_guards_and_triggers_when_safe() {
        // Idle supported primary screen allows immediate external wake draw.
        assert!(can_wake_draw(false, true, false, true, true, true));
        assert!(should_draw(
            false, true, false, 0, 64, true, true, false, false, true, true, false, false, false
        ));

        // Non-empty batch, open escape/sync (!can_draw), history browsing,
        // Unsupported screen, or prioritize_child with pending input defer wake draws.
        assert!(!can_wake_draw(false, false, false, true, true, true));
        assert!(!can_wake_draw(false, true, false, true, false, true));
        assert!(!can_wake_draw(true, true, false, true, true, true));
        assert!(!can_wake_draw(false, true, false, true, true, false));
        assert!(!can_wake_draw(false, true, true, false, true, true));

        // Screen switch defers draw so external_woken stays set for the next iteration.
        assert!(!should_draw(
            false, true, false, 10, 64, true, true, true, false, false, true, false, false, false
        ));
        // prioritize_child defers draw while a child output batch is being forwarded.
        assert!(!should_draw(
            false, true, true, 10, 64, true, true, false, false, false, true, false, false, false
        ));
        // Kitty alternate screen draws on non-full batch when external_woken is set.
        assert!(should_draw(
            false, true, false, 10, 64, true, true, false, false, false, true, true, false, false
        ));
        // Without external_woken/tick/alt_repaint_pending, Kitty alt screen skips non-empty batch draw.
        assert!(!should_draw(
            false, true, false, 10, 64, true, true, false, false, false, false, true, false, false
        ));
    }

    #[test]
    fn input_dispatch_routes_flushed_esc_paste_replies_and_bypasses_unsupported_and_history() {
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

        struct GreedyOverlay {
            consume_all: bool,
            consume_paste: bool,
            seen: Vec<(Vec<u8>, Option<crossterm::event::KeyEvent>, bool)>,
        }

        impl Overlay for GreedyOverlay {
            fn draw(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) -> io::Result<()> {
                Ok(())
            }
            fn hide(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) {}
            fn intercept_input(
                &mut self,
                input: crate::InputChunk<'_>,
                cx: &InputContext<'_>,
                forward: &mut Vec<u8>,
            ) {
                self.seen.push((input.raw.to_vec(), input.key, cx.in_paste));
                if cx.in_paste {
                    if !self.consume_paste {
                        forward.extend_from_slice(input.raw);
                    }
                    return;
                }
                if !self.consume_all {
                    forward.extend_from_slice(input.raw);
                }
            }
        }

        let base_info = |support: ScreenSupport| InputDispatch {
            alternate: false,
            support,
            foreground: Some("codex"),
            bypass_intercept: false,
            cols: 80,
            rows: 24,
            pixels: CellPixels {
                width: 0,
                height: 0,
            },
            mouse_encoding: 1006,
            share_mouse: true,
            child_mouse: MouseModes::default(),
            can_history_scroll: true,
        };

        let mut decoder = InputDecoder::default();
        let mut paste = PasteForwarder::default();
        let mut buttons = Buttons::default();
        let mut history = None;
        let mut intercept_buf = Vec::new();
        let mut pending = VecDeque::new();
        let mut input_consumed = false;
        let mut overlay = GreedyOverlay {
            consume_all: true,
            consume_paste: false,
            seen: Vec::new(),
        };

        // 1. Lone ESC flushes through `intercept_input` (NOT straight to `pending`).
        let info = base_info(ScreenSupport::Primary);
        decoder.feed(b"\x1b", false, |ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(decoder.has_pending());
        assert!(pending.is_empty());
        assert!(overlay.seen.is_empty());

        decoder.flush(|ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(pending.is_empty(), "ESC must not leak to pending");
        assert!(input_consumed);
        assert_eq!(overlay.seen.len(), 1);
        assert_eq!(overlay.seen[0].0, b"\x1b");
        assert_eq!(
            overlay.seen[0].1,
            Some(crossterm::event::KeyEvent::new_with_kind(
                KeyCode::Esc,
                KeyModifiers::NONE,
                KeyEventKind::Press
            ))
        );

        // 2. While greedy overlay swallows all keys, terminal replies & focus reports still reach pending.
        overlay.seen.clear();
        let replies = b"\x1b[?62;4c\x1b[?2026;2$y\x1b]11;rgb:1e1e/1e1e/2e2e\x07\x1b[O\x1b[10;20R";
        decoder.feed(replies, false, |ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(overlay.seen.is_empty());
        assert_eq!(pending.make_contiguous(), replies);
        pending.clear();

        // 3. Single-read paste: forwarding paste keeps \x1b[200~..\x1b[201~ intact;
        //    consuming paste suppresses even empty \x1b[200~\x1b[201~ from leaking.
        overlay.consume_all = false;
        overlay.consume_paste = false;
        decoder.feed(b"a\x1b[200~\x1be\x1b[201~b", false, |ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert_eq!(pending.make_contiguous(), b"a\x1b[200~\x1be\x1b[201~b");
        assert_eq!(
            overlay
                .seen
                .iter()
                .map(|(raw, _, in_paste)| (raw.as_slice(), *in_paste))
                .collect::<Vec<_>>(),
            vec![
                (b"a".as_slice(), false),
                (b"\x1be".as_slice(), true),
                (b"b".as_slice(), false),
            ]
        );
        pending.clear();
        overlay.seen.clear();

        overlay.consume_all = true;
        overlay.consume_paste = true;
        decoder.feed(b"\x1b[200~secret\x1b[201~", false, |ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(
            pending.is_empty(),
            "consumed paste must not leak delimiters"
        );

        // 4. Unsupported screen and History browsing bypass `intercept_input`.
        overlay.seen.clear();
        let unsupported = base_info(ScreenSupport::Unsupported);
        decoder.feed(b"z", false, |ev| {
            dispatch_decoded_input(
                ev,
                &unsupported,
                &mut overlay,
                &mut buttons,
                &mut history,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(overlay.seen.is_empty());
        assert_eq!(pending.make_contiguous(), b"z");
        pending.clear();

        let mut hist = History::new(4, 20, false);
        for i in 0..10 {
            hist.as_mut()
                .unwrap()
                .feed(format!("line-{i}\r\n").as_bytes());
        }
        hist.as_mut().unwrap().scroll(-1);
        assert!(hist.as_ref().unwrap().browsing());
        decoder.feed(b"q", false, |ev| {
            dispatch_decoded_input(
                ev,
                &info,
                &mut overlay,
                &mut buttons,
                &mut hist,
                &mut paste,
                &mut intercept_buf,
                &mut pending,
                &mut input_consumed,
            );
        });
        assert!(overlay.seen.is_empty());
        assert_eq!(pending.make_contiguous(), b"q");
    }
}
