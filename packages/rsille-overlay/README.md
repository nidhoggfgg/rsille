# rsille-overlay

English · [中文](README_cn.md)

Draw over a live shell instead of replacing it.

`rsille-overlay` runs your shell (or any program) in a PTY and passes its
output through unchanged. Between output batches, at points where no escape
sequence, image upload or synchronized update is open, it lets an overlay
draw on top. Before the next output that could disturb it, the overlay hides
again and the covered text is put back.

Shell activity is reported as events, so an overlay can react to what you do:

| Event | When |
| --- | --- |
| `Prompt` | a new prompt is shown |
| `Edit(line)` | the line being edited changed (zsh) |
| `Exec(line)` | a command is about to run |
| `Done(status)` | that command finished |
| `Read` | a running command reads a line through the shell (fish) |

Events come from bash, fish and zsh hooks installed only for the session.
The user's own startup files still run first. bash reads the command line
from its history, so a line history skips (for example with
`HISTCONTROL=ignorespace`) is reported as the previous entry. Other shells
work in a session but report no events.

The session clears the screen when it starts and after each resize. It cannot
read what was on the terminal before, and terminals reflow text on resize
differently from the session's copy, so clearing is what keeps restored text
correct. Use `alt_screen(true)` to keep your scrollback untouched.

## A floating widget over your shell

`WidgetOverlay` hosts a regular rsille-tui app in a floating box. Mouse clicks
and wheel events inside the box reach its widgets; the keyboard stays with the
child unless you grant temporary focus with `WidgetOverlay::set_focused(true)`.

```rust,no_run
use rsille_overlay::{Anchor, Session, ShellEvent, WidgetOverlay};
use rsille_tui::prelude::*;

let app = App::new(String::new())
    .update(|last: &mut String, msg: Option<String>, _ctx| *last = msg.unwrap_or_default())
    .view(|last: &String| {
        row::<Option<String>>()
            .child(label(last.clone()).width(20))
            .child(button("×").on_click(|| None))
    })
    .build();
let overlay = WidgetOverlay::new(app, (24, 1))
    .anchor(Anchor::TopRight)
    .on_shell(|event| match event {
        ShellEvent::Exec(line) => Some(Some(line.to_owned())),
        _ => None,
    });
Session::new().mouse(true).run(overlay)?;
# Ok::<(), std::io::Error>(())
```

`WidgetOverlay` also supports runtime layout and lifecycle updates for
expandable floating panels:

- **Resize, anchor and visibility:** `set_size`, `size`, `set_anchor`
  (including `Anchor::Center`), `set_margin`, `set_visible`, and `is_visible`.
  Shrinking, moving or hiding erases the previous rectangle through the shadow
  screen automatically. A box that no longer fits the viewport yields keyboard,
  paste and pointer input to the child until it fits again.
- **Screen policy:** `.screen_policy(WidgetScreenPolicy::AnySupported)`
  (default), `PrimaryOnly` (same as `.primary_screen_only()`), or
  `LosslessOnly` (suspends drawing and input whenever `cx.lossless_restore`
  is false, including on the primary screen).
- **Keyboard focus & events:** `set_focused`, `is_focused`, and `push_event`
  route decoded keys and bracketed pastes directly into hosted rsille-tui
  widgets while visible and active, and release focus automatically on
  `Overlay::focus_reset`.

Run the examples from bash, fish or zsh:

```sh
cargo run -p rsille-overlay --example status_badge     # last command's status
cargo run -p rsille-overlay --example click_counter    # two boxes over your shell
cargo run -p rsille-overlay --example click_counter -- top
cargo run -p rsille-overlay --example yes_engineer     # click to send "yes, continue" and Enter
cargo run -p rsille-overlay --example todolist
cargo run -p rsille-overlay --example folder_tree
cargo run -p rsille-overlay --example floating_panel         # Alt+E interactive panel over shell / TUI
cargo run -p rsille-overlay --example floating_panel -- top  # same panel on an allowlisted alt screen
```

The checklist starts with three English tasks. Click to toggle a task and use
**Clear done** to remove completed tasks for this session.

The folder tree starts in the directory where you launched the example. Click
a directory to expand or collapse it, and use the mouse wheel to browse longer
listings. At an empty shell prompt, select a directory and click **cd here** to
change the shell's working directory. Drag the title to reposition the panel.
It uses `WidgetOverlay::primary_screen_only()`, so switching to the child's
alternate screen hides the tree and disables its hit area, including in Kitty
graphics sessions.

The floating panel demonstrates the 0.2 features together: it enables
`AltScreenText::allow(...)` for fullscreen TUI programs (while still hiding
automatically on unlisted programs such as `nvim` or `less`), summons and hides
a focused `WidgetOverlay` on **Alt+E**, toggles between a centered panel
(`Anchor::Center`) and a compact top-right dock on **Alt+M** or the button,
captures mouse wheel and arrow keys inside the list, and dismisses cleanly on
**Esc** without leaking bytes to the child.

Press **Ctrl+]** to leave a session, or `exit` the shell. The default shortcut
also accepts Kitty CSI u and xterm modifyOtherKeys reports while the panel has
focus or an unlisted application owns the screen. Releases and bracketed paste
payloads do not trigger it. A custom `detach_key` still matches a raw byte.

## Alternate screens, foreground tracking and input interception

Text and Sixel overlays hide on the child's alternate screen by default
(`AltScreenText::Disabled`). Use `Session::alt_screen_text` to opt in:

- `AltScreenText::allow(["codex", "claude", "agy", "antigravity", "pi", "pi-coding-agent", "htop"])`: allow
  drawing while the PTY's foreground command matches the allowlist (unwrapping
  wrappers and runtimes such as `env`, `node`, `bun`, `npx`, `python`, `uv`),
  and automatically hide whenever an unlisted program such as `nvim` or `less`
  owns the alternate screen.
- `AltScreenText::Always`: allow drawing on every alternate screen.

For Kitty images with text labels or borders, enable
`Session::kitty_text_overlay(true)`. This applies the text policy and repair
cycle to both parts. Independent Kitty placements retain the default behavior.
`AltScreenText::allows_foreground` accepts the logical name from the context.
Compare `Screen::generation()` across batches to retire anchors on resets or
screen switches, including a switch out and back in a single read.

`Context` (marked `#[non_exhaustive]`, with `Context::new` for tests) exposes
live screen state on both primary and alternate screens:

- `cx.foreground`: current unwrapped lowercase foreground command name, if
  known.
- `cx.support`: `ScreenSupport::Primary`, `Full`, `Partial`, or `Unsupported`.
  A hidden hardware cursor (`!cx.cursor_visible`, common in TUI apps like Pi or
  Claude Code) stays `Full`; `Partial` specifically signals potentially lossy
  shadow-screen restoration (`!cx.lossless_restore`, such as OSC 8 hyperlinks,
  extended SGR attributes, child Kitty graphics, or `restore_text(false)`).
- `cx.cursor_visible` and `cx.lossless_restore`: zero-cost signals for deciding
  between hardware/software cursors and lossless-only panels.

The shadow screen restores DEC line drawing in G0/G1, including SI/SO
switches, and single underline set or cleared with `SGR 4:1` or `4:0`.
For simple absolute ASCII writes outside the widget, `WidgetOverlay` leaves
the box in place. Scrolling, clearing, possible overlaps and ambiguous writes
still take the full erase and repaint path.

The shadow screen follows DEC modes 47, 1047 and 1049. Each buffer tracks
restoration loss independently. A full display erase clears the warning for
that buffer. Switching back to the primary screen preserves its warning.
Restoring covered spans includes ordinary OSC 8 hyperlinks, even across line
wraps and scrolls. The link grid is allocated on demand and retains the last
256 link openings with printable UTF-8 parameters and URIs up to 1 KiB.
Restoration remains best-effort, so OSC 8 still sets `cx.lossless_restore` to
`false`. The primary screen keeps `ScreenSupport::Primary` in this case.

Use `screen.hyperlink_at(row, col)` to query the retained link at a zero-based
grid position. Either cell of a wide glyph yields the same `Hyperlink`. Its
`params` and `uri` borrow the original printable fields. The URI is still
percent-encoded. Validate child-provided destinations before opening them.
Missing, erased, evicted and out-of-bounds links yield `None`.

To add hotkeys or temporary keyboard focus, implement
`Overlay::intercept_input` and `Overlay::focus_reset`. The session tokenizes
input across platforms and supplies both lossless raw bytes (`InputChunk::raw`)
and a decoded `crossterm::event::KeyEvent` (`InputChunk::key`, covering Unix
VT/UTF-8, `modifyOtherKeys`, Kitty `CSI u` press/repeat/release, and Windows
ConPTY Win32 Input Mode), along with `InputContext` (`alternate`, `support`,
`foreground`, and exact bracketed-paste status `in_paste`). Bracketed pastes
arrive in chunks that keep complete UTF-8 characters together. The session
keeps `detach_key` (`Ctrl+]`) highest priority, bypasses terminal query replies
(DA1/DA2, DECRPM, CPR, OSC/APC/DCS) and focus reports directly to the child,
and automatically bypasses interception and calls `focus_reset` on
`Unsupported` screens or while browsing scrollback history. A child waiting
with its cursor saved also gets the keyboard back. Brief synchronized updates
and split escape sequences preserve focus, but a stalled update releases it.
Once drawing resumes, the overlay can request focus again.

Sessions also support:

- **Cross-thread wakeups:** create a `SessionWaker::new()`, attach it with
  `Session::waker`, and call `waker.wake()` from background threads (IPC
  listeners, file watchers, or `Session::run_with_input` producers) to trigger
  an immediate redraw or PTY write without waiting for the 100 ms tick.
- **Thread-safe child environment:** use `Session::env`, `Session::env_remove`,
  and `Session::envs` to pass session-scoped variables (such as IPC socket
  paths) without mutating process-global state via `std::env::set_var`.

```rust,no_run
use rsille_overlay::{
    crossterm::event::{KeyCode, KeyEventKind, KeyModifiers},
    AltScreenText, Context, InputChunk, InputContext, Overlay, Session, SessionWaker,
};
use std::io;

struct HotkeyOverlay {
    active: bool,
}

impl Overlay for HotkeyOverlay {
    fn draw(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) -> io::Result<()> {
        Ok(())
    }
    fn hide(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) {}
    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        if !cx.in_paste {
            if let Some(key) = input.key {
                if key.modifiers == KeyModifiers::ALT
                    && matches!(key.code, KeyCode::Char('e' | 'E'))
                {
                    if key.kind == KeyEventKind::Press {
                        self.active = !self.active;
                    }
                    return; // Consumed; not forwarded to the child.
                }
            }
        }
        forward.extend_from_slice(input.raw);
    }
    fn focus_reset(&mut self) {
        self.active = false;
    }
}

let waker = SessionWaker::new();
Session::new()
    .mouse(true)
    .alt_screen_text(AltScreenText::allow(["codex", "claude", "pi", "pi-coding-agent"]))
    .env("MY_OVERLAY_ENABLED", "1")
    .waker(waker)
    .run(HotkeyOverlay { active: false })?;
# Ok::<(), std::io::Error>(())
```

## Custom overlays

Implement `Overlay` to write the bytes yourself, including Kitty or Sixel
images. The trait has two required methods, `draw` and `hide`. Everything
else (pointer hits, scroll capture, occupied `bounds`, input interception and
focus reset, raw input/output, bell, shell events, resize) is optional.
`Stack` combines several overlays: presses go to the topmost layer that claims
`hit`, wheel events go to the topmost layer that claims `captures_scroll`
(skipping non-scrollable layers above it), and `intercept_input` chains from
top to bottom.

For overlays that combine Kitty images and disjoint text regions, use
`Context::may_overwrite(area)` before repainting a rectangle and
`Context::can_retain_graphics()` before retaining a Kitty placement during
`hide`. Handle both invalidation callbacks. Returning true from
`Overlay::discard_paste` discards the entire bracketed paste, even if the
overlay loses focus before the closing delimiter.

Unix shell sessions can opt into `Session::report_shell_cwd(true)`.
Bash, Zsh and Fish then report the directory to `Overlay::shell_cwd` before
prompts and commands over the existing hook socket. Check these hints against
the application's allowed directories. Direct commands have no shell hooks.

```rust,no_run
use rsille_overlay::{Context, Overlay, Session};
use rsille_render::area::Area;
use std::io::{self, Write};

struct Clock(Option<Area>);

impl Overlay for Clock {
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        let col = cx.cols.saturating_sub(10);
        write!(out, "\x1b[1;{}H\x1b[7m {:>6.1}s \x1b[0m", col + 1, cx.elapsed().as_secs_f32())?;
        self.0 = Some(Area::new((col, 0).into(), (9, 1).into()));
        Ok(())
    }
    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        if let Some(area) = self.0.take() {
            cx.erase(area, out); // Puts back the shell's text under the clock.
        }
    }
    fn bounds(&self) -> Option<Area> {
        self.0
    }
}

Session::new().run(Clock(None))?;
# Ok::<(), std::io::Error>(())
```

## Graphics and the mouse

| | Text (default) | Sixel | Kitty |
| --- | --- | --- | --- |
| Enable | — | `.graphics(RasterBackend::Sixel)` | `.graphics(RasterBackend::Kitty)` |
| On a fullscreen child (vim, top, codex) | hidden by default; enabled via `.alt_screen_text(...)` | same as text | stays visible |
| Mouse with `.mouse(true)` | shared on supported screens by default (`MouseSharing::SupportedScreens`); yields native mouse on `Unsupported` alt screens | same as text | shared across primary and alternate screens |

With `.mouse(true)` and the default `MouseSharing::SupportedScreens`, presses
claimed by `Overlay::hit` and vertical/horizontal wheel events claimed by
`Overlay::captures_scroll` go to the overlay, while everything else is
re-encoded in the child's own mouse mode. Entering an `Unsupported` alternate
screen automatically disables outer capture and hands native mouse control
back to the child (so native text selection and editors like `nvim` work
untouched). Use `.mouse_sharing(MouseSharing::KittyOnly)` for the legacy 0.1
behavior where Text and Sixel sessions yield mouse control whenever the child
tracks the mouse or enters the alternate screen.

Over primary-screen output while the child has not enabled mouse tracking,
unclaimed vertical wheel events browse up to 1,000 lines from this session,
three lines at a time. Type or scroll back to the bottom to resume interacting
with the overlay. `WidgetOverlay` implements `captures_scroll` for its visible
area so scrollable panels work without disturbing scrollback or mouse-enabled
children; custom overlays default to `false` so non-scrollable decorations do
not block scrolling behind them.

`rsille pet` from rsille-playground is built on this crate.

## Windows (ConPTY)

On Windows 10 version 1809 and later, sessions use ConPTY. Start a native
PowerShell session with the counter in Windows Terminal:

```powershell
cargo run -p rsille-overlay --example click_counter -- powershell.exe -NoLogo
```

The default Windows shell is `%COMSPEC%` (usually `cmd.exe`). Shell events
are available for bash, fish and zsh on Unix. On Windows, visible overlays
claim presses via `Overlay::hit` and wheel events via `Overlay::captures_scroll`
while ConPTY receives unclaimed events in cell coordinates, `Overlay::intercept_input`
decodes ConPTY's Win32 Input Mode sequences (including UTF-16 surrogate pairs
and key releases) into `crossterm::event::KeyEvent`, `SessionWaker` wakes the
ConPTY wait handle immediately, and `Session::env` / `envs` builds a sorted
Unicode environment block for `CreateProcessW`.
Windows Terminal 1.22 and later supports Sixel. Restart a raster session after
changing the terminal font or DPI so it can measure the new cell size.
