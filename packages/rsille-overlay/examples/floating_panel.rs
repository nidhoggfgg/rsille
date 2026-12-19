//! A minimal 0.2.0 interactive floating panel over your shell or an allowlisted
//! fullscreen TUI.
//!
//! Run against your shell:
//!   `cargo run -p rsille-overlay --example floating_panel`
//!
//! Or wrap a fullscreen program directly (automatically added to the allowlist):
//!   `cargo run -p rsille-overlay --example floating_panel -- top`
//!
//! Controls:
//! - `Alt+E`           summon or hide the panel (works on primary and allowlisted
//!   alternate screens, including Kitty CSI u and Windows ConPTY)
//! - `Alt+M` / button  switch between centered expanded mode and compact top-right mode
//! - Arrows / Wheel    navigate and scroll the list without scrolling the child
//! - `Enter` / Click   pick an item; click outside to return keyboard focus to the child
//! - `Esc` / Hide      dismiss the panel without leaking `Esc` to the child
//! - `Ctrl+]`          detach from the session at any time
use rsille_overlay::{
    crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    AltScreenText, Anchor, Attach, Context, InputChunk, InputContext, MouseKind, Overlay, Pointer,
    ScreenSupport, Session, ShellEvent, WidgetOverlay,
};
use rsille_render::area::Area;
use rsille_tui::prelude::{
    button, col, label, list, panel, row, App, BorderStyle, Color, ListItem, Padding, Widget,
};
use std::{
    io,
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    time::Instant,
};

const ITEMS: &[(&str, &str)] = &[
    ("review", "Inspect pending changes"),
    ("tests", "Run workspace test suite"),
    ("alt-screen", "Verify allowlisted alternate screen"),
    ("mouse", "Scroll list without disturbing child"),
    ("focus", "Capture arrows and Enter while focused"),
    ("escape", "Dismiss on Esc without leaking bytes"),
    ("paste", "Ignore Alt+E inside bracketed paste"),
    ("compact", "Toggle centered vs. compact corner mode"),
    ("drag", "Drag the panel title to reposition"),
    ("foreground", "Track active foreground command"),
    ("cursor", "Keep Full support when cursor is hidden"),
    ("lossless", "Check shadow-screen restore fidelity"),
    ("waker", "Wake idle sessions from background threads"),
    ("env", "Inject child environment variables safely"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutMode {
    Centered,
    Compact,
}

impl LayoutMode {
    fn toggle(self) -> Self {
        match self {
            Self::Centered => Self::Compact,
            Self::Compact => Self::Centered,
        }
    }

    fn anchor(self) -> Anchor {
        match self {
            Self::Centered => Anchor::Center,
            Self::Compact => Anchor::TopRight,
        }
    }

    fn size_for(self, cols: u16, rows: u16) -> (u16, u16) {
        let max_w = cols.saturating_sub(2).max(1);
        let max_h = rows.saturating_sub(2).max(1);
        match self {
            Self::Centered => (54.min(max_w), 15.min(max_h)),
            Self::Compact => (34.min(max_w), 10.min(max_h)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelAction {
    ToggleLayout,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyKey {
    AltE,
    AltM,
    Esc,
}

impl HotkeyKey {
    fn matches_release(self, code: KeyCode) -> bool {
        match self {
            Self::AltE => matches!(code, KeyCode::Char('e' | 'E')),
            Self::AltM => matches!(code, KeyCode::Char('m' | 'M')),
            Self::Esc => matches!(code, KeyCode::Esc),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScreenMeta {
    foreground: String,
    alternate: bool,
    support: ScreenSupport,
    cursor_visible: bool,
    lossless_restore: bool,
    layout: LayoutMode,
    panel_height: u16,
    focused: bool,
}

impl Default for ScreenMeta {
    fn default() -> Self {
        Self {
            foreground: "-".into(),
            alternate: false,
            support: ScreenSupport::Primary,
            cursor_visible: true,
            lossless_restore: true,
            layout: LayoutMode::Centered,
            panel_height: 15,
            focused: false,
        }
    }
}

struct PanelState {
    meta: ScreenMeta,
    active: String,
    picked: Option<String>,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            meta: ScreenMeta::default(),
            active: ITEMS[0].1.into(),
            picked: None,
        }
    }
}

enum Msg {
    Sync(ScreenMeta),
    Highlight(String),
    Pick(String),
    ToggleLayout,
    Hide,
}

fn item_label(id: &str) -> &str {
    ITEMS
        .iter()
        .find_map(|(key, text)| (*key == id).then_some(*text))
        .unwrap_or(id)
}

fn support_label(support: ScreenSupport) -> &'static str {
    match support {
        ScreenSupport::Primary => "primary",
        ScreenSupport::Full => "alt/full",
        ScreenSupport::Partial => "alt/partial",
        ScreenSupport::Unsupported => "unsupported",
    }
}

fn view(state: &PanelState) -> impl Widget<Msg> {
    let centered = state.meta.layout == LayoutMode::Centered;
    let title = if centered {
        if state.meta.focused {
            "Quick Panel [focused]  ·  drag to move"
        } else {
            "Quick Panel [click to focus]  ·  drag"
        }
    } else if state.meta.focused {
        "Panel [focused]  ·  drag"
    } else {
        "Panel  ·  drag"
    };

    let status = if centered {
        format!(
            "fg:{} · {} · cur:{} · lossless:{}",
            state.meta.foreground,
            support_label(state.meta.support),
            if state.meta.cursor_visible {
                "on"
            } else {
                "off"
            },
            if state.meta.lossless_restore {
                "yes"
            } else {
                "no"
            },
        )
    } else {
        format!(
            "fg:{} · {}",
            state.meta.foreground,
            support_label(state.meta.support),
        )
    };

    // Reserve border (2) + status (1) + buttons (1) + optional detail line (1).
    let chrome = if centered { 5 } else { 4 };
    let list_height = state.meta.panel_height.saturating_sub(chrome).max(1);

    let items = list()
        .key("items")
        .borderless()
        .height(list_height)
        .items(
            ITEMS
                .iter()
                .map(|(id, text)| ListItem::new(*id, format!("{id:<10} {text}"))),
        )
        .on_change(Msg::Highlight)
        .on_submit(Msg::Pick);

    let toggle_caption = if centered { "Compact" } else { "Center" };
    let footer = row()
        .gap(1)
        .child(button(toggle_caption).on_click(|| Msg::ToggleLayout))
        .child(button("Hide").on_click(|| Msg::Hide))
        .child(label(if centered {
            "Alt+M size · Esc hide"
        } else {
            "Esc"
        }));

    let mut body = col().child(label(status).fg(Color::Cyan)).child(items);

    if centered {
        let detail = match &state.picked {
            Some(picked) => label(format!("Picked: {picked}")).fg(Color::Green),
            None => label(format!("Active: {}", state.active)).fg(Color::Yellow),
        };
        body = body.child(detail);
    }

    panel()
        .title(title)
        .border(BorderStyle::Rounded)
        .padding(Padding::horizontal(1))
        .child(body.child(footer))
}

struct FloatingPanel {
    widget: WidgetOverlay<PanelState, Msg>,
    actions: Receiver<PanelAction>,
    layout: LayoutMode,
    viewport: (u16, u16),
    last_meta: Option<ScreenMeta>,
    suppressed_release: Option<HotkeyKey>,
}

impl FloatingPanel {
    fn new() -> Self {
        let (tx, rx): (Sender<PanelAction>, Receiver<PanelAction>) = mpsc::channel();
        let app = App::new(PanelState::default())
            .disable_quit_key()
            .update(move |state, msg, _| match msg {
                Msg::Sync(meta) => state.meta = meta,
                Msg::Highlight(id) => state.active = item_label(&id).into(),
                Msg::Pick(id) => state.picked = Some(item_label(&id).into()),
                Msg::ToggleLayout => {
                    let _ = tx.send(PanelAction::ToggleLayout);
                }
                Msg::Hide => {
                    let _ = tx.send(PanelAction::Hide);
                }
            })
            .view(view)
            .build();

        let layout = LayoutMode::Centered;
        let mut widget = WidgetOverlay::new(app, layout.size_for(80, 24))
            .anchor(layout.anchor())
            .margin(1, 1)
            .draggable_title();
        widget.set_visible(false);
        widget.set_focused(false);

        Self {
            widget,
            actions: rx,
            layout,
            viewport: (80, 24),
            last_meta: None,
            suppressed_release: None,
        }
    }

    fn apply_layout(&mut self) {
        let size = self.layout.size_for(self.viewport.0, self.viewport.1);
        self.widget.set_size(size);
        self.widget.set_anchor(self.layout.anchor());
    }

    fn toggle_visible(&mut self) {
        if self.widget.is_visible() {
            self.hide_panel();
        } else {
            self.apply_layout();
            self.widget.set_visible(true);
            self.widget.set_focused(true);
        }
    }

    fn hide_panel(&mut self) {
        self.widget.set_focused(false);
        self.widget.set_visible(false);
    }

    fn sync_meta(&mut self, cx: &Context<'_>) {
        if !self.widget.is_visible() {
            return;
        }
        let meta = ScreenMeta {
            foreground: cx.foreground.unwrap_or("-").to_owned(),
            alternate: cx.alternate,
            support: cx.support,
            cursor_visible: cx.cursor_visible,
            lossless_restore: cx.lossless_restore,
            layout: self.layout,
            panel_height: self.widget.size().1,
            focused: self.widget.is_focused(),
        };
        if self.last_meta.as_ref() != Some(&meta) {
            self.last_meta = Some(meta.clone());
            let _ = self.widget.runtime().handle().send(Msg::Sync(meta));
        }
    }

    fn drain_actions(&mut self) -> bool {
        let mut changed = false;
        while let Ok(action) = self.actions.try_recv() {
            match action {
                PanelAction::ToggleLayout => {
                    self.layout = self.layout.toggle();
                    self.apply_layout();
                    changed = true;
                }
                PanelAction::Hide => {
                    self.hide_panel();
                    changed = true;
                }
            }
        }
        changed
    }

    fn is_alt_hotkey(key: KeyEvent, target: char) -> bool {
        key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&target))
    }
}

impl Overlay for FloatingPanel {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        self.viewport = (attach.cols, attach.rows);
        self.apply_layout();
        self.widget.attach(attach)
    }

    fn cleanup(&self, out: &mut Vec<u8>) {
        self.widget.cleanup(out);
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        if self.viewport != (cx.cols, cx.rows) {
            self.viewport = (cx.cols, cx.rows);
            self.apply_layout();
        }
        self.sync_meta(cx);
        self.widget.draw(cx, out)?;
        if self.drain_actions() {
            self.sync_meta(cx);
            self.widget.draw(cx, out)?;
        }
        Ok(())
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        self.widget.hide(cx, out);
    }

    fn invalidate(&mut self) {
        self.widget.invalidate();
    }

    fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        self.widget.wake_at(now)
    }

    fn hit(&self, pointer: &Pointer) -> bool {
        self.widget.hit(pointer)
    }

    fn captures_scroll(&self, pointer: &Pointer) -> bool {
        self.widget.captures_scroll(pointer)
    }

    fn bounds(&self) -> Option<Area> {
        self.widget.bounds()
    }

    fn pointer(&mut self, pointer: Pointer) {
        if self.widget.is_visible()
            && matches!(pointer.kind, MouseKind::LeftPress | MouseKind::RightPress)
            && self.widget.hit(&pointer)
        {
            self.widget.set_focused(true);
        }
        self.widget.pointer(pointer);
    }

    fn pointer_passed(&mut self, pointer: Pointer) {
        if matches!(pointer.kind, MouseKind::LeftPress | MouseKind::RightPress) {
            self.widget.set_focused(false);
        }
        self.widget.pointer_passed(pointer);
    }

    fn pointer_reset(&mut self) {
        self.widget.pointer_reset();
    }

    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        if !cx.in_paste {
            if let Some(key) = input.key {
                // Consume the matching key-release (Kitty CSI u / Win32 Input Mode)
                // for any hotkey we intercepted so orphan releases never leak to the child.
                if let Some(suppressed) = self.suppressed_release {
                    if key.kind == KeyEventKind::Release && suppressed.matches_release(key.code) {
                        self.suppressed_release = None;
                        return;
                    }
                    if key.kind == KeyEventKind::Repeat && suppressed.matches_release(key.code) {
                        return;
                    }
                    if key.kind == KeyEventKind::Press {
                        self.suppressed_release = None;
                    }
                }

                if Self::is_alt_hotkey(key, 'e') {
                    if key.kind == KeyEventKind::Press {
                        self.toggle_visible();
                        self.suppressed_release = Some(HotkeyKey::AltE);
                    }
                    return;
                }

                if self.widget.is_visible() && self.widget.is_focused() {
                    if key.code == KeyCode::Esc && key.modifiers.is_empty() {
                        if key.kind == KeyEventKind::Press {
                            self.hide_panel();
                            self.suppressed_release = Some(HotkeyKey::Esc);
                        }
                        return;
                    }
                    if Self::is_alt_hotkey(key, 'm') {
                        if key.kind == KeyEventKind::Press {
                            self.layout = self.layout.toggle();
                            self.apply_layout();
                            self.suppressed_release = Some(HotkeyKey::AltM);
                        }
                        return;
                    }
                }
            }
        }
        self.widget.intercept_input(input, cx, forward);
    }

    fn focus_reset(&mut self) {
        self.suppressed_release = None;
        self.widget.focus_reset();
    }

    fn output(&mut self, bytes: &[u8], cx: &mut Context<'_>) {
        self.widget.output(bytes, cx);
    }

    fn shell(&mut self, event: ShellEvent<'_>) {
        self.widget.shell(event);
    }

    fn resized(&mut self, cols: u16, rows: u16) {
        self.viewport = (cols, rows);
        self.apply_layout();
        self.widget.resized(cols, rows);
    }
}

fn build_allowlist(command: &[std::ffi::OsString]) -> Vec<String> {
    let mut allow: Vec<String> = vec![
        "codex".into(),
        "claude".into(),
        "agy".into(),
        "antigravity".into(), // The Homebrew agy launcher execs this binary.
        "pi".into(),
        "pi-coding-agent".into(),
        "top".into(),
        "htop".into(),
        "btop".into(),
    ];
    if let Some(program) = command.first() {
        if let Some(stem) = Path::new(program).file_stem().and_then(|s| s.to_str()) {
            if !stem.is_empty() && !allow.iter().any(|name| name.eq_ignore_ascii_case(stem)) {
                allow.push(stem.to_owned());
            }
        }
    }
    allow
}

fn main() -> io::Result<()> {
    let command: Vec<_> = std::env::args_os().skip(1).collect();
    let allow = build_allowlist(&command);
    let mut session = Session::new()
        .mouse(true)
        .alt_screen_text(AltScreenText::allow(allow))
        .env("RSILLE_OVERLAY_EXAMPLE", "floating_panel");
    if !command.is_empty() {
        session = session.command(command);
    }
    let status = session.run(FloatingPanel::new())?;
    std::process::exit(status);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_overlay::Screen;

    fn alt_cx() -> InputContext<'static> {
        let mut cx = InputContext::new();
        cx.alternate = true;
        cx.support = ScreenSupport::Full;
        cx.foreground = Some("codex");
        cx
    }

    fn draw_alt(panel: &mut FloatingPanel, screen: &mut Option<Screen>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cx = Context::new(Instant::now(), 80, 24, screen);
        cx.alternate = true;
        cx.support = ScreenSupport::Full;
        cx.foreground = Some("codex");
        cx.cursor_visible = false;
        panel.draw(&mut cx, &mut out).unwrap();
        out
    }

    fn key(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
        let mut event = KeyEvent::new(code, modifiers);
        event.kind = kind;
        event
    }

    #[test]
    fn antigravity_launcher_and_binary_are_allowed_in_both_entry_modes() {
        for command in [vec![], vec![std::ffi::OsString::from("/usr/bin/agy")]] {
            let allow = build_allowlist(&command);
            for name in ["agy", "antigravity"] {
                assert_eq!(allow.iter().filter(|n| *n == name).count(), 1, "{allow:?}");
            }
            assert!(!allow.iter().any(|n| matches!(n.as_str(), "less" | "nvim")));
        }
    }

    #[test]
    fn alt_e_toggles_centered_panel_and_suppresses_kitty_release() {
        let mut panel = FloatingPanel::new();
        let mut screen = Screen::new(24, 80, (1, 1));
        let mut grid = Screen::new(24, 80, (1, 1)).unwrap();
        let backing = b"\x1b[12;20Hunderlying codex tui line";
        screen.as_mut().unwrap().feed(backing);
        grid.feed(backing);
        let before = grid.grid().contents();

        assert!(draw_alt(&mut panel, &mut screen).is_empty());
        assert_eq!(panel.bounds(), None);

        // Alt+E inside bracketed paste must pass through without opening.
        let mut paste_cx = alt_cx();
        paste_cx.in_paste = true;
        let mut forward = Vec::new();
        panel.intercept_input(
            InputChunk {
                raw: b"\x1be",
                key: None,
            },
            &paste_cx,
            &mut forward,
        );
        assert_eq!(forward, b"\x1be");
        assert!(!panel.widget.is_visible());

        // Alt+E Press opens centered & focused panel; matching Release is consumed.
        let cx = alt_cx();
        forward.clear();
        panel.intercept_input(
            InputChunk {
                raw: b"\x1b[101;3:1u",
                key: Some(key(
                    KeyCode::Char('e'),
                    KeyModifiers::ALT,
                    KeyEventKind::Press,
                )),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());
        assert!(panel.widget.is_visible());
        assert!(panel.widget.is_focused());

        panel.intercept_input(
            InputChunk {
                raw: b"\x1b[101;1:3u",
                key: Some(key(
                    KeyCode::Char('e'),
                    KeyModifiers::NONE,
                    KeyEventKind::Release,
                )),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());

        grid.feed(&draw_alt(&mut panel, &mut screen));
        let centered_bounds = panel.bounds().expect("panel drawn");
        assert_eq!(centered_bounds.size(), (54, 15).into());
        assert_eq!(centered_bounds.pos(), (13, 4).into());
        let centered_text = grid.grid().contents();
        assert!(centered_text.contains("fg:codex"));
        assert!(centered_text.contains("alt/full"));
        assert!(centered_text.contains("cur:off"));
        assert!(centered_text.contains("Compact"));
        assert!(centered_text.contains("Hide"));

        // Mouse wheel over panel is captured and scrolls the list; wheel outside passes through.
        let inside_wheel = Pointer {
            kind: MouseKind::Other,
            col: centered_bounds.x() + 3,
            row: centered_bounds.y() + 4,
            pixel: None,
            button: 65,
        };
        let outside_wheel = Pointer {
            kind: MouseKind::Other,
            col: 1,
            row: 1,
            pixel: None,
            button: 65,
        };
        assert!(panel.captures_scroll(&inside_wheel));
        assert!(!panel.captures_scroll(&outside_wheel));
        panel.pointer(inside_wheel);
        grid.feed(&draw_alt(&mut panel, &mut screen));
        assert_ne!(panel.widget.state().active, ITEMS[0].1);

        // Keyboard Down + Enter selects the next item without leaking to the child.
        let after_wheel = panel.widget.state().active.clone();
        panel.intercept_input(
            InputChunk {
                raw: b"\x1b[B",
                key: Some(key(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Press)),
            },
            &cx,
            &mut forward,
        );
        panel.intercept_input(
            InputChunk {
                raw: b"\r",
                key: Some(key(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Press)),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());
        grid.feed(&draw_alt(&mut panel, &mut screen));
        assert_ne!(panel.widget.state().active, after_wheel);
        assert_eq!(
            panel.widget.state().picked.as_deref(),
            Some(panel.widget.state().active.as_str())
        );

        // Alt+M switches to compact top-right mode and erases the old centered frame cleanly.
        panel.intercept_input(
            InputChunk {
                raw: b"\x1bm",
                key: Some(key(
                    KeyCode::Char('m'),
                    KeyModifiers::ALT,
                    KeyEventKind::Press,
                )),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());
        grid.feed(&draw_alt(&mut panel, &mut screen));
        let compact_bounds = panel.bounds().expect("compact panel drawn");
        assert_eq!(compact_bounds.size(), (34, 10).into());
        assert_eq!(compact_bounds.pos(), (45, 1).into());
        let compact_text = grid.grid().contents();
        assert!(compact_text.contains("Center"));
        assert!(compact_text.contains("Hide"));
        // The underlying text outside the compact corner box must be restored cleanly.
        assert!(compact_text.contains("underlying codex tui line"));

        // Esc dismisses the panel, suppresses Esc release, and restores underlying cells.
        panel.intercept_input(
            InputChunk {
                raw: b"\x1b",
                key: Some(key(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Press)),
            },
            &cx,
            &mut forward,
        );
        panel.intercept_input(
            InputChunk {
                raw: b"\x1b[27;1:3u",
                key: Some(key(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Release)),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());
        grid.feed(&draw_alt(&mut panel, &mut screen));
        assert_eq!(panel.bounds(), None);
        assert_eq!(grid.grid().contents(), before);
    }
}
