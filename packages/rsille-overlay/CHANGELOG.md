# Changelog

All notable changes to `rsille-overlay` are documented in this file.

## Unreleased

- `Screen::hyperlink_at(row, col)` returns a borrowed `Hyperlink` with
  the OSC 8 parameters and URI of a visible glyph.
- `Session::kitty_text_overlay(true)` applies text restoration and alternate
  screen policy to overlays that combine Kitty placements and text.
  `AltScreenText::allows_foreground` checks the same command names.
- `Context::may_overwrite` and `Context::can_retain_graphics` let custom
  overlays skip unnecessary work during `hide`. `Screen::generation` tracks
  resets and screen switches even within one output batch.
- `Overlay::discard_paste` can suppress an entire bracketed paste across
  focus changes. It defaults to false.
- `Session::report_shell_cwd(true)` enables `Overlay::shell_cwd` for
  Bash, Zsh and Fish over the existing Unix hook socket.

## [0.2.0] - 2026-12-09

This release turns `rsille-overlay` into a foundation for interactive overlays
over both live shells and allowlisted fullscreen TUIs (including AI coding CLIs
such as Codex, Claude Code, and Pi), with shared mouse/scroll routing,
cross-platform keyboard interception, dynamic `WidgetOverlay` layouts,
cross-thread wakeups, and safe child environment configuration.

### Breaking & Default Behavior Changes

- **`Context` is now `#[non_exhaustive]`** and adds four public fields:
  `support: ScreenSupport`, `foreground: Option<&'a str>`,
  `cursor_visible: bool`, and `lossless_restore: bool`. Construct test contexts
  with `Context::new(now, cols, rows, &mut screen)` instead of struct literals.
- **Default mouse sharing upgraded (`MouseSharing::SupportedScreens`):**
  when `.mouse(true)` is enabled, Text and Sixel sessions now share the mouse
  across all supported screens (`Primary` and allowlisted alternate screens)
  instead of yielding whenever the child tracks the mouse or switches screens.
  Entering an `Unsupported` alternate screen automatically restores native
  mouse control. Call `.mouse_sharing(MouseSharing::KittyOnly)` to keep the
  0.1 behavior.
- **Unified scroll wheel ownership (`Overlay::captures_scroll`):** scroll wheel
  routing across primary-screen history, Unix shared mode, Windows ConPTY, and
  `Stack` now consults `Overlay::captures_scroll(&Pointer)` (default `false`;
  enabled for visible active `WidgetOverlay`s) rather than `Overlay::hit` alone.
  Custom overlays that want wheel events should override `captures_scroll`.
- **Unclaimed primary-screen presses under `SupportedScreens`:** clicks outside
  the overlay consistently notify `Overlay::pointer_passed`, matching Kitty and
  Windows sessions.

### Added

- **Allowlisted alternate-screen text overlays (`AltScreenText` & `ScreenSupport`):**
  - `Session::alt_screen_text(AltScreenText::Disabled | Always | AllowList)`
    and `AltScreenText::allow(...)` to opt Text/Sixel overlays into fullscreen
    TUIs while auto-hiding on unlisted programs such as `nvim` or `less`.
  - `ScreenSupport::{Primary, Full, Partial, Unsupported}` with
    `ScreenSupport::is_supported()`. A hidden hardware cursor (`?25l`) stays
    `Full` (`Context::cursor_visible == false`), while `Partial` specifically
    signals potentially lossy shadow-screen restoration (`!Context::lossless_restore`).
  - Origin Mode (`?6h`) protection, synchronized-update (`?2026l`) immediate
    flush and same-frame repaint, and full child terminal mode tracking for
    clean `Ctrl+]` detach teardown.
- **Unified foreground process tracking:**
  - `Context::foreground` and `InputContext::foreground` report the active PTY
    foreground command across both primary and alternate screens, unwrapping
    common runners (`env`, `node`, `bun`, `npx`, `python`, `uv`) and falling
    back to the configured command on Windows ConPTY.
- **Shared mouse & horizontal wheel helpers:**
  - `MouseSharing` enum and `Session::mouse_sharing`.
  - `Overlay::captures_scroll`, `Pointer::horizontal_scroll`, and
    `Pointer::is_scroll`.
  - `Stack` routes wheel events to the topmost layer claiming
    `captures_scroll`, skipping non-scrollable layers above it.
- **Cross-platform input tokenization & key interception:**
  - Re-exported `crossterm` (`rsille_overlay::crossterm`).
  - `InputChunk`, `InputContext` (`#[non_exhaustive]`, `InputContext::new()`),
    `Overlay::intercept_input`, and `Overlay::focus_reset`.
  - Always-on `InputDecoder` decoding Unix VT/UTF-8, `modifyOtherKeys`, Kitty
    `CSI u` (Press/Repeat/Release), and Windows ConPTY Win32 Input Mode
    (including UTF-16 surrogate pairs).
  - Highest-priority `detach_key`, direct passthrough for terminal query replies
    (DA1/DA2/DA3, DECRPM, Kitty queries, window/cell size, CPR, DSR,
    OSC/APC/DCS) and focus reports (`\x1b[I`/`\x1b[O`), exact bracketed paste
    splitting (`in_paste`), 25 ms incomplete-sequence timeout routed through
    `intercept_input`, automatic bypass + `focus_reset()` on `Unsupported`
    screens or scrollback history, and top-to-bottom chained interception in
    `Stack`.
- **Upgraded `WidgetOverlay` & `Overlay::bounds`:**
  - `Anchor::Center`, `WidgetOverlay::set_size`, `size`, `set_anchor`,
    `set_margin`, `set_visible`, and `is_visible`.
  - `WidgetScreenPolicy::{PrimaryOnly, AnySupported, LosslessOnly}` and
    `WidgetOverlay::screen_policy` (with `primary_screen_only()` kept as
    shorthand), erasing cleanly in place on `Full -> Partial` transitions.
  - `WidgetOverlay::set_focused`, `is_focused`, and `push_event`, wiring
    decoded keys and bracketed pastes directly into hosted `rsille-tui` widgets.
  - `Overlay::bounds(&self) -> Option<Area>` (implemented on `WidgetOverlay`).
- **Cross-thread wakeups (`SessionWaker`):**
  - `SessionWaker::new()`, `SessionWaker::wake()`, and `Session::waker(...)`
    using a non-blocking Unix self-pipe and Windows ConPTY's wake event handle,
    with latched redraw delivery so wakeups are never lost across busy frames.
- **Thread-safe child environment builders:**
  - `Session::env`, `Session::env_remove`, and `Session::envs` with upfront
    `InvalidInput` validation, Unix deduplicated merging + zsh `ZDOTDIR`
    cooperation + child `PATH` executable resolution, and Windows sorted
    UTF-16 environment blocks with `CREATE_UNICODE_ENVIRONMENT`.
- **Example & documentation:**
  - Added the `floating_panel` example demonstrating `Alt+E` summoning on
    allowlisted alternate screens, `Alt+M`/button centered-vs-compact resizing,
    keyboard + mouse-wheel list interaction, and `Esc` dismissal without
    leaking bytes.

### Fixed

- Separated `Boundary::child_mouse_tracking()` from alternate-screen state and
  reset tracked mouse modes on RIS (`ESC c`).
- Synchronized outer terminal mouse modes after foreground/alternate-screen
  resolution, disabled `?1016l` on handoff, and guarded `?1016h` pixel mouse
  mode when cell pixel dimensions are unknown (`0×0`) or under Windows ConPTY.
- Removed the single-PID short-circuit blind spot in foreground process-group
  tracking and throttled unchanged-pgid scans to 250 ms.
- Avoided empty-spin wakeups after `WidgetOverlay::set_visible(false)` and
  ghosting when a widget suspends in place without a preceding `hide()`.

### Migration from 0.1.4

1. Replace direct `Context { ... }` struct literals in tests with
   `Context::new(now, cols, rows, &mut screen)` and customize fields as needed.
2. If you relied on Text/Sixel sessions yielding the mouse whenever the child
   tracks the mouse or enters an alternate screen, add
   `.mouse_sharing(MouseSharing::KittyOnly)` to `Session`.
3. If a custom `Overlay` handles mouse wheel events, implement
   `Overlay::captures_scroll(&self, pointer) -> bool`.
