//! Drive a real overlay session through a PTY, the way a terminal would.
//!
//! The test binary re-runs itself as the session process (see `session_child`)
//! and reads its output into a terminal emulator.
#![cfg(unix)]

use rsille_overlay::{
    AltScreenText, Anchor, MouseSharing, ScreenSupport, Session, SessionWaker, ShellEvent,
    WidgetOverlay,
};
use rsille_tui::prelude::{button, label, row, App, Widget};
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    time::{Duration, Instant},
};

const CHILD: &str = "RSILLE_OVERLAY_PTY_CHILD";

#[derive(Debug)]
enum Msg {
    Shell(String),
    Clear,
}

fn badge_view(log: &String) -> impl Widget<Msg> {
    row::<Msg>()
        .child(label(format!("[{log}]")).width(20))
        .child(button("x").on_click(|| Msg::Clear))
}

/// The session process. Does nothing unless started by `Terminal::spawn`.
#[test]
fn session_child() {
    let Some(mode) = std::env::var_os(CHILD) else {
        return;
    };
    if matches!(
        mode.to_str(),
        Some(
            "alt-text-allow"
                | "alt-text-split-sync"
                | "alt-text-deny"
                | "alt-text-origin"
                | "alt-text-no-restore"
                | "alt-text-spawn-allowed"
        )
    ) {
        use rsille_overlay::{Context, Overlay};
        use rsille_render::area::Area;

        struct TextProbe {
            painted: Option<Area>,
        }
        impl Overlay for TextProbe {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let support = match cx.support {
                    ScreenSupport::Primary => "PRIMARY",
                    ScreenSupport::Full => "FULL",
                    ScreenSupport::Partial => "PARTIAL",
                    ScreenSupport::Unsupported => "BAD",
                };
                let cur = if cx.cursor_visible { "V" } else { "H" };
                let loss = if cx.lossless_restore { "L" } else { "D" };
                let tag = format!("[{support}][{cur}][{loss}]");
                write!(out, "\x1b[1;1H{tag}")?;
                self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
        }
        let restore_text = mode != "alt-text-no-restore";
        let (policy, child) = match mode.to_str().unwrap() {
            "alt-text-split-sync" => (
                AltScreenText::Always,
                r#"
                    stty -echo
                    printf '\033[?1049h\033[3;1Hready'
                    read -r step
                    printf '\033[?2026h\033[3;1Hfirst'
                    read -r step
                    printf '\033[4;1Hsecond\033[?25;202'
                    read -r step
                    printf '6l'
                    read -r step
                    printf '\033[?20'
                    read -r step
                    printf '26h\033[5;1Hthird\033[?2026l'
                    read -r step
                    printf '\033[?2026h\033[6;1Hfourth\033[?2026l\033]0;split'
                    read -r step
                    printf ' title\007'
                    read -r step
                "#,
            ),
            "alt-text-allow" => (
                AltScreenText::allow(["sh"]),
                r#"
                    stty -echo
                    printf '\033[?1049h\033[3;1Hready'
                    read -r step1
                    (sleep 2 </dev/null >/dev/null 2>&1) &
                    bg=$!
                    printf '\033[?2026h\033[3;1Htyped\033[?2026l'
                    read -r step2
                    printf '\033[?25l\033[3;1Hink-mode'
                    read -r step3
                    printf '\033[?25h\033[3;1Hback-full'
                    read -r step4
                    printf '\033[4:3m\033[3;1Hcurly\033[0m'
                    read -r step5
                    printf '\033[2J\033[3;1Hclean'
                    read -r step6
                    printf '\033]8;;https://example.com\007\033[3;1Hlinked\033]8;;\007'
                    read -r step7
                    printf '\033[2J\033[3;1Hclean2'
                    read -r step8
                    cat
                    printf '\033[3;1Hafter-cat'
                    read -r step9
                    kill "$bg" 2>/dev/null || true
                    printf '\033[?1049l\r\nprimary-back\r\n'
                    read -r step10
                "#,
            ),
            "alt-text-deny" => (
                AltScreenText::allow(["codex"]),
                r#"
                    stty -echo
                    printf '\033[3;1Hon-primary'
                    read -r step1
                    printf '\033[?1049h\033[3;1Hnvim-sim'
                    read -r step2
                    printf '\033[?1049l\r\nback-primary\r\n'
                    read -r step3
                "#,
            ),
            "alt-text-no-restore" => (
                AltScreenText::Always,
                r#"
                    stty -echo
                    printf '\033[?1049h\033[3;1Hno-restore'
                    read -r step1
                    printf '\033[?25l\033[3;1Hcur-hidden'
                    read -r step2
                    printf '\033[?25h\033[3;1Hcur-shown'
                    read -r step3
                "#,
            ),
            "alt-text-spawn-allowed" => (
                AltScreenText::allow(["cat"]),
                r#"
                    stty -echo
                    printf '\033[?1049h\033[3;1Hsh-only'
                    read -r step1
                    cat
                    printf '\033[3;1Hsh-again'
                    read -r step2
                "#,
            ),
            _ => (
                AltScreenText::Always,
                r#"
                    stty -echo
                    printf '\033[?1049h\033[4;8r\033[?6hA'
                    read -r step1
                    printf 'B\033[1;3HC'
                    read -r step2
                "#,
            ),
        };
        let status = Session::new()
            .restore_text(restore_text)
            .alt_screen_text(policy)
            .command(["/bin/sh", "-c", child])
            .run(TextProbe { painted: None })
            .unwrap();
        std::process::exit(status);
    }
    if mode == "widget-damage" {
        let child = r#"
            stty -echo
            printf '\033[?1049hready'
            read -r line
            printf '\033[?2026h\033[1;1Hcounter\033[?2026l'
            read -r line
            printf '\033[?2026h\033[12;52Hoverlap\033[?2026l'
            read -r line
            printf '\033[2J\033[Hclear'
            read -r line
        "#;
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("badge"))
            .build();
        let status = Session::new()
            .alt_screen_text(AltScreenText::Always)
            .command(["/bin/sh", "-c", child])
            .run(WidgetOverlay::new(app, (8, 1)))
            .unwrap();
        std::process::exit(status);
    }
    if mode == "input-intercept" || mode == "input-intercept-history" || mode == "saved-cursor" {
        use rsille_overlay::{
            crossterm::event::{KeyCode, KeyEventKind, KeyModifiers},
            Context, InputChunk, InputContext, Overlay,
        };
        use rsille_render::area::Area;

        struct InterceptProbe {
            painted: Option<Area>,
            focused: bool,
            focus_resets: u32,
            paste_chunks: u32,
            keys: String,
            last_fg: String,
            swallow_alt_e_release: bool,
        }
        impl InterceptProbe {
            fn new() -> Self {
                Self {
                    painted: None,
                    focused: false,
                    focus_resets: 0,
                    paste_chunks: 0,
                    keys: String::new(),
                    last_fg: String::new(),
                    swallow_alt_e_release: false,
                }
            }
        }
        impl Overlay for InterceptProbe {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let tag = format!(
                    "[F:{} R:{} FG:{} P:{} K:{}]",
                    u8::from(self.focused),
                    self.focus_resets,
                    if self.last_fg.is_empty() {
                        cx.foreground.unwrap_or("none")
                    } else {
                        self.last_fg.as_str()
                    },
                    self.paste_chunks,
                    self.keys
                );
                write!(out, "\x1b[1;1H{tag}")?;
                self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
            fn intercept_input(
                &mut self,
                input: InputChunk<'_>,
                cx: &InputContext<'_>,
                forward: &mut Vec<u8>,
            ) {
                if cx.in_paste {
                    self.paste_chunks += 1;
                    forward.extend_from_slice(input.raw);
                    return;
                }
                if let Some(key) = input.key {
                    let is_alt_e = matches!(key.code, KeyCode::Char('e' | 'E'))
                        && key.modifiers.contains(KeyModifiers::ALT);
                    if is_alt_e {
                        match key.kind {
                            KeyEventKind::Press => {
                                self.focused = !self.focused;
                                self.last_fg = cx.foreground.unwrap_or("none").to_owned();
                                self.swallow_alt_e_release = true;
                                return;
                            }
                            KeyEventKind::Repeat | KeyEventKind::Release
                                if self.swallow_alt_e_release || self.focused =>
                            {
                                if key.kind == KeyEventKind::Release {
                                    self.swallow_alt_e_release = false;
                                }
                                return;
                            }
                            _ => {}
                        }
                    }
                    if self.focused {
                        if key.kind == KeyEventKind::Press {
                            match key.code {
                                KeyCode::Esc => {
                                    self.focused = false;
                                }
                                KeyCode::Char(c) => {
                                    self.keys.push(c);
                                }
                                KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    self.keys.push('E');
                                }
                                _ => {}
                            }
                        }
                        return;
                    }
                } else if self.focused {
                    return;
                }
                forward.extend_from_slice(input.raw);
            }
            fn focus_reset(&mut self) {
                self.focused = false;
                self.swallow_alt_e_release = false;
                self.focus_resets += 1;
            }
        }

        if mode == "saved-cursor" {
            let child = r#"
                stty -echo
                printf '\033[?1049h\033[4;1Hwaiting\0337'
                IFS= read -r line
                printf '\0338\033[5;1Hgot:%s' "$line"
                read -r done
            "#;
            let status = Session::new()
                .alt_screen_text(AltScreenText::Always)
                .command(["/bin/sh", "-c", child])
                .run(InterceptProbe::new())
                .unwrap();
            std::process::exit(status);
        }
        if mode == "input-intercept" {
            let child = r#"
                stty -echo
                printf '\033[?1049h\033[4;1HREADY\n'
                IFS= read -r step1
                printf '%s' "$step1" > "$HOME/step1"
                printf '\033[5;1HSTEP1_DONE\n'
                IFS= read -r step2
                printf '%s' "$step2" > "$HOME/step2"
                printf '\033[6;1HSTEP2_DONE\n'
                while [ ! -e "$HOME/spawn_cat" ]; do sleep 0.02; done
                cat > "$HOME/cat_in"
                printf '\033[7;1HAFTER_CAT\n'
                IFS= read -r never
            "#;
            let status = Session::new()
                .mouse(false)
                .alt_screen_text(AltScreenText::allow(["sh"]))
                .command(["/bin/sh", "-c", child])
                .run(InterceptProbe::new())
                .unwrap();
            std::process::exit(status);
        } else {
            let child = r#"
                stty -echo
                i=1
                while [ "$i" -le 30 ]; do printf 'row-%02d\n' "$i"; i=$((i+1)); done
                printf 'live>'
                IFS= read -r line
                printf '<%s>\n' "$line"
                IFS= read -r done
            "#;
            let status = Session::new()
                .mouse(true)
                .command(["/bin/sh", "-c", child])
                .run(InterceptProbe::new())
                .unwrap();
            std::process::exit(status);
        }
    }
    if mode == "alt-text-mouse" || mode == "alt-text-deny-mouse" || mode == "kitty-only-mouse" {
        use rsille_overlay::{Context, MouseKind, Overlay, Pointer};
        use rsille_render::area::Area;

        struct MouseProbeOverlay {
            painted: Option<Area>,
            dirty: bool,
            presses: u32,
            drags: u32,
            releases: u32,
            vscroll: u32,
            hscroll: u32,
            passed: u32,
            resets: u32,
        }
        impl MouseProbeOverlay {
            fn new() -> Self {
                Self {
                    painted: None,
                    dirty: true,
                    presses: 0,
                    drags: 0,
                    releases: 0,
                    vscroll: 0,
                    hscroll: 0,
                    passed: 0,
                    resets: 0,
                }
            }
            fn in_box(p: &Pointer) -> bool {
                (1..=20).contains(&p.col) && (1..=2).contains(&p.row)
            }
        }
        impl Overlay for MouseProbeOverlay {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let tag = format!(
                    "[p{}d{}r{}v{}h{}x{}z{}]",
                    self.presses,
                    self.drags,
                    self.releases,
                    self.vscroll,
                    self.hscroll,
                    self.passed,
                    self.resets
                );
                write!(out, "\x1b[1;1H{tag}")?;
                self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                self.dirty = false;
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
            fn wake_at(&mut self, now: Instant) -> Option<Instant> {
                self.dirty.then_some(now)
            }
            fn hit(&self, p: &Pointer) -> bool {
                self.painted.is_some() && Self::in_box(p)
            }
            fn captures_scroll(&self, p: &Pointer) -> bool {
                self.hit(p)
            }
            fn pointer(&mut self, p: Pointer) {
                if p.scroll().is_some() {
                    self.vscroll += 1;
                    self.dirty = true;
                } else if p.horizontal_scroll().is_some() {
                    self.hscroll += 1;
                    self.dirty = true;
                } else {
                    match p.kind {
                        MouseKind::LeftPress => {
                            self.presses += 1;
                            self.dirty = true;
                        }
                        MouseKind::LeftDrag => {
                            self.drags += 1;
                            self.dirty = true;
                        }
                        MouseKind::LeftRelease => {
                            self.releases += 1;
                            self.dirty = true;
                        }
                        _ => {}
                    }
                }
            }
            fn pointer_passed(&mut self, _p: Pointer) {
                self.passed += 1;
                self.dirty = true;
            }
            fn pointer_reset(&mut self) {
                self.resets += 1;
                self.dirty = true;
            }
        }

        let (policy, sharing, child) = match mode.to_str().unwrap() {
            "alt-text-mouse" => (
                AltScreenText::allow(["sh"]),
                MouseSharing::SupportedScreens,
                r#"
                    stty -echo
                    printf '\033[?1049h\033[?1002h\033[?1006h\033[4;1HREADY\n'
                    IFS= read -r step1
                    printf '%s' "$step1" > "$HOME/step1"
                    printf '\033[5;1HSTEP1_DONE\n'
                    IFS= read -r go_cat
                    cat > "$HOME/cat_in"
                    printf '\033[6;1HAFTER_CAT\n'
                    IFS= read -r finish
                    printf '\033[?1002l\033[?1006l\033[?1049l\r\nPRIMARY_DONE\r\n'
                    IFS= read -r done
                "#,
            ),
            "alt-text-deny-mouse" => (
                AltScreenText::allow(["codex"]),
                MouseSharing::SupportedScreens,
                r#"
                    stty -echo
                    printf '\033[3;1HON_PRIMARY\n'
                    IFS= read -r step1
                    printf '\033[?1049h\033[3;1HON_ALT\n'
                    IFS= read -r step2
                    printf '\033[?1049l\r\nBACK_PRIMARY\r\n'
                    IFS= read -r step3
                "#,
            ),
            _ => (
                AltScreenText::Disabled,
                MouseSharing::KittyOnly,
                r#"
                    stty -echo
                    printf '\033[3;1HREADY_KO\n'
                    IFS= read -r step1
                    printf '\033[?1000h\033[?1006h\033[4;1HCHILD_MOUSE_ON\n'
                    IFS= read -r raw_mouse
                    printf '%s' "$raw_mouse" > "$HOME/ko_mouse"
                    printf '\033[?1000l\033[?1006l\033[5;1HCHILD_MOUSE_OFF\n'
                    IFS= read -r done
                "#,
            ),
        };
        let status = Session::new()
            .mouse(true)
            .mouse_sharing(sharing)
            .alt_screen_text(policy)
            .command(["/bin/sh", "-c", child])
            .run(MouseProbeOverlay::new())
            .unwrap();
        std::process::exit(status);
    }
    if mode == "primary-foreground" {
        use rsille_overlay::{Context, Overlay};
        use rsille_render::area::Area;

        struct ForegroundProbeOverlay {
            painted: Option<Area>,
        }
        impl Overlay for ForegroundProbeOverlay {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let fg = cx.foreground.unwrap_or("none");
                let tag = format!("[FG:{fg}]");
                let col0 = cx.cols.saturating_sub(tag.len() as u16);
                write!(out, "\x1b[1;{}H{tag}", col0 + 1)?;
                self.painted = Some(Area::new((col0, 0).into(), (tag.len() as u16, 1).into()));
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
        }
        let status = Session::new()
            .run(ForegroundProbeOverlay { painted: None })
            .unwrap();
        std::process::exit(status);
    }
    if mode == "focused-input" || mode == "lossless-no-restore" {
        use rsille_overlay::WidgetScreenPolicy;
        use rsille_tui::prelude::text_input;
        let app = App::new(String::new())
            .update(|value: &mut String, next: String, _| *value = next)
            .view(|value: &String| text_input().value(value.as_str()).on_change(|v| v))
            .build();
        let mut widget = WidgetOverlay::new(app, (24, 3))
            .screen_policy(WidgetScreenPolicy::LosslessOnly)
            .anchor(Anchor::TopLeft)
            .margin(0, 0);
        widget.set_focused(true);
        let child = r#"
            stty -echo
            printf '\033[2;3HBENEATH\033[5;1Hready'
            IFS= read -r line
            printf '\033[6;1Hchild:%s' "$line"
            read -r never
        "#;
        let status = Session::new()
            .mouse(true)
            .restore_text(mode == "focused-input")
            .command(["/bin/sh", "-c", child])
            .run(widget)
            .unwrap();
        std::process::exit(status);
    }
    if mode == "detach-disabled" || mode == "detach-custom" {
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("idle"))
            .build();
        let child = r#"
            stty -echo
            printf 'ready'
            IFS= read -r line
            printf '%s' "$line" > "$HOME/keys"
            printf '\033[2;1Hreceived'
            read -r done
        "#;
        let status = Session::new()
            .detach_key((mode == "detach-custom").then_some(b'!'))
            .command(["/bin/sh", "-c", child])
            .run(WidgetOverlay::new(app, (8, 1)))
            .unwrap();
        std::process::exit(status);
    }
    if mode == "detach-modes" || mode == "detach-focused" {
        let child = r#"
            stty -echo
            printf '\033[>1u\033[?1049h\033[>5u\033[?25l\033[?1004h\033[?2004h\033[>4;2m\033[?7l\033[?1;2031h\033=\033[2;1Harmed\033(0'
            read -r never
        "#;
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("badge"))
            .build();
        let mut widget = WidgetOverlay::new(app, (8, 1));
        let mut session = Session::new();
        if mode == "detach-focused" {
            widget.set_focused(true);
            session = session.alt_screen_text(AltScreenText::Always);
        }
        let status = session
            .command(["/bin/sh", "-c", child])
            .run(widget)
            .unwrap();
        std::process::exit(status);
    }
    if mode == "kitty-alt-sync" || mode == "kitty-foreground-sync" {
        use rsille_overlay::{CellPixels, Context, InlineRasterSession, Overlay};

        struct ProbeOverlay {
            uploaded: bool,
            dirty: bool,
            placements_dirty: bool,
        }
        impl Overlay for ProbeOverlay {
            fn draw(&mut self, _cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                if !self.uploaded || self.dirty {
                    out.extend_from_slice(b"\x1b_Ga=t,q=2;AA==\x1b\\\x1b_Ga=p,q=2\x1b\\");
                    self.uploaded = true;
                    self.dirty = false;
                    self.placements_dirty = false;
                } else {
                    self.restore_placements(out)?;
                }
                Ok(())
            }
            fn restore_placements(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
                if self.uploaded && self.dirty {
                    out.extend_from_slice(b"\x1b_Ga=t,q=2;AQ==\x1b\\");
                    self.dirty = false;
                    self.placements_dirty = true;
                }
                if self.placements_dirty && self.uploaded {
                    out.extend_from_slice(b"\x1b_Ga=p,q=2\x1b\\");
                    self.placements_dirty = false;
                }
                Ok(())
            }
            fn hide(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) {
                self.uploaded = false;
                self.dirty = true;
                self.placements_dirty = false;
            }
            fn invalidate(&mut self) {
                self.dirty = true;
            }
            fn invalidate_placements(&mut self) {
                self.placements_dirty = true;
            }
        }
        let child = r#"
            stty -echo
            printf '\033[?1049h\033[1;1Hready'
            read -r step1
            printf '\033[?2026h\033[2J\033[1;1Hcleared\033[?2026l'
            read -r step2
            printf '\033_Ga=d,d=A\033\\\033[1;1Hdeleted'
            read -r step3
        "#;
        let status = Session::new()
            .prioritize_child_io(mode == "kitty-foreground-sync")
            .raster_session(InlineRasterSession::Kitty(CellPixels {
                width: 8,
                height: 16,
            }))
            .command(["/bin/sh", "-c", child])
            .run(ProbeOverlay {
                uploaded: false,
                dirty: true,
                placements_dirty: false,
            })
            .unwrap();
        std::process::exit(status);
    }
    if mode == "kitty-screen-switch" {
        use rsille_overlay::{CellPixels, InlineRasterSession, Stack};

        let counter = App::new(0)
            .update(|n, (), _| *n += 1)
            .view(|n| button(format!("count={n}")).on_click(|| ()))
            .build();
        let marker = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("marker"))
            .build();
        let layers = Stack::new()
            .push(WidgetOverlay::new(counter, (12, 1)).primary_screen_only())
            .push(WidgetOverlay::new(marker, (6, 1)).anchor(Anchor::TopLeft));
        let child = r#"
            stty -echo
            read -r start
            printf '\033[?1049h\033[?1000h\033[?1006h\033[3;1Halt-child'
            IFS= read -r click
            [ "$click" = "$(printf '\033[<0;56;12M\033[<0;56;12m')" ] || exit 3
            printf '\033[?1000l\033[?1006l\033[?1049l\r\nmouse-delivered\r\n'
            read -r finish
        "#;
        let status = Session::new()
            .raster_session(InlineRasterSession::Kitty(CellPixels {
                width: 8,
                height: 16,
            }))
            .command(["/bin/sh", "-c", child])
            .mouse(true)
            .run(layers)
            .unwrap();
        std::process::exit(status);
    }
    if mode == "history" || mode == "history-alt" || mode == "history-kitty" {
        use rsille_overlay::{CellPixels, InlineRasterSession};
        let child = r#"
            stty -echo
            i=1
            while [ "$i" -le 30 ]; do printf 'row-%02d\n' "$i"; i=$((i+1)); done
            printf 'live>'
            while [ ! -e "$HOME/continue" ]; do sleep 0.02; done
            printf '\033]0;split-title'
            while [ ! -e "$HOME/finish-title" ]; do sleep 0.02; done
            printf ' complete\007\nbackground\n'
            IFS= read -r line
            printf '<%s>\n' "$line"
            IFS= read -r done
        "#;
        let mut session = Session::new().mouse(true).alt_screen(mode == "history-alt");
        if mode == "history-kitty" {
            session = session.raster_session(InlineRasterSession::Kitty(CellPixels {
                width: 8,
                height: 16,
            }));
        }
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("badge"))
            .build();
        let status = session
            .command(["/bin/sh", "-c", child])
            .run(WidgetOverlay::new(app, (8, 1)))
            .unwrap();
        std::process::exit(status);
    }
    if mode == "env-direct" {
        let child = r#"
            stty -echo
            dup=$(env | grep -c '^OVERRIDE_ME=')
            printf 'sock=%s sess=%s over=%s dup=%s xdg=%s temp=%s back=%s term=%s\n' \
                "$OVERLAY_IPC_SOCK" \
                "$OVERLAY_SESSION_ID" \
                "$OVERRIDE_ME" \
                "$dup" \
                "${XDG_DATA_HOME-unset}" \
                "${TEMP_VAR-unset}" \
                "$RESTORE_ME" \
                "$TERM"
            read -r done
        "#;
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("env"))
            .build();
        let status = Session::new()
            .command(["/bin/sh", "-c", child])
            .env("OVERLAY_IPC_SOCK", "/tmp/sock-1")
            .envs([("OVERLAY_SESSION_ID", "sess-42"), ("OVERRIDE_ME", "first")])
            .env("OVERRIDE_ME", "second")
            .env_remove("XDG_DATA_HOME")
            .env("TEMP_VAR", "transient")
            .env_remove("TEMP_VAR")
            .env_remove("RESTORE_ME")
            .env("RESTORE_ME", "back")
            .run(WidgetOverlay::new(app, (5, 1)))
            .unwrap();
        std::process::exit(status);
    }
    if mode == "env-path" {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let search_path =
            std::env::join_paths([home.join("bad_bin"), home.join("good_bin")]).unwrap();
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("path"))
            .build();
        let status = Session::new()
            .command([
                "rsille-path-sh",
                "-c",
                r#"stty -echo; printf 'argv0=<%s> sock=<%s>\n' "$0" "$OVERLAY_IPC_SOCK"; read -r done"#,
            ])
            .env("PATH", search_path)
            .env("OVERLAY_IPC_SOCK", "/tmp/path-test.sock")
            .run(WidgetOverlay::new(app, (6, 1)))
            .unwrap();
        std::process::exit(status);
    }
    if mode == "env-zsh" {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let app = App::new(String::new())
            .update(|log: &mut String, msg, _ctx| match msg {
                Msg::Shell(event) => *log = event,
                Msg::Clear => log.clear(),
            })
            .view(badge_view)
            .build();
        let mut line = String::new();
        let overlay = WidgetOverlay::new(app, (24, 1))
            .anchor(Anchor::TopRight)
            .on_shell(move |event| match event {
                ShellEvent::Exec(exec) => {
                    line = exec.to_owned();
                    None
                }
                ShellEvent::Done(status) => Some(Msg::Shell(format!("{status} {line}"))),
                _ => None,
            });
        let status = Session::new()
            .mouse(true)
            .env("OVERLAY_IPC_SOCK", "/tmp/zsh.sock")
            .env("ZDOTDIR", home.join("custom-zdot"))
            .env_remove("XDG_DATA_HOME")
            .run(overlay)
            .unwrap();
        std::process::exit(status);
    }
    if mode == "widget-input" {
        let (tx, rx) = std::sync::mpsc::channel();
        let app = App::new(())
            .update(move |_, (), _| tx.send(b"yes, continue".to_vec()).unwrap())
            .view(|_| button("Yes").on_click(|| ()))
            .build();
        let status = Session::new()
            .command([
                "/bin/sh",
                "-c",
                "read -r line && printf '<%s>\\n' \"$line\"",
            ])
            .mouse(true)
            .run_with_input(WidgetOverlay::new(app, (7, 1)), rx)
            .unwrap();
        std::process::exit(status);
    }
    if mode == "waker-latency" {
        use rsille_overlay::{Context, Overlay};
        use rsille_render::area::Area;
        use std::sync::{mpsc, Arc, Mutex};

        struct WakerLatencyOverlay {
            label: Arc<Mutex<String>>,
            drawn: mpsc::Sender<String>,
            output: mpsc::Sender<String>,
            last_drawn: String,
            painted: Option<Area>,
        }
        impl Overlay for WakerLatencyOverlay {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                let current = self.label.lock().unwrap().clone();
                if current != self.last_drawn || self.painted.is_none() {
                    self.hide(cx, out);
                    let tag = format!("[{current}]");
                    write!(out, "\x1b[1;1H{tag}")?;
                    self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                    if current != self.last_drawn {
                        self.last_drawn = current.clone();
                        let _ = self.drawn.send(current);
                    }
                }
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
            fn output(&mut self, bytes: &[u8], _cx: &mut Context<'_>) {
                let _ = self
                    .output
                    .send(String::from_utf8_lossy(bytes).into_owned());
            }
        }

        let waker = SessionWaker::new();
        let label = Arc::new(Mutex::new("INIT".to_owned()));
        let (drawn_tx, drawn_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel::<String>();

        let bg_waker = waker.clone();
        let bg_label = Arc::clone(&label);
        let bg = std::thread::spawn(move || {
            while drawn_rx.recv_timeout(Duration::from_secs(5)).unwrap() != "INIT" {}
            let mut seen = String::new();
            while !seen.contains("READY") {
                seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
            }
            // Start mid-tick (TICK = 100ms) and run 5 sequential wake rounds.
            std::thread::sleep(Duration::from_millis(15));
            let mut total = Duration::ZERO;
            let mut max = Duration::ZERO;
            for round in 1..=5 {
                let tag = format!("WAKE-{round}");
                let start = Instant::now();
                *bg_label.lock().unwrap() = tag.clone();
                bg_waker.wake();
                while drawn_rx.recv_timeout(Duration::from_secs(5)).unwrap() != tag {}
                let elapsed = start.elapsed();
                total += elapsed;
                max = max.max(elapsed);
                std::thread::sleep(Duration::from_millis(10));
            }
            let summary = format!("OK:{}:{}", total.as_millis(), max.as_millis());
            *bg_label.lock().unwrap() = summary;
            bg_waker.wake();
        });

        let status = Session::new()
            .waker(waker)
            .command([
                "/bin/sh",
                "-c",
                "stty -echo; printf '\\033[3;1HREADY'; read -r done",
            ])
            .run(WakerLatencyOverlay {
                label,
                drawn: drawn_tx,
                output: out_tx,
                last_drawn: String::new(),
                painted: None,
            })
            .unwrap();
        bg.join().unwrap();
        std::process::exit(status);
    }
    if mode == "waker-deferred" {
        use rsille_overlay::{Context, Overlay};
        use rsille_render::area::Area;
        use std::sync::{mpsc, Arc, Mutex};

        struct DeferredWakerOverlay {
            label: Arc<Mutex<String>>,
            output: mpsc::Sender<String>,
            painted: Option<Area>,
        }
        impl Overlay for DeferredWakerOverlay {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let current = self.label.lock().unwrap().clone();
                let tag = format!("[W:{current}]");
                write!(out, "\x1b[1;1H{tag}")?;
                self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
            fn output(&mut self, bytes: &[u8], _cx: &mut Context<'_>) {
                let _ = self
                    .output
                    .send(String::from_utf8_lossy(bytes).into_owned());
            }
        }

        let waker = SessionWaker::new();
        let label = Arc::new(Mutex::new("PRE".to_owned()));
        // Calling wake() before Session::run() must not be lost.
        waker.wake();
        let (out_tx, out_rx) = mpsc::channel::<String>();
        let bg_waker = waker.clone();
        let bg_label = Arc::clone(&label);
        let bg = std::thread::spawn(move || {
            let mut seen = String::new();
            while !seen.contains("sync-open") {
                seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
            }
            std::thread::sleep(Duration::from_millis(5));
            *bg_label.lock().unwrap() = "SYNC".to_owned();
            bg_waker.wake();

            while !seen.contains("alt-open") {
                seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
            }
            std::thread::sleep(Duration::from_millis(5));
            *bg_label.lock().unwrap() = "ALT".to_owned();
            bg_waker.wake();
        });

        let child = r#"
            stty -echo
            printf '\033[3;1Hready'
            read -r step1
            printf '\033[?2026h\033[3;1Hsync-open'
            read -r step2
            printf '\033[3;1Hsync-closed\033[?2026l'
            read -r step3
            printf '\033[?1049h\033[3;1Halt-open'
            read -r step4
            printf '\033[?1049l\033[3;1Hprimary-again'
            read -r step5
        "#;
        let status = Session::new()
            .waker(waker)
            .command(["/bin/sh", "-c", child])
            .run(DeferredWakerOverlay {
                label,
                output: out_tx,
                painted: None,
            })
            .unwrap();
        bg.join().unwrap();
        std::process::exit(status);
    }
    if mode == "waker-input" {
        use rsille_overlay::{Context, Overlay};
        use rsille_render::area::Area;
        use std::sync::{mpsc, Arc, Mutex};

        struct WakerInputOverlay {
            label: Arc<Mutex<String>>,
            output: mpsc::Sender<String>,
            painted: Option<Area>,
        }
        impl Overlay for WakerInputOverlay {
            fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> std::io::Result<()> {
                self.hide(cx, out);
                let current = self.label.lock().unwrap().clone();
                let tag = format!("[{current}]");
                write!(out, "\x1b[1;1H{tag}")?;
                self.painted = Some(Area::new((0, 0).into(), (tag.len() as u16, 1).into()));
                Ok(())
            }
            fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
                if let Some(area) = self.painted.take() {
                    cx.erase(area, out);
                }
            }
            fn output(&mut self, bytes: &[u8], _cx: &mut Context<'_>) {
                let _ = self
                    .output
                    .send(String::from_utf8_lossy(bytes).into_owned());
            }
        }

        let waker = SessionWaker::new();
        let label = Arc::new(Mutex::new("WAIT".to_owned()));
        let (out_tx, out_rx) = mpsc::channel::<String>();
        let (input_tx, input_rx) = mpsc::channel();

        let bg_waker = waker.clone();
        let bg_label = Arc::clone(&label);
        let bg = std::thread::spawn(move || {
            let mut seen = String::new();
            while !seen.contains("READY") {
                seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
            }
            std::thread::sleep(Duration::from_millis(15));
            let mut total = Duration::ZERO;
            for round in 1..=4 {
                let start = Instant::now();
                input_tx
                    .send(format!("ping-{round}\n").into_bytes())
                    .unwrap();
                bg_waker.wake();
                let expected = format!("<ping-{round}>");
                while !seen.contains(&expected) {
                    seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
                }
                total += start.elapsed();
                std::thread::sleep(Duration::from_millis(10));
            }
            *bg_label.lock().unwrap() = format!("INPUT_OK:{}", total.as_millis());
            bg_waker.wake();
        });

        let child = r#"
            stty -echo
            printf '\033[3;1HREADY\n'
            i=0
            while [ "$i" -lt 4 ]; do
                IFS= read -r line || exit 1
                printf '<%s>\n' "$line"
                i=$((i + 1))
            done
            read -r done
        "#;
        let status = Session::new()
            .waker(waker)
            .command(["/bin/sh", "-c", child])
            .run_with_input(
                WakerInputOverlay {
                    label,
                    output: out_tx,
                    painted: None,
                },
                input_rx,
            )
            .unwrap();
        bg.join().unwrap();
        std::process::exit(status);
    }
    // Shows "<status> <command line>" for the last command.
    let app = App::new(String::new())
        .update(|log: &mut String, msg, _ctx| match msg {
            Msg::Shell(event) => *log = event,
            Msg::Clear => log.clear(),
        })
        .view(badge_view)
        .build();
    let mut line = String::new();
    let overlay = WidgetOverlay::new(app, (24, 1))
        .anchor(Anchor::TopRight)
        .on_shell(move |event| match event {
            ShellEvent::Exec(exec) => {
                line = exec.to_owned();
                None
            }
            ShellEvent::Done(status) => Some(Msg::Shell(format!("{status} {line}"))),
            _ => None,
        });
    let mut session = Session::new().mouse(true);
    if mode == "cat" {
        session = session.command(["cat"]);
    }
    let status = session.run(overlay).unwrap();
    std::process::exit(status);
}

struct Terminal {
    master: File,
    grid: vt100::Parser,
    raw: Vec<u8>,
    pid: i32,
}

impl Terminal {
    fn spawn(mode: &str, shell: &str, home: &std::path::Path) -> Self {
        let exe = CString::new(std::env::current_exe().unwrap().as_os_str().as_bytes()).unwrap();
        let args = [
            exe.clone(),
            CString::new("--exact").unwrap(),
            CString::new("session_child").unwrap(),
            CString::new("--nocapture").unwrap(),
        ];
        let mut argv: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        let env = [
            format!("{CHILD}={mode}"),
            format!("SHELL={shell}"),
            format!("HOME={}", home.display()),
            format!("XDG_CONFIG_HOME={}", home.display()),
            format!("XDG_DATA_HOME={}", home.display()),
            format!("PATH={}", std::env::var("PATH").unwrap()),
            "TERM=xterm-256color".into(),
        ]
        .map(|v| CString::new(v).unwrap());
        let mut envp: Vec<_> = env.iter().map(|v| v.as_ptr()).collect();
        envp.push(std::ptr::null());
        let mut size = libc::winsize {
            ws_row: 12,
            ws_col: 60,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut fd = -1;
        let pid = unsafe {
            libc::forkpty(
                &mut fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                libc::execve(exe.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        Self {
            master: unsafe { File::from_raw_fd(fd) },
            grid: vt100::Parser::new(12.try_into().unwrap(), 60.try_into().unwrap(), 0),
            raw: Vec::new(),
            pid,
        }
    }

    fn pump(&mut self) {
        let mut buffer = [0; 8192];
        loop {
            match self.master.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let previous = self.raw.len();
                    self.raw.extend_from_slice(&buffer[..n]);
                    self.grid.process(&buffer[..n]);
                    // fish ends its startup probes with DA1 and waits for the
                    // terminal's reply before displaying the first prompt.
                    for query in [b"\x1b[0c".as_slice(), b"\x1b[c"] {
                        let start = previous.saturating_sub(query.len() - 1);
                        if self.raw[start..].windows(query.len()).any(|s| s == query) {
                            self.master.write_all(b"\x1b[?62;4c").unwrap();
                        }
                    }
                }
            }
        }
    }

    fn contents(&self) -> String {
        self.grid.screen().contents()
    }

    fn wait_for(&mut self, what: &str, test: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            self.pump();
            if test(&self.contents()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}; screen:\n{}", self.contents());
    }

    fn wait_raw(&mut self, needle: &[u8]) {
        self.wait_raw_since(0, needle);
    }

    fn wait_raw_since(&mut self, offset: usize, needle: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            self.pump();
            if self.raw[offset..]
                .windows(needle.len())
                .any(|w| w == needle)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "timed out waiting for {:?}; raw={:?}",
            String::from_utf8_lossy(needle),
            String::from_utf8_lossy(&self.raw)
        );
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        assert_eq!(
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) },
            0
        );
        self.grid
            .set_size(rows.try_into().unwrap(), cols.try_into().unwrap());
    }

    fn row(&self, row: u16) -> String {
        self.grid.screen().contents_between(row, 0, row, 60)
    }

    fn exit_status(&mut self) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut status = 0;
        while Instant::now() < deadline {
            self.pump();
            if unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) } == self.pid {
                return libc::WEXITSTATUS(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
        panic!("session did not exit; screen:\n{}", self.contents());
    }
}

fn find(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
}

/// Run a shell under the badge overlay and check its events, clicks and output.
fn check_shell(
    name: &str,
    status: &str,
    configure: impl FnOnce(&std::path::Path),
) -> Option<tempfile::TempDir> {
    let Some(shell) = find(name) else {
        eprintln!("{name} not installed; skipping");
        return None;
    };
    let home = tempfile::tempdir().unwrap();
    configure(home.path());
    let mut term = Terminal::spawn("shell", &shell, home.path());
    term.wait_for("the badge", |s| s.contains("[]"));
    term.wait_for("a prompt", |s| s.contains("$ "));

    term.send(b"echo  hi\r");
    term.wait_for("the command result", |s| s.contains("[0 echo  hi]"));
    // An empty line runs nothing and reports nothing.
    term.send(b"\r");
    term.send(b"false\r");
    // The PTY can split a single synchronized paint between the status
    // text and its button, even in the middle of an SGR sequence.
    term.wait_for("the failure and its button on row 1", |s| {
        s.lines()
            .next()
            .is_some_and(|row| row.contains("[1 false]") && row.contains(" x "))
    });

    // The badge sits on row 1, right-aligned with one column of margin. Click its `x`.
    let col = term.row(0).find(" x ").expect("button") as u16 + 2;
    term.send(format!("\x1b[<0;{col};1M\x1b[<0;{col};1m").as_bytes());
    term.wait_for("the badge to clear", |s| s.contains("[]"));

    // The click was not typed into the shell, and the shell output is intact.
    term.send(format!("echo still-{status}\r").as_bytes());
    term.wait_for("the echo", |s| s.contains("\nstill-1"));
    assert!(term.contents().contains("\nhi\n"), "{}", term.contents());
    term.send(b"exit\r");
    assert_eq!(term.exit_status(), 0);
    Some(home)
}

#[test]
fn fish_commands_reach_widgets_and_clicks_stay_out_of_the_shell() {
    check_shell("fish", "$status", |home| {
        std::fs::create_dir_all(home.join("fish")).unwrap();
        std::fs::write(
            home.join("fish/config.fish"),
            "set -g fish_greeting\nfunction fish_prompt; echo -n '$ '; end\n",
        )
        .unwrap();
    });
}

#[test]
fn bash_commands_reach_widgets_and_clicks_stay_out_of_the_shell() {
    let home = check_shell("bash", "$?", |home| {
        // The user's own PROMPT_COMMAND still runs, and still sees the last status.
        std::fs::write(
            home.join(".bashrc"),
            "PS1='$ '\nPROMPT_COMMAND='echo \"$?\" > ~/status'\n",
        )
        .unwrap();
    });
    if let Some(home) = home {
        // The user's PROMPT_COMMAND kept running and saw the last command's status.
        let status = std::fs::read_to_string(home.path().join("status")).unwrap();
        assert_eq!(status.trim(), "0");
    }
}

#[test]
fn zsh_commands_reach_widgets_and_clicks_stay_out_of_the_shell() {
    check_shell("zsh", "$?", |home| {
        std::fs::write(home.join(".zshrc"), "PROMPT='$ '\n").unwrap();
    });
}

#[test]
fn widget_input_reaches_the_child_without_submitting_the_line() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("widget-input", "/bin/sh", home.path());
    term.wait_for("the button", |s| s.contains("Yes"));
    term.send(b"prefix-\x1b[<0;56;12M\x1b[<0;56;12m");
    term.wait_for("the typed text", |s| s.contains("prefix-yes, continue"));
    term.send(b"-suffix\r");
    term.wait_for("the submitted line", |s| {
        s.contains("<prefix-yes, continue-suffix>")
    });
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn primary_screen_only_widget_hides_and_relinquishes_clicks_in_a_kitty_session() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("kitty-screen-switch", "/bin/sh", home.path());
    let click = b"\x1b[<0;56;12M\x1b[<0;56;12m";
    term.wait_for("the primary widget", |s| s.contains("count=0"));
    term.send(click);
    term.wait_for("the changed state", |s| s.contains("count=1"));
    term.send(b"\r");
    // The other layer repainting proves the Kitty alternate-screen draw ran.
    term.wait_for("only the unrestricted layer", |s| {
        s.contains("alt-child") && s.contains("marker") && !s.contains("count=")
    });
    term.send(click);
    term.send(b"\r");
    term.wait_for("the restored primary widget", |s| {
        s.contains("mouse-delivered") && s.contains("count=1")
    });
    term.send(click);
    term.wait_for("the restored hit target", |s| s.contains("count=2"));
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn shell_wheel_reads_history_while_output_arrives_and_typing_returns_live() {
    for mode in ["history", "history-alt", "history-kitty"] {
        let home = tempfile::tempdir().unwrap();
        let mut term = Terminal::spawn(mode, "/bin/sh", home.path());
        term.wait_for("live prompt", |s| {
            s.contains("live>") && s.contains("badge")
        });
        let up = b"\x1b[<64;2;3M";
        let down = b"\x1b[<65;2;3M";
        // The badge occupies the bottom right; only the wheel outside it pages.
        term.send(b"\x1b[<64;56;12M");
        term.send(up);
        term.wait_for("three earlier lines", |s| {
            s.starts_with("row-17\n") && !s.contains("live>")
        });
        term.send(down);
        term.wait_for("live screen", |s| {
            s.starts_with("row-20\n") && s.contains("live>") && s.contains("badge")
        });
        term.send(&up.repeat(40));
        term.wait_for("oldest line", |s| s.starts_with("row-01\n"));
        std::fs::write(home.path().join("continue"), "").unwrap();
        term.wait_raw(b"split-title");
        std::fs::write(home.path().join("finish-title"), "").unwrap();
        term.wait_raw(b"split-title complete\x07");
        term.wait_raw(b"background");
        term.wait_for("anchored history after background output", |s| {
            s.starts_with("row-01\n")
        });
        term.send(down);
        term.wait_for("scroll from oldest line", |s| s.starts_with("row-04\n"));
        term.send(b"hello\r");
        term.wait_for("input and background output", |s| {
            s.contains("<hello>") && s.contains("background")
        });
        term.send(&up.repeat(40));
        term.wait_for("history before detaching", |s| s.starts_with("row-01\n"));
        term.send(b"\x1d");
        assert_eq!(term.exit_status(), 0);
        assert!(!term.grid.screen().alternate_screen());
        if mode != "history-alt" {
            assert!(term.contents().contains("<hello>"));
        }
    }
}

#[test]
fn direct_commands_keep_their_output_and_exit_status() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("cat", "/bin/sh", home.path());
    term.wait_for("the badge", |s| s.contains("[]"));
    // Text written under the badge's row is put back when the badge moves off it.
    term.send(b"0123456789012345678901234567890123456789012345678901234567\r");
    term.wait_for("the echo", |s| s.matches("0123456789").count() >= 2);
    let first = term.row(0);
    assert!(first.contains("[]"), "{first:?}");
    // End of input: cat exits 0, and the session reports it.
    term.send(b"\x04");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn kitty_alt_screen_clear_replaces_inside_sync_and_graphics_delete_reuploads() {
    check_kitty_sync("kitty-alt-sync");
}

#[test]
fn kitty_foreground_io_repairs_a_clear_before_the_child_sync_ends() {
    check_kitty_sync("kitty-foreground-sync");
}

fn check_kitty_sync(mode: &str) {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn(mode, "/bin/sh", home.path());
    term.wait_for("ready", |s| s.contains("ready"));
    // Wait for the initial upload/placement emitted AFTER switching to the alternate screen.
    let wait_after = |term: &mut Terminal, after: &[u8], needle: &[u8]| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            term.pump();
            if let Some(pos) = term.raw.windows(after.len()).position(|w| w == after) {
                if term.raw[pos + after.len()..]
                    .windows(needle.len())
                    .any(|w| w == needle)
                {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "timed out waiting for {:?} after {:?}; raw={:?}",
            String::from_utf8_lossy(needle),
            String::from_utf8_lossy(after),
            String::from_utf8_lossy(&term.raw)
        );
    };
    wait_after(
        &mut term,
        b"ready",
        b"\x1b_Ga=t,q=2;AA==\x1b\\\x1b_Ga=p,q=2\x1b\\",
    );
    term.raw.clear();

    // The repair must be visible in the same update as the clear.
    term.send(b"\r");
    term.wait_raw(b"\x1b[?2026l");
    let wire = String::from_utf8_lossy(&term.raw);
    let cleared = wire.find("cleared").expect("child output");
    let place = wire[cleared..]
        .find("\x1b_Ga=p,q=2\x1b\\")
        .expect("placement refreshed");
    let sync_end = wire[cleared..].find("\x1b[?2026l").expect("sync closed");
    assert!(place < sync_end, "placement must precede ?2026l: {wire:?}");
    if mode == "kitty-foreground-sync" {
        assert!(wire[cleared..cleared + place].contains("a=t,q=2;AQ=="));
    } else {
        assert!(
            !wire[cleared..].contains("a=t,"),
            "unexpected re-upload: {wire:?}"
        );
    }
    term.raw.clear();

    // Child Kitty graphics delete: overlay must perform a full re-upload.
    term.send(b"\r");
    term.wait_raw(b"\x1b_Ga=t,q=2;");
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_text_allowlist_tracks_full_partial_and_hides_for_disallowed_child() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-allow", "/bin/sh", home.path());
    term.wait_for("initial full support on allowed alt screen", |s| {
        s.contains("ready") && s.contains("[FULL][V][L]")
    });

    // Piped background child must NOT demote the TTY-owning allowed process,
    // and the synchronized frame must repaint inside the same ?2026 update.
    term.raw.clear();
    term.send(b"\r");
    term.wait_for("typed frame with full support", |s| {
        s.contains("typed") && s.contains("[FULL][V][L]")
    });
    let wire = String::from_utf8_lossy(&term.raw);
    let typed = wire.find("typed").expect("child output");
    let draw = wire[typed..]
        .find("[FULL][V][L]")
        .expect("overlay repainted");
    let sync_end = wire[typed..].find("\x1b[?2026l").expect("sync closed");
    assert!(draw < sync_end, "overlay must precede ?2026l: {wire:?}");

    // Hiding the hardware cursor keeps Full support and reports cursor_visible=false.
    term.send(b"\r");
    term.wait_for("full support with hidden cursor", |s| {
        s.contains("ink-mode") && s.contains("[FULL][H][L]")
    });

    // Showing the cursor restores cursor_visible=true while staying Full.
    term.send(b"\r");
    term.wait_for("cursor visible restored", |s| {
        s.contains("back-full") && s.contains("[FULL][V][L]")
    });

    // Lossy SGR (undercurl 4:3m) moves support to Partial with lossless_restore=false;
    // full ED 2 clears it back to Full.
    term.send(b"\r");
    term.wait_for("partial support on undercurl", |s| {
        s.contains("curly") && s.contains("[PARTIAL][V][D]")
    });
    term.send(b"\r");
    term.wait_for("full support after ED 2", |s| {
        s.contains("clean") && s.contains("[FULL][V][L]")
    });

    // OSC 8 hyperlink also moves support to Partial with lossless_restore=false;
    // full ED 2 clears it back to Full.
    term.send(b"\r");
    term.wait_for("partial support on OSC 8", |s| {
        s.contains("linked") && s.contains("[PARTIAL][V][D]")
    });
    term.send(b"\r");
    term.wait_for("full support after second ED 2", |s| {
        s.contains("clean2") && s.contains("[FULL][V][L]")
    });

    // Spawning an unlisted TTY child (`cat`) hides the overlay automatically.
    term.send(b"\r");
    term.wait_for("overlay hidden while disallowed child owns PTY", |s| {
        !s.contains("[FULL]") && !s.contains("[PARTIAL]") && !s.contains("[BAD]")
    });

    // Exiting `cat` returns foreground control to `sh` and resumes drawing.
    term.send(b"\x04");
    term.wait_for("overlay resumes after disallowed child exits", |s| {
        s.contains("after-cat") && s.contains("[FULL][V][L]")
    });

    // Leaving the alternate screen switches back to Primary.
    term.send(b"\r");
    term.wait_for("primary screen restored", |s| {
        s.contains("primary-back") && s.contains("[PRIMARY][V][L]")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn split_sync_updates_never_commit_an_erased_text_overlay() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-split-sync", "/bin/sh", home.path());
    term.wait_for("initial overlay", |s| {
        s.contains("ready") && s.contains("[FULL]")
    });
    term.wait_raw(b"[FULL][V][L]\x1b8\x1b[?2026l");
    term.raw.clear();
    term.send(b"\r");
    term.wait_raw(b"first");
    term.send(b"\r");
    term.wait_raw(b"second");
    term.send(b"\r");
    term.wait_for("compound end with cursor hidden", |s| {
        s.contains("[FULL][H]")
    });
    term.send(b"\r");
    // Force the next CSI opener to span two batches.
    std::thread::sleep(Duration::from_millis(120));
    term.send(b"\r");
    term.wait_for("second update", |s| {
        s.contains("third") && s.contains("[FULL]")
    });
    term.send(b"\r");
    term.wait_raw(b"fourth");
    let last = term.raw.len();
    term.send(b"\r");
    term.wait_for("update followed by a split OSC", |s| {
        s.contains("fourth") && s.contains("[FULL]")
    });
    // Check the *presented* screen at every synchronized update reset.
    // The hidden intermediate grid while the update is open is immaterial.
    let reset = b"\x1b[?2026l";
    term.wait_raw_since(last, reset);
    let mut view = vt100::Parser::default();
    view.process(b"\x1b[?1049h\x1b[1;1H[FULL][V][L]");
    let mut start = 0;
    let mut commits = 0;
    for (i, _) in term
        .raw
        .windows(reset.len())
        .enumerate()
        .filter(|(_, w)| *w == reset)
    {
        let end = i + reset.len();
        view.process(&term.raw[start..end]);
        assert!(
            view.screen().contents().contains("[FULL]"),
            "erase was committed before repaint: {:?}",
            String::from_utf8_lossy(&term.raw[start..end])
        );
        start = end;
        commits += 1;
    }
    assert!(commits >= 3);
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_text_without_restore_is_partial_and_tracks_boundary_cursor() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-no-restore", "/bin/sh", home.path());
    term.wait_for("partial support when restore_text is disabled", |s| {
        s.contains("no-restore") && s.contains("[PARTIAL][V][D]")
    });
    term.send(b"\r");
    term.wait_for("hidden cursor tracked via Boundary fallback", |s| {
        s.contains("cur-hidden") && s.contains("[PARTIAL][H][D]")
    });
    term.send(b"\r");
    term.wait_for("visible cursor restored via Boundary fallback", |s| {
        s.contains("cur-shown") && s.contains("[PARTIAL][V][D]")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_allowlist_detects_allowed_child_spawned_in_same_pgrp() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-spawn-allowed", "/bin/sh", home.path());
    term.wait_for("initially hidden while unlisted sh owns alt screen", |s| {
        s.contains("sh-only")
            && !s.contains("[FULL]")
            && !s.contains("[PARTIAL]")
            && !s.contains("[BAD]")
    });
    // Spawning allowlisted `cat` inside the same pgrp must unhide the overlay.
    term.send(b"\r");
    term.wait_for(
        "overlay appears when allowlisted cat spawns in same pgrp",
        |s| s.contains("[FULL][V][L]"),
    );
    // Exiting `cat` returns to unlisted `sh` and hides the overlay again.
    term.send(b"\x04");
    term.wait_for("overlay hides again after cat exits", |s| {
        s.contains("sh-again") && !s.contains("[FULL]") && !s.contains("[PARTIAL]")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn primary_screen_tracks_foreground_child_and_shell_exec_replacement() {
    let Some((name, shell)) = ["zsh", "bash"]
        .into_iter()
        .find_map(|name| find(name).map(|path| (name, path)))
    else {
        eprintln!("neither zsh nor bash installed; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    if name == "zsh" {
        std::fs::write(home.path().join(".zshrc"), "PROMPT='$ '\n").unwrap();
    } else {
        std::fs::write(home.path().join(".bashrc"), "PS1='$ '\n").unwrap();
    }
    let mut term = Terminal::spawn("primary-foreground", &shell, home.path());
    let shell_tag = format!("[FG:{name}]");
    term.wait_for("shell prompt and foreground name", |s| {
        s.contains("$ ") && s.contains(&shell_tag)
    });

    // Running a foreground child on the primary screen updates Context.foreground.
    term.send(b"cat\r");
    term.wait_for("primary foreground updates to cat", |s| {
        s.contains("[FG:cat]")
    });

    // Exiting the child restores the shell name.
    term.send(b"\x04");
    term.wait_for("primary foreground returns to shell", |s| {
        s.contains(&shell_tag)
    });

    // In-place `exec cat` keeps the same PID & PGID and must still update Context.foreground.
    term.send(b"exec cat\r");
    term.wait_for("primary foreground updates after shell exec", |s| {
        s.contains("[FG:cat]")
    });

    term.send(b"\x04");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_text_allowlist_blocks_unlisted_program() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-deny", "/bin/sh", home.path());
    term.wait_for("primary draw", |s| {
        s.contains("on-primary") && s.contains("[PRIMARY]")
    });
    term.send(b"\r");
    term.wait_for("disallowed alt screen stays clean", |s| {
        s.contains("nvim-sim") && !s.contains("[PRIMARY]")
    });
    std::thread::sleep(Duration::from_millis(160));
    term.pump();
    let content = term.contents();
    assert!(
        !content.contains("[FULL]") && !content.contains("[PARTIAL]") && !content.contains("[BAD]"),
        "unexpected overlay on disallowed alt screen:\n{content}"
    );
    term.send(b"\r");
    term.wait_for("resumed on primary", |s| {
        s.contains("back-primary") && s.contains("[PRIMARY]")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_text_protects_origin_mode_and_child_cursor() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-origin", "/bin/sh", home.path());
    term.wait_for("overlay at absolute row 1 while origin mode active", |s| {
        s.lines().next().is_some_and(|r| r.contains("[FULL]"))
            && s.lines().nth(3).is_some_and(|r| r.starts_with('A'))
    });
    assert!(term.row(0).contains("[FULL]"));
    assert!(term.row(3).starts_with('A'));
    term.send(b"\r");
    term.wait_for("child relative coordinates intact", |s| {
        s.lines().next().is_some_and(|r| r.contains("[FULL]"))
            && s.lines().nth(3).is_some_and(|r| r.starts_with("ABC"))
    });
    assert!(term.row(0).contains("[FULL]"));
    assert!(term.row(3).starts_with("ABC"));
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn detach_restores_cursor_keyboard_protocol_focus_paste_and_alt_screen() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("detach-modes", "/bin/sh", home.path());
    term.wait_for("child armed modes", |s| s.contains("armed"));
    term.raw.clear();
    term.send(b"\x1d");
    assert_eq!(term.exit_status(), 0);
    assert!(!term.grid.screen().alternate_screen());
    assert!(!term.grid.screen().hide_cursor());
    let wire = String::from_utf8_lossy(&term.raw);
    for seq in [
        "\x1b[?1049l",
        "\x1b[?25h",
        "\x1b[?1004l",
        "\x1b[?2004l",
        "\x1b[?7h",
        "\x1b[?1l",
        "\x1b>",
        "\x1b[?2031l",
        "\x0f\x1b(B\x1b)B",
        "\x1b[>4;0m",
        "\x1b[<1u",
    ] {
        assert!(wire.contains(seq), "missing teardown {seq:?} in {wire:?}");
    }
    let leave_alt = wire.find("\x1b[?1049l").unwrap();
    let show_cursor = wire.rfind("\x1b[?25h").unwrap();
    assert!(
        show_cursor > leave_alt,
        "cursor show must follow ?1049l: {wire:?}"
    );
}

#[test]
fn focused_input_keeps_split_chinese_paste_and_yields_keys_while_too_small() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("focused-input", "/bin/sh", home.path());
    term.wait_for("focused text box", |s| {
        s.contains("┌") && s.contains("ready")
    });
    term.send(b"\x1b[<0;3;2M\x1b[<0;3;2m");
    term.send(b"\x1b[200~start\xe4");
    term.wait_for("complete prefix of paste", |s| s.contains("start"));
    std::thread::sleep(Duration::from_millis(60));
    term.send(b"\xb8\xad\x1b[20");
    term.wait_for("split CJK scalar", |s| s.contains("start中"));
    std::thread::sleep(Duration::from_millis(60));
    term.send(b"1~end");
    term.wait_for("keys after split end marker", |s| s.contains("start中end"));

    term.raw.clear();
    term.resize(20, 12);
    term.wait_raw(b"\x1b[2J\x1b[H");
    term.send(b"hello\r");
    term.wait_for("child received keys", |s| s.contains("child:hello"));
    term.resize(60, 12);
    term.wait_for("restored input", |s| s.contains("start中end"));
    assert!(!term.contents().contains("hello"));
    term.send(b"\x1d");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn lossless_only_never_draws_or_intercepts_on_primary_without_text_restoration() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("lossless-no-restore", "/bin/sh", home.path());
    term.wait_for("underlying child", |s| {
        s.contains("ready") && s.contains("BENEATH")
    });
    term.send(b"hello\r");
    term.wait_for("child got keys", |s| s.contains("child:hello"));
    term.send(b"\x1d");
    assert_eq!(term.exit_status(), 0);
    assert!(term.contents().contains("BENEATH"));
    assert!(!String::from_utf8_lossy(&term.raw).contains("┌"));
}

#[test]
fn custom_or_disabled_detach_passes_all_default_chords_through_unchanged() {
    for mode in ["detach-disabled", "detach-custom"] {
        let home = tempfile::tempdir().unwrap();
        let mut term = Terminal::spawn(mode, "/bin/sh", home.path());
        term.wait_for("ready", |s| s.contains("ready"));
        let keys = b"\x1d\x1b[93;5u\x1b[27;5;93~";
        term.send(keys);
        term.send(b"\r");
        term.wait_for("child received chords", |s| s.contains("received"));
        assert_eq!(std::fs::read(home.path().join("keys")).unwrap(), keys);
        if mode == "detach-custom" {
            term.send(b"!");
        } else {
            term.send(b"\r");
        }
        assert_eq!(term.exit_status(), 0);
    }
}

#[test]
fn enhanced_ctrl_bracket_detaches_while_focused_and_on_unsupported_screens() {
    for (mode, chord) in [
        ("detach-focused", b"\x1b[93;5:1u".as_slice()),
        ("detach-modes", b"\x1b[27;5;93~"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut term = Terminal::spawn(mode, "/bin/sh", home.path());
        term.wait_for("modes active", |s| {
            s.contains("armed") && (mode != "detach-focused" || s.contains("badge"))
        });
        term.raw.clear();
        term.send(b"\x1b[200~\x1d\x1b[93;5u\x1b[201~\x1b[93;5:3u");
        std::thread::sleep(Duration::from_millis(60));
        term.pump();
        assert!(
            term.grid.screen().alternate_screen(),
            "paste/release caused detach"
        );
        term.send(&chord[..5]);
        std::thread::sleep(Duration::from_millis(3));
        term.send(&chord[5..]);
        assert_eq!(term.exit_status(), 0);
        assert!(!term.grid.screen().alternate_screen());
    }
}

#[test]
fn session_env_injects_overrides_and_removes_variables_in_direct_command() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("env-direct", "/bin/sh", home.path());
    term.wait_for("env output", |s| {
        s.contains("sock=/tmp/sock-1")
            && s.contains("sess=sess-42")
            && s.contains("over=second")
            && s.contains("dup=1")
            && s.contains("xdg=unset")
            && s.contains("temp=unset")
            && s.contains("back=back")
            && s.contains("term=xterm-256color")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn session_env_resolves_bare_program_via_child_path_and_preserves_argv0() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let bad_bin = home.path().join("bad_bin");
    let good_bin = home.path().join("good_bin");
    std::fs::create_dir_all(&bad_bin).unwrap();
    std::fs::create_dir_all(&good_bin).unwrap();

    // Non-executable file earlier in child PATH must be skipped.
    let bad = bad_bin.join("rsille-path-sh");
    std::fs::write(&bad, "#!/bin/sh\necho wrong\n").unwrap();
    std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644)).unwrap();

    // Executable native binary (symlink to /bin/sh) later in child PATH must run
    // with argv[0] preserved as the bare program name.
    let good = good_bin.join("rsille-path-sh");
    std::os::unix::fs::symlink("/bin/sh", &good).unwrap();

    let mut term = Terminal::spawn("env-path", "/bin/sh", home.path());
    term.wait_for("resolved command with preserved argv0", |s| {
        s.contains("argv0=<rsille-path-sh>") && s.contains("sock=</tmp/path-test.sock>")
    });
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn zsh_hooks_coexist_with_session_env_and_custom_zdotdir() {
    let Some(zsh) = find("zsh") else {
        eprintln!("zsh not installed; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let custom_zdot = home.path().join("custom-zdot");
    std::fs::create_dir_all(&custom_zdot).unwrap();
    std::fs::write(
        custom_zdot.join(".zshrc"),
        "PROMPT='$ '\nexport FROM_CUSTOM_ZSHRC=yes\n",
    )
    .unwrap();

    let mut term = Terminal::spawn("env-zsh", &zsh, home.path());
    term.wait_for("the badge", |s| s.contains("[]"));
    term.wait_for("a prompt", |s| s.contains("$ "));

    term.send(b"echo ok\r");
    term.wait_for("zsh hook event", |s| s.contains("[0 echo ok]"));

    term.send(
        b"printf 'V:%s:%s:%s:%s:%s\\n' \"$OVERLAY_IPC_SOCK\" \"$FROM_CUSTOM_ZSHRC\" \"${_RSILLE_ORIG_ZDOTDIR-unset}\" \"${XDG_DATA_HOME-unset}\" \"$(env | grep -c '^ZDOTDIR=')\"\r",
    );
    term.wait_for("session env values inside zsh", |s| {
        s.contains("V:/tmp/zsh.sock:yes:unset:unset:1")
    });

    term.send(b"test \"$ZDOTDIR\" = \"$HOME/custom-zdot\" && echo ZDOT_OK\r");
    term.wait_for("custom ZDOTDIR restored", |s| s.contains("ZDOT_OK"));

    term.send(b"exit\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn session_waker_wakes_idle_overlay_without_waiting_for_tick() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("waker-latency", "/bin/sh", home.path());
    term.wait_for("waker latency summary", |s| {
        s.contains("[OK:") && s.contains(']')
    });
    let contents = term.contents();
    let start = contents.find("[OK:").unwrap() + "[OK:".len();
    let end = contents[start..].find(']').unwrap() + start;
    let mut parts = contents[start..end].split(':');
    let total_ms: u64 = parts.next().unwrap().parse().unwrap();
    let max_ms: u64 = parts.next().unwrap().parse().unwrap();
    // Without SessionWaker, 5 sequential rounds spaced by 10ms across 100ms
    // ticks would accumulate ~445ms total wait time.
    assert!(
        total_ms < 100 && max_ms < 50,
        "external wakes were too slow (total={total_ms}ms, max={max_ms}ms):\n{contents}"
    );
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn session_waker_preserves_pre_run_and_deferred_wakes_across_sync_and_unsupported_alt_screen() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("waker-deferred", "/bin/sh", home.path());
    term.wait_for("pre-run wake initial frame", |s| {
        s.contains("ready") && s.contains("[W:PRE]")
    });

    // Open synchronized update (?2026h): wake fires while !boundary.can_draw().
    term.send(b"\r");
    term.wait_for("sync-open marker", |s| s.contains("sync-open"));
    std::thread::sleep(Duration::from_millis(40));
    term.pump();
    assert!(
        !term.contents().contains("[W:SYNC]"),
        "overlay must not draw while ?2026h is open:\n{}",
        term.contents()
    );

    // Closing ?2026l must deliver the deferred wake without losing it.
    term.send(b"\r");
    term.wait_for("deferred wake drawn after ?2026l", |s| {
        s.contains("sync-closed") && s.contains("[W:SYNC]")
    });

    // Enter disallowed alternate screen: wake fires while Unsupported.
    term.send(b"\r");
    term.wait_for("unsupported alt screen hides overlay", |s| {
        s.contains("alt-open") && !s.contains("[W:")
    });
    std::thread::sleep(Duration::from_millis(40));
    term.pump();
    assert!(
        !term.contents().contains("[W:"),
        "overlay must stay hidden on unsupported alt screen:\n{}",
        term.contents()
    );

    // Leaving alternate screen must deliver the deferred wake immediately on return.
    term.send(b"\r");
    term.wait_for("deferred wake drawn after leaving alt screen", |s| {
        s.contains("primary-again") && s.contains("[W:ALT]")
    });

    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn session_waker_forwards_run_with_input_without_tick_delay() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("waker-input", "/bin/sh", home.path());
    term.wait_for("forwarded input latency summary", |s| {
        s.contains("[INPUT_OK:") && s.contains("<ping-4>")
    });
    let contents = term.contents();
    let start = contents.find("[INPUT_OK:").unwrap() + "[INPUT_OK:".len();
    let end = contents[start..].find(']').unwrap() + start;
    let total_ms: u64 = contents[start..end].parse().unwrap();
    // Without SessionWaker, 4 sequential run_with_input messages spaced by 10ms
    // across 100ms ticks would take ~350-400ms.
    assert!(
        total_ms < 150,
        "4 run_with_input + wake round-trips took {total_ms}ms:\n{contents}"
    );
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn alt_screen_text_mouse_sharing_splits_hits_scroll_and_hands_off_on_unsupported() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-mouse", "/bin/sh", home.path());
    term.wait_for("ready with mouse probe overlay", |s| {
        s.contains("READY") && s.contains("[p0d0r0v0h0x0z1]")
    });
    // Overlay stays in shared outer mouse mode (1003 + 1006) after child's ?1002h?1006h.
    let wire = String::from_utf8_lossy(&term.raw);
    let child_mouse_pos = wire
        .find("\x1b[?1002h\x1b[?1006h")
        .expect("child mouse mode");
    assert!(
        wire[child_mouse_pos..].contains("\x1b[?1006h\x1b[?1003h"),
        "outer mouse mode must be reasserted after child ?1002h?1006h: {wire:?}"
    );

    // 1) Events hitting the overlay (col 5, row 1): hover, click+drag+release
    //    (dragging and releasing outside the box), vertical & horizontal wheel.
    //    None of these should reach the child.
    term.send(b"\x1b[<35;5;1M"); // hover over overlay
    term.send(b"\x1b[<0;5;1M\x1b[<32;40;6M\x1b[<0;40;6m"); // hit press -> drag out -> release out
    term.send(b"\x1b[<64;5;1M\x1b[<65;5;1M"); // vertical wheel up + down
    term.send(b"\x1b[<66;5;1M\x1b[<67;5;1M"); // horizontal wheel left + right
    term.wait_for(
        "overlay consumed hit click/drag/release and v/h scroll",
        |s| s.contains("[p1d1r1v2h2x0z1]"),
    );

    // 2) Events missing the overlay (col 40, row 6): hover (not subscribed by ?1002h),
    //    click+drag across overlay+release, vertical & horizontal wheel.
    //    All subscribed non-hit events must forward to the child in its ?1002h?1006h mode.
    term.send(b"\x1b[<35;40;6M"); // hover outside (child only subscribed 1002, must NOT forward)
    term.send(b"\x1b[<0;40;6M\x1b[<32;5;1M\x1b[<0;5;1m"); // miss press -> drag across -> release
    term.send(b"\x1b[<64;40;6M\x1b[<66;40;6M"); // vertical + horizontal wheel outside
    term.send(b"\r");
    term.wait_for(
        "child finished step1 and overlay saw 5 passed events",
        |s| s.contains("STEP1_DONE") && s.contains("[p1d1r1v2h2x5z1]"),
    );
    let received_by_child = std::fs::read(home.path().join("step1")).unwrap();
    assert_eq!(
        received_by_child,
        b"\x1b[<0;40;6M\x1b[<32;5;1M\x1b[<0;5;1m\x1b[<64;40;6M\x1b[<66;40;6M",
        "child received unexpected bytes: {:?}",
        String::from_utf8_lossy(&received_by_child)
    );

    // 3) Spawn unlisted child (`cat`) on the same alt screen (Full -> Unsupported):
    //    outer terminal must turn off ?1003l?1006l?1016l, restore child's ?1006h?1002h,
    //    hide overlay, and let raw mouse bytes over the old hit area pass directly to `cat`.
    term.raw.clear();
    term.send(b"\r");
    term.wait_for("overlay hidden while unlisted cat owns alt screen", |s| {
        !s.contains("[p1")
    });
    term.wait_raw(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1002h");
    term.send(b"\x1b[<0;5;1M\x1b[<64;5;1M\r\x04"); // newline flushes canonical line, Ctrl+D exits `cat`
    term.wait_for("overlay resumed after cat exited with pointer_reset", |s| {
        s.contains("AFTER_CAT") && s.contains("[p1d1r1v2h2x5z2]")
    });
    let cat_in = std::fs::read(home.path().join("cat_in")).unwrap();
    assert_eq!(
        cat_in,
        b"\x1b[<0;5;1M\x1b[<64;5;1M\n",
        "unlisted child did not receive raw mouse bytes: {:?}",
        String::from_utf8_lossy(&cat_in)
    );
    // Outer terminal re-enabled shared mouse mode when returning to allowed `sh`.
    let handoff = term
        .raw
        .windows(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1002h".len())
        .position(|w| w == b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1002h")
        .expect("handoff to child");
    assert!(
        term.raw[handoff..]
            .windows(b"\x1b[?1006h\x1b[?1003h".len())
            .any(|w| w == b"\x1b[?1006h\x1b[?1003h"),
        "expected outer shared mouse mode to restore after cat exit: {:?}",
        String::from_utf8_lossy(&term.raw)
    );

    // Overlay captures clicks again after regaining control.
    term.send(b"\x1b[<0;5;1M\x1b[<0;5;1m");
    term.wait_for("overlay captures click after resuming", |s| {
        s.contains("[p2d1r2v2h2x5z2]")
    });

    // Leave alt screen and exit cleanly.
    term.send(b"\r");
    term.wait_for("returned to primary screen", |s| s.contains("PRIMARY_DONE"));
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn unsupported_alt_screen_restores_native_mouse_and_kitty_only_yields_to_child_mouse() {
    // Part 1: Entering an Unsupported alt screen without child mouse tracking disables
    // ?1003l?1006l?1016l (allowing native drag-select) and restores ?1006h?1003h on return.
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("alt-text-deny-mouse", "/bin/sh", home.path());
    term.wait_for("primary screen with overlay", |s| {
        s.contains("ON_PRIMARY") && s.contains("[p0d0r0v0h0x0z0]")
    });
    term.raw.clear();
    term.send(b"\r");
    term.wait_for("unsupported alt screen hides overlay", |s| {
        s.contains("ON_ALT") && !s.contains("[p0")
    });
    term.wait_raw(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l");
    let disable_pos = term
        .raw
        .windows(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l".len())
        .position(|w| w == b"\x1b[?1003l\x1b[?1006l\x1b[?1016l")
        .unwrap();
    assert!(
        !term.raw[disable_pos..]
            .windows(b"\x1b[?1003h".len())
            .any(|w| w == b"\x1b[?1003h"),
        "unexpected ?1003h while on unsupported alt screen: {:?}",
        String::from_utf8_lossy(&term.raw)
    );

    term.raw.clear();
    term.send(b"\r");
    term.wait_for("primary screen restores overlay after reset", |s| {
        s.contains("BACK_PRIMARY") && s.contains("[p0d0r0v0h0x0z1]")
    });
    term.wait_raw(b"\x1b[?1006h\x1b[?1003h");
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);

    // Part 2: MouseSharing::KittyOnly in Text mode yields mouse on Primary screen as soon
    // as the child enables mouse tracking, and regains it when the child turns tracking off.
    let home2 = tempfile::tempdir().unwrap();
    let mut term2 = Terminal::spawn("kitty-only-mouse", "/bin/sh", home2.path());
    term2.wait_for("kitty-only ready", |s| {
        s.contains("READY_KO") && s.contains("[p0d0r0v0h0x0z0]")
    });
    term2.send(b"\x1b[<0;5;1M\x1b[<0;5;1m");
    term2.wait_for("overlay handles click before child enables mouse", |s| {
        s.contains("[p1d0r1v0h0x0z0]")
    });

    term2.raw.clear();
    term2.send(b"\r");
    term2.wait_for("child enabled mouse tracking", |s| {
        s.contains("CHILD_MOUSE_ON") && s.contains("[p1d0r1v0h0x0z1]")
    });
    term2.wait_raw(b"\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1006h\x1b[?1000h");
    term2.send(b"\x1b[<0;5;1M\r");
    term2.wait_for("child disabled mouse tracking", |s| {
        s.contains("CHILD_MOUSE_OFF")
    });
    assert_eq!(
        std::fs::read(home2.path().join("ko_mouse")).unwrap(),
        b"\x1b[<0;5;1M"
    );
    // Overlay regains mouse capture and handles clicks again.
    term2.send(b"\x1b[<0;5;1M\x1b[<0;5;1m");
    term2.wait_for("overlay regains mouse after child disables tracking", |s| {
        s.contains("[p2d0r2v0h0x0z1]")
    });
    term2.send(b"\r");
    assert_eq!(term2.exit_status(), 0);
}

#[test]
fn saved_cursor_yields_input_until_drawing_can_resume() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("saved-cursor", "/bin/sh", home.path());
    term.wait_raw(b"waiting\x1b7");
    term.send(b"\x1behello\r");
    term.wait_raw(b"hello");
    term.wait_for("no hidden keyboard focus after DECRC", |s| {
        s.contains("[F:0 R:1")
    });
    // A hotkey and following key in one read still work before the first paint.
    term.send(b"\x1bez");
    term.wait_for("focus restored on demand", |s| {
        s.contains("[F:1") && s.contains("K:z]")
    });
    term.send(b"\x1d");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn widget_skips_unrelated_updates_but_repairs_overlaps_and_clears() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("widget-damage", "/bin/sh", home.path());
    term.wait_for("initial widget", |s| {
        s.contains("ready") && s.contains("badge")
    });
    let start = term.raw.len();
    term.send(b"\r");
    term.wait_raw_since(start, b"\x1b[?2026l");
    assert!(term.contents().contains("counter") && term.contents().contains("badge"));
    let update = &term.raw[start..];
    assert!(!update.windows(5).any(|w| w == b"badge"), "{update:?}");
    assert!(!update.windows(3).any(|w| w == b"[8X"));
    for marker in [b"overlap".as_slice(), b"clear"] {
        let start = term.raw.len();
        term.send(b"\r");
        term.wait_raw_since(start, marker);
        term.wait_raw_since(start, b"badge");
        assert!(term.row(11).contains("badge"));
    }
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn input_intercept_handles_hotkeys_kitty_csiu_esc_timeout_paste_passthrough_and_focus_reset() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("input-intercept", "/bin/sh", home.path());
    term.wait_for("ready on allowed alt screen", |s| {
        s.contains("READY") && s.contains("[F:0 R:0 FG:sh P:0 K:]")
    });

    // 1. Single-read bracketed paste containing `\x1be`: must split into three
    //    segments so `\x1be` inside paste does NOT trigger the Alt+E hotkey,
    //    and exact bytes reach the child.
    term.send(b"a\x1b[200~\x1be\x1b[201~b\r");
    term.wait_for("step1 complete without toggling focus", |s| {
        s.contains("STEP1_DONE") && s.contains("[F:0 R:0 FG:sh P:1 K:]")
    });
    assert_eq!(
        std::fs::read(home.path().join("step1")).unwrap(),
        b"a\x1b[200~\x1be\x1b[201~b"
    );

    // 2. Legacy Alt+E focuses immediately (redraws via input_consumed without wake_at).
    term.send(b"\x1be");
    term.wait_for("focused via legacy Alt+E", |s| {
        s.contains("[F:1 R:0 FG:sh P:1 K:]")
    });

    // 3. While focused and swallowing all keys:
    //    - plain `x`, split Kitty CSI u (`y` press + release), modifyOtherKeys Ctrl+Enter
    //      are captured by overlay and never reach the child;
    //    - DA1, DECRPM, OSC 11, FocusOut, and CPR pass straight through to the child.
    term.send(b"x");
    term.send(b"\x1b[121;1");
    std::thread::sleep(Duration::from_millis(5));
    term.send(b":1u\x1b[121;1:3u");
    term.send(b"\x1b[27;5;13~");
    let replies = b"\x1b[?62;4c\x1b[?2026;2$y\x1b]11;rgb:1e1e/1e1e/2e2e\x07\x1b[O\x1b[12;34R";
    term.send(replies);
    term.wait_for("overlay captured keys while focused", |s| {
        s.contains("[F:1 R:0 FG:sh P:1 K:xyE]")
    });

    // 4. Standalone ESC (lone 0x1b) waits for input_deadline (~25ms), then enters
    //    intercept_input instead of leaking to pending -> closes focus cleanly!
    term.send(b"\x1b");
    term.wait_for("standalone ESC closed focus via intercept_input", |s| {
        s.contains("[F:0 R:0 FG:sh P:1 K:xyE]")
    });
    term.send(b"\r");
    term.wait_for("step2 finished", |s| s.contains("STEP2_DONE"));
    assert_eq!(
        std::fs::read(home.path().join("step2")).unwrap(),
        replies,
        "focused overlay must only let terminal query replies & focus reports reach child"
    );

    // 5. Re-focus via Kitty CSI u Press + Release (both consumed), then child spawns
    //    unlisted `cat` (Full -> Unsupported): overlay hides and receives focus_reset(),
    //    and `\x1behello` passes straight through to `cat`.
    term.send(b"\x1b[101;3:1u\x1b[101;3:3u");
    term.wait_for("focused via Kitty CSI u Alt+E", |s| {
        s.contains("[F:1 R:0 FG:sh P:1 K:xyE]")
    });
    std::fs::write(home.path().join("spawn_cat"), "").unwrap();
    term.wait_for("overlay hidden while unlisted cat runs", |s| {
        !s.contains("[F:")
    });
    term.send(b"\x1behello\r\x04");
    term.wait_for("overlay resumed with focus_reset after cat exit", |s| {
        s.contains("AFTER_CAT") && s.contains("[F:0 R:1 FG:sh P:1 K:xyE]")
    });
    assert_eq!(
        std::fs::read(home.path().join("cat_in")).unwrap(),
        b"\x1behello\n"
    );

    // 6. Focus again via modifyOtherKeys Alt+E; detach_key (\x1d) still exits immediately
    //    even while the overlay consumes every key.
    term.send(b"\x1b[27;3;101~");
    term.wait_for("focused via modifyOtherKeys Alt+E", |s| {
        s.contains("[F:1 R:1 FG:sh P:1 K:xyE]")
    });
    term.send(b"\x1d");
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn input_intercept_bypasses_history_browsing_and_resets_focus() {
    let home = tempfile::tempdir().unwrap();
    let mut term = Terminal::spawn("input-intercept-history", "/bin/sh", home.path());
    term.wait_for("live prompt and overlay", |s| {
        s.contains("live>") && s.contains("[F:0 R:0")
    });

    // Focus overlay on primary screen.
    term.send(b"\x1be");
    term.wait_for("focused on primary screen", |s| s.contains("[F:1 R:0"));

    // Scroll up into history browsing: hides overlay and triggers focus_reset().
    term.send(b"\x1b[<64;2;3M");
    term.wait_for("history view", |s| {
        s.starts_with("row-17\n") && !s.contains("live>")
    });

    // Typing while browsing history bypasses intercept_input and returns live.
    term.send(b"hello\r");
    term.wait_for(
        "returned live with focus reset and child received hello",
        |s| s.contains("<hello>") && s.contains("[F:0 R:1"),
    );
    term.send(b"\r");
    assert_eq!(term.exit_status(), 0);
}
