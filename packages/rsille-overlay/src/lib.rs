//! Draw over a live shell instead of replacing it.
//!
//! An overlay session runs the user's shell (or any program) in a PTY and
//! relays its output to the real terminal unchanged. Between output batches,
//! at points where no escape sequence, image upload or synchronized update is
//! open, the session asks an [`Overlay`] to draw. Before the next output that
//! could move or overwrite those cells, it asks the overlay to hide again.
//!
//! The session takes care of the parts that are easy to get wrong:
//!
//! - finding safe redraw points in the child's byte stream, even when a
//!   sequence is split across reads;
//! - keeping a shadow copy of the child's screen so text covered by the
//!   overlay can be put back ([`Context::erase`]), including on allowlisted
//!   alternate screens ([`Session::alt_screen_text`]);
//! - tracking the PTY's foreground command across primary and alternate screens
//!   ([`Context::foreground`]) and hiding automatically on unlisted fullscreen
//!   programs;
//! - sharing the mouse with the child across supported screens
//!   ([`MouseSharing`]): presses claimed by [`Overlay::hit`] and scroll events
//!   claimed by [`Overlay::captures_scroll`] stay with the overlay, while
//!   everything else is re-encoded in the mode the child asked for;
//! - tokenizing and decoding keyboard input across Unix VT, Kitty `CSI u`,
//!   `modifyOtherKeys`, and Windows ConPTY Win32 Input Mode for
//!   [`Overlay::intercept_input`] while passing terminal query replies through;
//! - waking idle sessions immediately from background threads ([`SessionWaker`])
//!   and injecting child environment variables safely ([`Session::env`]);
//! - reporting what the shell is doing ([`ShellEvent`]) for bash, fish and zsh;
//! - restoring the terminal on exit, including after errors.
//!
//! Use [`WidgetOverlay`] to float a regular rsille-tui application (buttons,
//! labels, progress bars…) over the shell, or implement [`Overlay`] directly
//! for full control over the bytes, including Kitty or Sixel images.
//!
//! ```no_run
//! use rsille_overlay::{Anchor, Session, WidgetOverlay};
//! use rsille_tui::prelude::*;
//!
//! let app = App::new(0u32)
//!     .update(|count: &mut u32, (): (), _ctx| *count += 1)
//!     .view(|count| button(format!("clicked {count}")).on_click(|| ()))
//!     .build();
//! let mut overlay = WidgetOverlay::new(app, (16, 1)).anchor(Anchor::TopRight);
//! Session::new().mouse(true).run(&mut overlay)?;
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Sessions use Unix PTYs or Windows ConPTY. On other platforms [`Session::run`] returns
//! [`std::io::ErrorKind::Unsupported`].

pub mod boundary;
mod env;
mod foreground;
mod input;
pub(crate) mod mouse;
pub mod screen;
#[cfg(any(unix, windows))]
mod session;
#[cfg(unix)]
mod shell;
mod stack;
#[cfg(any(unix, windows))]
mod sys;
mod waker;
mod widgets;

pub use crossterm;
pub use input::{InputChunk, InputContext};
pub use mouse::MouseKind;
pub use rsille_render::raster_output::{CellPixels, InlineRasterSession, RasterBackend};
pub use screen::{Hyperlink, Screen};
pub use stack::Stack;
pub use vt100;
pub use waker::SessionWaker;
pub use widgets::{Anchor, WidgetOverlay, WidgetScreenPolicy};

use rsille_render::area::Area;
use std::{
    ffi::OsString,
    io,
    time::{Duration, Instant},
};

/// How the overlay can draw on this terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Graphics {
    /// Only character cells. Overlays hide on the alternate screen unless
    /// enabled with [`Session::alt_screen_text`].
    Text,
    /// Kitty image placements float above the text grid, so they never cover
    /// the child's characters and can stay visible on the alternate screen.
    Kitty,
    /// Sixel images are written into the grid like text and hide on the
    /// alternate screen unless enabled with [`Session::alt_screen_text`].
    Sixel,
}

/// How well the current screen supports overlay drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenSupport {
    /// The child's normal primary screen.
    Primary,
    /// An alternate screen with full overlay support: Kitty graphics, or an
    /// allowed text/Sixel alternate screen whose shadow-screen restoration is
    /// lossless ([`Context::lossless_restore`] is `true`). A hidden hardware
    /// cursor alone does not demote `Full` to `Partial`; check
    /// [`Context::cursor_visible`].
    Full,
    /// An allowed text/Sixel alternate screen where shadow-screen restoration
    /// may be lossy ([`Context::lossless_restore`] is `false`), such as when
    /// text restoration is disabled or the screen emitted OSC 8 hyperlinks,
    /// unsupported extended SGR attributes, or child Kitty graphics.
    Partial,
    /// An alternate screen where this session does not draw. The session hides
    /// the overlay automatically and skips [`Overlay::draw`] and
    /// [`Overlay::wake_at`].
    Unsupported,
}

impl ScreenSupport {
    /// Whether the session may draw on this screen.
    pub fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

/// Policy for drawing text or Sixel overlays on the child's alternate screen.
///
/// Independent Kitty graphics float above the grid. Enable
/// [`Session::kitty_text_overlay`] to apply this policy to mixed overlays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AltScreenText {
    /// Never draw text or Sixel overlays on the child's alternate screen (default).
    #[default]
    Disabled,
    /// Allow text or Sixel overlays on any alternate screen.
    Always,
    /// Allow text or Sixel overlays only while the PTY's foreground program
    /// matches one of these command names (case-insensitive basename, including
    /// script names under common interpreters such as `node` or `python3`).
    AllowList(Vec<String>),
}

impl AltScreenText {
    /// Whether a logical command from [`Context::foreground`] matches this
    /// policy. Useful when drawing both graphics and text in a Kitty session.
    pub fn allows_foreground(&self, command: Option<&str>) -> bool {
        match self {
            Self::Always => true,
            Self::Disabled => false,
            Self::AllowList(names) => command.is_some_and(|cmd| {
                foreground::matches_allowlist_name(cmd, &foreground::normalize_allowlist(names))
            }),
        }
    }

    /// Allow text or Sixel overlays only on alternate screens owned by one of `names`.
    pub fn allow<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::AllowList(names.into_iter().map(Into::into).collect())
    }
}

/// Policy for sharing the terminal mouse between the overlay and the child.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseSharing {
    /// Legacy 0.1 behavior: only Kitty graphics sessions share the mouse; text
    /// and Sixel sessions yield native mouse control whenever the child enables
    /// mouse tracking or switches to the alternate screen.
    KittyOnly,
    /// Share the mouse on every screen where the overlay may draw (default):
    /// [`ScreenSupport::Primary`] and any allowed alternate screen. Presses
    /// claimed by [`Overlay::hit`] and scroll events claimed by
    /// [`Overlay::captures_scroll`] go to the overlay, while unclaimed events
    /// are re-encoded and forwarded in the child's own mouse mode. Switching
    /// to an [`ScreenSupport::Unsupported`] alternate screen automatically
    /// hands native mouse control back to the child.
    #[default]
    SupportedScreens,
}

/// The interactive shell that reports [`ShellEvent`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Fish,
    Zsh,
}

/// What the interactive shell is doing. bash, fish and zsh report events.
///
/// bash reports the line from its history, so lines history skips (for
/// example with `HISTCONTROL=ignorespace`) arrive as the previous entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellEvent<'a> {
    /// The shell is about to show a new prompt (also after Ctrl+C at the prompt).
    Prompt,
    /// The command line being edited changed (zsh only). The line is cut
    /// after 4097 characters.
    Edit(&'a str),
    /// A command line is about to run. The line is cut after 4097 characters.
    Exec(&'a str),
    /// The command started by the last [`ShellEvent::Exec`] finished with this
    /// status. 127 usually means "command not found", 130 an interrupt.
    Done(i32),
    /// A running command is reading a line through the shell (fish `read`).
    Read,
}

/// Facts about the session, available once before the child starts.
#[derive(Debug, Clone, Copy)]
pub struct Attach {
    /// The session clock's origin. [`Context::now`] is measured from it.
    pub epoch: Instant,
    pub graphics: Graphics,
    /// Physical cell size. Zero when the terminal does not report it.
    pub cell: CellPixels,
    pub cols: u16,
    pub rows: u16,
    /// The shell reporting [`ShellEvent`]s, if any.
    pub shell: Option<Shell>,
}

/// The terminal state while drawing, hiding or reading output.
#[non_exhaustive]
pub struct Context<'a> {
    pub now: Instant,
    pub epoch: Instant,
    pub cols: u16,
    pub rows: u16,
    /// Physical cell size. Zero when the terminal does not report it.
    pub cell: CellPixels,
    pub graphics: Graphics,
    /// The child is showing its alternate screen (a fullscreen program).
    pub alternate: bool,
    /// How well the current screen supports overlay drawing.
    pub support: ScreenSupport,
    /// Current PTY foreground logical command name (lowercase basename with
    /// common wrappers/runtimes such as `env`, `node`, `python`, `npx`, `uv`
    /// unwrapped), e.g. `"codex"`, `"pi"`, `"pi-coding-agent"`, `"claude"`,
    /// `"nvim"`, or `None` when it cannot be determined.
    pub foreground: Option<&'a str>,
    /// Whether the child's hardware cursor is currently visible (from the
    /// shadow screen, falling back to [`boundary::Boundary`]'s `?25h`/`?25l`
    /// tracking when text restoration is disabled). When `false` (for example
    /// in Pi or Claude Code), cursor-following effects should use a software
    /// cursor.
    pub cursor_visible: bool,
    /// Whether shadow-screen restoration for [`Context::erase`] is lossless on
    /// the current screen (`false` when [`Session::restore_text`] is disabled,
    /// the grid is too large, or this screen emitted OSC 8 hyperlinks,
    /// unsupported extended SGR, or child Kitty graphics).
    ///
    /// Each buffer keeps its own warning until cleared. Ordinary OSC 8 links
    /// are restored on a best-effort basis with bounded storage. Use this
    /// flag on the primary screen too, where `support` remains `Primary`.
    pub lossless_restore: bool,
    /// A copy of the child's visible text, or `None` when restoration is
    /// disabled or the grid is too large. An overlay that keeps its own
    /// handle may move it out temporarily but must put it back.
    pub screen: &'a mut Option<Screen>,
    // Only populated for a pre-output hide when simple absolute writes
    // can be checked for overlap. Other hides are unconditional.
    pub(crate) pending_output: Option<&'a [u8]>,
}

impl<'a> Context<'a> {
    /// Construct a primary-screen text context for tests or off-session previews.
    ///
    /// Public fields may be customized after construction.
    pub fn new(now: Instant, cols: u16, rows: u16, screen: &'a mut Option<Screen>) -> Self {
        let cursor_visible = screen.as_ref().is_none_or(|s| !s.grid().hide_cursor());
        let lossless_restore = screen.is_some();
        Self {
            now,
            epoch: now,
            cols,
            rows,
            cell: CellPixels {
                width: 0,
                height: 0,
            },
            graphics: Graphics::Text,
            alternate: false,
            support: ScreenSupport::Primary,
            foreground: None,
            cursor_visible,
            lossless_restore,
            screen,
            pending_output: None,
        }
    }

    /// Time since the session started.
    pub fn elapsed(&self) -> Duration {
        self.now.saturating_duration_since(self.epoch)
    }

    /// Clear `area` (zero-based cells) and put back the child's text under it.
    /// Cells outside the viewport are ignored.
    pub fn erase(&self, area: Area, out: &mut Vec<u8>) {
        screen::erase_area(area, self.cols, self.rows, self.screen.as_ref(), out);
    }

    /// During [`Overlay::hide`], whether the pending child output could
    /// disturb this rectangle. Returns true for unconditional hides or
    /// whenever the session cannot prove that the writes are disjoint.
    pub fn may_overwrite(&self, area: Area) -> bool {
        self.pending_output
            .is_none_or(|bytes| !widgets::misses_widget(bytes, area, self.cols, self.rows))
    }

    /// During [`Overlay::hide`], whether a same-screen output batch is
    /// about to run at a safe drawing boundary. A mixed overlay can keep
    /// independent Kitty data resident and repair disturbed placements
    /// in [`Overlay::draw`]. False for teardown, history or screen changes.
    pub fn can_retain_graphics(&self) -> bool {
        self.graphics == Graphics::Kitty && self.pending_output.is_some()
    }
}

/// A pointer event in one-based terminal cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    pub kind: MouseKind,
    pub col: u16,
    pub row: u16,
    /// One-based pixel position when the terminal reports pixels (Kitty sessions).
    pub pixel: Option<(u16, u16)>,
    /// The raw SGR button code, including modifier, motion and wheel bits.
    pub button: u16,
}

impl Pointer {
    /// Motion with no button held.
    pub fn is_hover(&self) -> bool {
        self.kind == MouseKind::Motion && self.button & 3 == 3
    }

    /// `Some(-1)` for wheel up, `Some(1)` for wheel down.
    pub fn scroll(&self) -> Option<i8> {
        match self.button & !(4 | 8 | 16) {
            64 => Some(-1),
            65 => Some(1),
            _ => None,
        }
    }

    /// `Some(-1)` for wheel left, `Some(1)` for wheel right.
    pub fn horizontal_scroll(&self) -> Option<i8> {
        match self.button & !(4 | 8 | 16) {
            66 => Some(-1),
            67 => Some(1),
            _ => None,
        }
    }

    /// Whether this report is a vertical or horizontal scroll wheel event.
    pub fn is_scroll(&self) -> bool {
        self.scroll().is_some() || self.horizontal_scroll().is_some()
    }
}

/// Something drawn over the child's output.
///
/// All byte output goes to `out`, which the session writes inside a
/// synchronized update with the cursor saved and restored. Use absolute cursor
/// positioning (`ESC [ row ; col H`) and reset any SGR state you change.
///
/// The session calls [`Overlay::hide`] before child output that could
/// disturb what was drawn, then [`Overlay::draw`] again once the output is
/// complete. Text overlays must therefore repaint on every `draw` after a
/// `hide`. Kitty placements survive output and only need hiding when they move.
pub trait Overlay {
    /// Called once before the child starts.
    fn attach(&mut self, _attach: &Attach) -> io::Result<()> {
        Ok(())
    }

    /// Bytes that remove everything this overlay could have put on screen
    /// (for example Kitty image deletions). Written when the session ends,
    /// even after an error. Called right after [`Overlay::attach`].
    fn cleanup(&self, _out: &mut Vec<u8>) {}

    /// Draw the current frame. Called at least ten times a second while the
    /// overlay is visible, and at the times returned by [`Overlay::wake_at`].
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()>;

    /// Remove everything drawn so far while its coordinates are still valid.
    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>);

    /// Cancel a partial Kitty upload before a conflicting child sequence.
    /// Used with [`Session::prioritize_child_io`]. Keep completed images resident.
    fn interrupt_upload(&mut self, _out: &mut Vec<u8>) {}

    /// What was drawn may be gone (the child scrolled, cleared the screen or
    /// deleted graphics). Repaint fully on the next draw.
    fn invalidate(&mut self) {}

    /// What was drawn on screen may have moved or been cleared (for example by
    /// scrolling or `ED 2`), while resident graphics data (such as uploaded
    /// Kitty images) is still intact.
    ///
    /// Overlays that can cheaply re-place existing images may override this to
    /// avoid re-uploading pixel data. The default delegates to [`Self::invalidate`].
    fn invalidate_placements(&mut self) {
        self.invalidate();
    }

    /// Restore disturbed images after child output in the same synchronized
    /// update. Used with [`Session::prioritize_child_io`]. Keep this output bounded
    /// so a full-resolution upload cannot delay the child.
    fn restore_placements(&mut self, _out: &mut Vec<u8>) -> io::Result<()> {
        Ok(())
    }

    /// When the overlay next wants to draw, if before the next 100 ms tick.
    fn wake_at(&mut self, _now: Instant) -> Option<Instant> {
        None
    }

    /// Whether a press at this pointer position belongs to the overlay. A
    /// claimed button keeps going to the overlay until it is released.
    /// Scroll wheel ownership is controlled separately by
    /// [`Self::captures_scroll`].
    fn hit(&self, _pointer: &Pointer) -> bool {
        false
    }

    /// Whether a scroll wheel event (vertical or horizontal) at this pointer
    /// position belongs to the overlay (default `false`, leaving scrollback
    /// history and child scroll undisturbed).
    ///
    /// Implementations should check `pointer`'s coordinates (for example via
    /// [`Self::hit`]), because sessions and [`Stack`] query this directly for
    /// wheel events.
    fn captures_scroll(&self, _pointer: &Pointer) -> bool {
        false
    }

    /// The main screen rectangle currently occupied by this overlay (zero-based
    /// cells), if any. Higher-level orchestrators can use this for layout
    /// avoidance or clipping.
    fn bounds(&self) -> Option<Area> {
        None
    }

    /// A pointer event for the overlay: claimed presses with their drags and
    /// releases, and hover motion anywhere (also forwarded to the child).
    fn pointer(&mut self, _pointer: Pointer) {}

    /// A press, release or scroll that went to the child instead. Useful to
    /// dismiss menus when the user clicks elsewhere.
    fn pointer_passed(&mut self, _pointer: Pointer) {}

    /// The child took over the mouse or switched screens. Drop drags and grabs.
    fn pointer_reset(&mut self) {}

    /// Discard an entire bracketed paste, including its delimiters, without
    /// passing the contents to the overlay or child. Checked once at the
    /// start of the paste while input interception is enabled. This lets a
    /// read-only overlay retain ownership even if focus changes mid-paste.
    fn discard_paste(&self) -> bool {
        false
    }

    /// Intercept and filter a single tokenized input unit before it is written
    /// to the child. Append bytes that should continue to the child to
    /// `forward`; appending nothing consumes the unit.
    ///
    /// Bypassed on [`ScreenSupport::Unsupported`] screens, in scrollback history,
    /// or when a saved cursor or stalled update prevents drawing. Terminal
    /// replies, focus reports and claimed mouse events skip this hook.
    /// The default forwards `input.raw` unchanged.
    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        _cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        forward.extend_from_slice(input.raw);
    }

    /// Called when the current screen becomes [`ScreenSupport::Unsupported`] or
    /// the session resets keyboard focus (for example on entering scrollback
    /// or when drawing is blocked), so overlays can release temporary focus.
    fn focus_reset(&mut self) {}

    /// Input bytes just delivered to the child (keys, paste, unclaimed mouse).
    fn input(&mut self, _bytes: &[u8]) {}

    /// Optional editing keys produced by this draw. The session drops them if
    /// user input is already queued, so they cannot follow a pending Return.
    fn take_edit_keys(&mut self) -> Option<Vec<u8>> {
        None
    }

    /// A batch of child output, after it reached the terminal and the screen copy.
    fn output(&mut self, _bytes: &[u8], _cx: &mut Context<'_>) {}

    /// The child rang the terminal bell.
    fn bell(&mut self) {}

    /// The interactive shell reported an event.
    fn shell(&mut self, _event: ShellEvent<'_>) {}

    /// Working directory reported by an interactive shell hook just before
    /// a prompt or command. Opt in with [`Session::report_shell_cwd`].
    /// This is a hint from the child. Validate it before accessing files.
    fn shell_cwd(&mut self, _directory: &std::path::Path) {}

    /// The terminal changed size. A full redraw follows.
    fn resized(&mut self, _cols: u16, _rows: u16) {}
}

impl<O: Overlay + ?Sized> Overlay for &mut O {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        (**self).attach(attach)
    }
    fn cleanup(&self, out: &mut Vec<u8>) {
        (**self).cleanup(out)
    }
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        (**self).draw(cx, out)
    }
    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        (**self).hide(cx, out)
    }
    fn interrupt_upload(&mut self, out: &mut Vec<u8>) {
        (**self).interrupt_upload(out)
    }
    fn invalidate(&mut self) {
        (**self).invalidate()
    }
    fn invalidate_placements(&mut self) {
        (**self).invalidate_placements()
    }
    fn restore_placements(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        (**self).restore_placements(out)
    }
    fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        (**self).wake_at(now)
    }
    fn hit(&self, pointer: &Pointer) -> bool {
        (**self).hit(pointer)
    }
    fn captures_scroll(&self, pointer: &Pointer) -> bool {
        (**self).captures_scroll(pointer)
    }
    fn bounds(&self) -> Option<Area> {
        (**self).bounds()
    }
    fn pointer(&mut self, pointer: Pointer) {
        (**self).pointer(pointer)
    }
    fn pointer_passed(&mut self, pointer: Pointer) {
        (**self).pointer_passed(pointer)
    }
    fn pointer_reset(&mut self) {
        (**self).pointer_reset()
    }
    fn discard_paste(&self) -> bool {
        (**self).discard_paste()
    }
    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        (**self).intercept_input(input, cx, forward)
    }
    fn focus_reset(&mut self) {
        (**self).focus_reset()
    }
    fn input(&mut self, bytes: &[u8]) {
        (**self).input(bytes)
    }
    fn take_edit_keys(&mut self) -> Option<Vec<u8>> {
        (**self).take_edit_keys()
    }
    fn output(&mut self, bytes: &[u8], cx: &mut Context<'_>) {
        (**self).output(bytes, cx)
    }
    fn bell(&mut self) {
        (**self).bell()
    }
    fn shell(&mut self, event: ShellEvent<'_>) {
        (**self).shell(event)
    }
    fn shell_cwd(&mut self, directory: &std::path::Path) {
        (**self).shell_cwd(directory)
    }
    fn resized(&mut self, cols: u16, rows: u16) {
        (**self).resized(cols, rows)
    }
}

/// A PTY session that runs a program under an [`Overlay`].
#[derive(Debug, Clone)]
pub struct Session {
    pub(crate) command: Vec<OsString>,
    pub(crate) env: Vec<env::EnvOp>,
    pub(crate) backend: Option<RasterBackend>,
    pub(crate) raster: Option<InlineRasterSession>,
    pub(crate) alt_screen: bool,
    pub(crate) alt_screen_text: AltScreenText,
    pub(crate) restore_text: bool,
    pub(crate) prioritize_child_io: bool,
    pub(crate) kitty_text_overlay: bool,
    pub(crate) mouse: bool,
    pub(crate) mouse_sharing: MouseSharing,
    pub(crate) shell_events: bool,
    pub(crate) report_cwd: bool,
    pub(crate) mark_output: bool,
    pub(crate) prompt_bottom_margin: u16,
    pub(crate) detach_key: Option<u8>,
    pub(crate) name: String,
    pub(crate) waker: Option<SessionWaker>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// Run the interactive shell (`$SHELL` or `/bin/sh` on Unix, `%COMSPEC%` or `cmd.exe` on Windows), with text-only graphics and shell events.
    pub fn new() -> Self {
        Self {
            command: Vec::new(),
            env: Vec::new(),
            backend: None,
            raster: None,
            alt_screen: false,
            alt_screen_text: AltScreenText::Disabled,
            restore_text: true,
            prioritize_child_io: false,
            kitty_text_overlay: false,
            mouse: false,
            mouse_sharing: MouseSharing::SupportedScreens,
            shell_events: true,
            report_cwd: false,
            mark_output: false,
            prompt_bottom_margin: 0,
            detach_key: Some(input::DEFAULT_DETACH_KEY),
            name: "rsille-overlay".into(),
            waker: None,
        }
    }

    /// Run this program and arguments (looked up in `PATH`) instead of a shell.
    /// [`Session::run`] then returns its exit status. Shell events are not reported.
    pub fn command<I, S>(mut self, command: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.command = command.into_iter().map(Into::into).collect();
        self
    }

    /// Insert or update an environment variable for the child process.
    ///
    /// Keys that are empty or contain `=` or NUL, or values containing NUL,
    /// cause [`Session::run`] to fail with [`io::ErrorKind::InvalidInput`].
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push(env::EnvOp::Set(key.into(), value.into()));
        self
    }

    /// Remove an environment variable from the child process's inherited
    /// environment.
    ///
    /// Keys that are empty or contain `=` or NUL cause [`Session::run`] to fail
    /// with [`io::ErrorKind::InvalidInput`].
    pub fn env_remove(mut self, key: impl Into<OsString>) -> Self {
        self.env.push(env::EnvOp::Remove(key.into()));
        self
    }

    /// Insert or update multiple environment variables for the child process.
    ///
    /// Keys that are empty or contain `=` or NUL, or values containing NUL,
    /// cause [`Session::run`] to fail with [`io::ErrorKind::InvalidInput`].
    pub fn envs<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.env.extend(
            vars.into_iter()
                .map(|(key, value)| env::EnvOp::Set(key.into(), value.into())),
        );
        self
    }

    /// Negotiate Kitty or Sixel graphics at startup. Fails if the terminal
    /// supports neither of the requested protocols.
    pub fn graphics(mut self, backend: RasterBackend) -> Self {
        self.backend = Some(backend);
        self
    }

    /// Use graphics negotiated earlier, for example to prepare images first.
    pub fn raster_session(mut self, session: InlineRasterSession) -> Self {
        self.raster = Some(session);
        self
    }

    /// Run on the terminal's alternate screen and leave the scrollback untouched.
    pub fn alt_screen(mut self, enabled: bool) -> Self {
        self.alt_screen = enabled;
        self
    }

    /// Control whether text or Sixel overlays may draw on the child's alternate
    /// screen (default [`AltScreenText::Disabled`]).
    ///
    /// With [`AltScreenText::AllowList`], the session inspects the PTY's
    /// foreground program and automatically hides the overlay whenever an
    /// unlisted program (such as `nvim` or `less`) owns the alternate screen.
    pub fn alt_screen_text(mut self, policy: AltScreenText) -> Self {
        self.alt_screen_text = policy;
        self
    }

    /// Keep a copy of the child's text to restore what the overlay covered
    /// (default on). Without it, [`Context::erase`] only blanks cells.
    pub fn restore_text(mut self, enabled: bool) -> Self {
        self.restore_text = enabled;
        self
    }

    /// Prioritize child I/O for an overlay drawn entirely with independent
    /// Kitty placements. Forward child output immediately, keep images resident
    /// on ordinary text output, and draw only between child I/O batches.
    /// A streaming overlay must implement [`Overlay::interrupt_upload`].
    pub fn prioritize_child_io(mut self, enabled: bool) -> Self {
        self.prioritize_child_io = enabled;
        self
    }

    /// Use text restoration and [`Self::alt_screen_text`] even for Kitty
    /// graphics. Enable this for overlays combining Kitty placements with
    /// text that must be hidden before child output, including on alternate
    /// screens. Disables [`Self::prioritize_child_io`]. Default off.
    pub fn kitty_text_overlay(mut self, enabled: bool) -> Self {
        self.kitty_text_overlay = enabled;
        self
    }

    /// Request mouse reports for the overlay (default off).
    ///
    /// By default ([`MouseSharing::SupportedScreens`]), mouse input is shared
    /// on every screen where the overlay may draw: presses claimed by
    /// [`Overlay::hit`] and scroll events claimed by
    /// [`Overlay::captures_scroll`] go to the overlay, while everything else
    /// is forwarded in the child's own mouse mode. Entering an
    /// [`ScreenSupport::Unsupported`] alternate screen automatically hands
    /// native mouse control back to the child. Use [`Session::mouse_sharing`]
    /// with [`MouseSharing::KittyOnly`] for the legacy 0.1 policy.
    ///
    /// Over primary-screen output while the child has not enabled mouse
    /// tracking, unclaimed vertical scroll browses the session's scrollback;
    /// typing or scrolling to the bottom returns to the live viewport.
    pub fn mouse(mut self, enabled: bool) -> Self {
        self.mouse = enabled;
        self
    }

    /// Control when the session shares mouse input with the child instead of
    /// yielding native mouse control (default [`MouseSharing::SupportedScreens`]).
    ///
    /// Only applies when [`Session::mouse`] is enabled.
    pub fn mouse_sharing(mut self, policy: MouseSharing) -> Self {
        self.mouse_sharing = policy;
        self
    }

    /// On Unix, install bash, fish or zsh hooks reporting [`ShellEvent`]s (default on).
    /// Has no effect for other shells or with [`Session::command`].
    pub fn shell_events(mut self, enabled: bool) -> Self {
        self.shell_events = enabled;
        self
    }

    /// Report the working directory through [`Overlay::shell_cwd`] over
    /// the private shell event socket (default off). Requires Unix shell
    /// hooks. No directory information is written to the terminal.
    pub fn report_shell_cwd(mut self, enabled: bool) -> Self {
        self.report_cwd = enabled;
        self
    }

    /// Emit OSC 133 output boundaries from supported shell hooks, allowing
    /// overlays to locate command output and protect the prompt when drawing.
    pub fn mark_command_output(mut self, enabled: bool) -> Self {
        self.mark_output = enabled;
        self
    }

    /// Keep this many rows below the caret while editing a supported shell prompt.
    /// Requires shell hooks and the text screen. Zero disables the margin (default).
    pub fn prompt_bottom_margin(mut self, rows: u16) -> Self {
        self.prompt_bottom_margin = rows;
        self
    }

    /// The input byte that ends the session even while a program is running.
    /// The default (`0x1d`, Ctrl+]) also matches enhanced keyboard reports
    /// and ignores releases and bracketed paste. Custom bytes match directly.
    /// `None` disables detaching.
    pub fn detach_key(mut self, key: Option<u8>) -> Self {
        self.detach_key = key;
        self
    }

    /// The prefix of error messages printed by the child process.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Bind a cross-thread [`SessionWaker`] to wake this session's event loop
    /// immediately from background threads instead of waiting for the 100 ms
    /// tick.
    pub fn waker(mut self, waker: SessionWaker) -> Self {
        self.waker = Some(waker);
        self
    }

    /// Run until the child exits or the detach key is pressed. Returns the exit
    /// status of a [`Session::command`] that exited on its own, otherwise 0.
    ///
    /// Requires exclusive use of stdin and stdout.
    pub fn run(self, overlay: impl Overlay) -> io::Result<i32> {
        self.run_inner(overlay, None)
    }

    /// Run as in [`Self::run`], also forwarding bytes from widget callbacks to
    /// the child. Messages are queued verbatim, with no implicit newline.
    pub fn run_with_input(
        self,
        overlay: impl Overlay,
        input: std::sync::mpsc::Receiver<Vec<u8>>,
    ) -> io::Result<i32> {
        self.run_inner(overlay, Some(input))
    }

    fn run_inner(
        self,
        mut overlay: impl Overlay,
        input: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    ) -> io::Result<i32> {
        #[cfg(any(unix, windows))]
        {
            session::run(self, &mut overlay, input)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (&mut overlay, input);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "overlay sessions require Unix PTYs or Windows ConPTY",
            ))
        }
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
