//! The pet as an overlay on a live shell session.
use crate::deepseek_pet::{
    commands::TypedPreview,
    dialogue::Catalog,
    food::{nearest_food, Bite, Food, PromptTail},
    pet::{KittySprites, Pet, FRAMES_PER_TICK},
    Feature, Language,
};
use rsille::render::raster_output::InlineRasterSession;
use rsille_overlay::{
    Attach, Context, Graphics, MouseKind, Overlay, Pointer, Session, Shell, ShellEvent,
};
use std::{
    io,
    time::{Duration, Instant},
};

const FRAME_RATE: u64 = 10 * FRAMES_PER_TICK;

/// Exit status of a direct command, otherwise 0.
pub fn run(options: crate::deepseek_pet::Options) -> io::Result<i32> {
    let lang = options.lang.resolve();
    let direct = !options.command.is_empty();
    if options
        .command
        .first()
        .is_some_and(|program| program.is_empty())
    {
        let msg = match lang {
            Language::En => "program path is empty",
            Language::Zh => "程序路径为空",
        };
        return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
    }
    let features = options.enabled_features();
    let command_events = !direct
        && (features.contains(&Feature::CommandReactions) || features.contains(&Feature::Speech));
    let forage = features.contains(&Feature::Forage);
    let capture_mouse = features.contains(&Feature::Mouse);
    let catalog = if command_events || options.commands.is_some() {
        Catalog::load(lang, options.commands.as_deref())?
    } else {
        Default::default()
    };
    let raster = options
        .backend
        .negotiate_inline(None, Duration::from_millis(500))
        .map_err(|e| {
            let msg = match lang {
                Language::En => format!(
                    "failed to detect terminal graphics protocol or cell pixel size; child process not started: {e}"
                ),
                Language::Zh => {
                    format!("无法确认终端图形协议或字符格像素尺寸，未启动子进程：{e}")
                }
            };
            io::Error::new(e.kind(), msg)
        })?;
    let kitty = if matches!(raster, InlineRasterSession::Kitty(_)) {
        Some(KittySprites::new()?)
    } else {
        None
    };
    let mut pet = Pet::new(&catalog, features, lang);
    pet.kitty = kitty.as_ref();
    let mut overlay = PetOverlay::new(pet, &catalog, forage, direct, !options.no_restore);
    let mut session = Session::new()
        .name("rsille pet")
        .raster_session(raster)
        .alt_screen(options.alt_screen)
        .restore_text(!options.no_restore || forage)
        .mouse(capture_mouse)
        .shell_events(command_events || forage)
        .mark_command_output(forage);
    if direct {
        session = session.command(options.command);
    }
    session.run(&mut overlay)
}

/// Follows a command from editing to its exit status.
#[derive(Default)]
struct CommandTracker {
    /// The rule shown for the line being edited (zsh reports edits).
    preview: Option<usize>,
    /// The rule of the running simple command; 0 for other simple commands.
    active: Option<usize>,
    /// bash and fish report no edits, so their typed bytes are previewed instead.
    typed: Option<TypedPreview>,
}

pub struct PetOverlay<'a> {
    pet: Pet<'a>,
    catalog: &'a Catalog,
    food: Option<Food>,
    food_deadline: Option<Instant>,
    last_search: Option<((u16, u16), rsille::render::area::Area)>,
    commands: CommandTracker,
    prompt: PromptTail,
    echoed_input: Option<((u16, u16), Bite)>,
    hooked: bool,
    direct: bool,
    restore_text: bool,
    epoch: Instant,
    kitty: bool,
    /// Animate the next frame promptly, e.g. while dragging.
    soon: bool,
}

impl<'a> PetOverlay<'a> {
    fn new(
        pet: Pet<'a>,
        catalog: &'a Catalog,
        forage: bool,
        direct: bool,
        restore_text: bool,
    ) -> Self {
        Self {
            kitty: pet.kitty.is_some(),
            pet,
            catalog,
            food: forage.then(|| Food::new(Some((1, 1)))),
            food_deadline: None,
            last_search: None,
            commands: CommandTracker::default(),
            prompt: PromptTail::default(),
            echoed_input: None,
            hooked: false,
            direct,
            restore_text,
            epoch: Instant::now(),
            soon: false,
        }
    }

    fn frame(&self, now: Instant) -> u64 {
        (now.saturating_duration_since(self.epoch).as_nanos() * u128::from(FRAME_RATE)
            / 1_000_000_000) as u64
    }

    fn deadline(&self, frame: u64) -> Instant {
        self.epoch
            + Duration::from_secs(frame / FRAME_RATE)
            + Duration::from_nanos(((frame % FRAME_RATE) * 1_000_000_000).div_ceil(FRAME_RATE))
    }

    /// Run `f` with the session's text copy lent to the pet.
    fn with_screen<R>(&mut self, cx: &mut Context<'_>, f: impl FnOnce(&mut Pet<'a>) -> R) -> R {
        if self.restore_text {
            self.pet.screen = cx.screen.take();
        } else {
            self.pet.food_screen = cx.screen.take();
        }
        let result = f(&mut self.pet);
        *cx.screen = self
            .pet
            .screen
            .take()
            .or_else(|| self.pet.food_screen.take());
        result
    }

    fn notice(&mut self, phase: u8, rule: usize) {
        self.pet.notice_command(phase, rule);
    }
}

impl Overlay for PetOverlay<'_> {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        self.epoch = attach.epoch;
        self.hooked = attach.shell.is_some();
        self.kitty = attach.graphics == Graphics::Kitty;
        self.commands.typed =
            matches!(attach.shell, Some(Shell::Bash | Shell::Fish)).then(TypedPreview::default);
        Ok(())
    }

    fn cleanup(&self, out: &mut Vec<u8>) {
        if let Some(kitty) = self.pet.kitty {
            for image in [&kitty.whale, &kitty.fish, &kitty.panel] {
                image.delete(out).expect("Vec write");
            }
        }
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        if self.food_deadline.is_some_and(|d| cx.now >= d) {
            self.pet.forget_food();
            self.food_deadline = None;
        }
        if self.food_deadline.is_some() && !cx.alternate && (self.direct || self.hooked) {
            let (mouth, reach) = self.pet.foraging_position(cx.cols, cx.rows);
            let rows = cx.screen.as_ref().and_then(|screen| {
                if self.direct {
                    Some(0..screen.grid().cursor_position().0.saturating_add(1))
                } else {
                    screen.command_rows()
                }
            });
            if self.pet.continue_output_bite(rows.as_ref()) {
                self.last_search = None;
            } else if self.last_search != Some((mouth, reach)) {
                let target = cx.screen.as_ref().and_then(|screen| {
                    nearest_food(screen, rows, self.echoed_input, mouth, cx.cell, reach)
                });
                if let Some((cell, kind)) = target {
                    self.pet.offer_food(cell, kind);
                } else {
                    self.pet.forget_food();
                }
                self.last_search = Some((mouth, reach));
            }
        }
        self.soon = false;
        let frame = self.frame(cx.now);
        let (cols, rows, cell) = (cx.cols, cx.rows, cx.cell);
        self.with_screen(cx, |pet| {
            pet.draw_frame(frame, cols, rows, cell.width, cell.height, out)
        })
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        let (cols, rows) = (cx.cols, cx.rows);
        self.with_screen(cx, |pet| pet.hide(cols, rows, out));
    }

    fn invalidate(&mut self) {
        self.pet.invalidate();
    }

    fn invalidate_placements(&mut self) {
        self.pet.invalidate_placements();
    }

    fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        let frame = self.frame(now);
        let next = (self.soon || self.pet.moving(frame)).then(|| self.deadline(frame + 1));
        [next, self.pet.fish_refresh_at(now)]
            .into_iter()
            .flatten()
            .min()
    }

    fn hit(&self, p: &Pointer) -> bool {
        self.pet.captures_press(p.kind, (p.col, p.row), p.pixel)
    }

    fn pointer(&mut self, p: Pointer) {
        self.soon |= matches!(p.kind, MouseKind::LeftDrag | MouseKind::LeftRelease);
        self.pet.mouse_event(p.kind, p.col, p.row);
    }

    fn pointer_passed(&mut self, p: Pointer) {
        self.soon |= matches!(p.kind, MouseKind::LeftDrag | MouseKind::LeftRelease);
        self.pet.dismiss_outside(p.kind);
    }

    fn pointer_reset(&mut self) {
        self.pet.cancel_mouse_interaction();
    }

    fn input(&mut self, bytes: &[u8]) {
        if self.food.is_some() {
            self.prompt.input(bytes);
            // During wind-up, wait for the latest echo before committing a deletion.
            self.echoed_input = None;
            self.pet.await_input_echo();
        }
        self.pet.notice_input();
        if let Some(typed) = &mut self.commands.typed {
            for &byte in bytes {
                if let Some(rule) = typed.input(self.catalog, byte) {
                    self.pet.notice_command(b'e', rule);
                }
            }
        }
    }

    fn take_edit_keys(&mut self) -> Option<Vec<u8>> {
        let count = std::mem::take(&mut self.pet.backspaces);
        (count > 0).then(|| vec![0x7f; usize::from(count)])
    }

    fn output(&mut self, bytes: &[u8], cx: &mut Context<'_>) {
        let Some(food) = &mut self.food else { return };
        let legacy = food.feed(bytes, cx.cols, cx.rows);
        if !food.absolute_positions() {
            self.food_deadline = None;
            self.pet.forget_food();
            return;
        }
        self.last_search = None;
        self.echoed_input = cx.screen.as_ref().and_then(|s| self.prompt.target(s));
        if !cx.alternate && (self.hooked || self.direct) {
            self.food_deadline = Some(cx.now + Duration::from_secs(20));
            return;
        }
        let target = {
            let Some(change) = legacy else { return };
            change
                .filter(|_| !cx.alternate || self.kitty)
                .map(|cell| (cell, Bite::Cell))
        };
        if let Some((cell, kind)) = target {
            self.pet.offer_food(cell, kind);
            // Give the whale time to swim across a wide window after output pauses.
            self.food_deadline = Some(cx.now + Duration::from_secs(20));
        } else {
            self.pet.forget_food();
            self.food_deadline = None;
        }
    }

    fn bell(&mut self) {
        self.pet.notice_bell();
    }

    fn shell(&mut self, event: ShellEvent<'_>) {
        if self.food.is_some() && !matches!(event, ShellEvent::Edit(_)) {
            self.prompt.reset(matches!(event, ShellEvent::Prompt));
            self.echoed_input = None;
            // Shell events and PTY output travel separately. A late Exec/Done
            // must not discard output that already arrived in the byte stream.
            self.pet.forget_input();
        }
        match event {
            ShellEvent::Prompt => {
                if let Some(typed) = &mut self.commands.typed {
                    typed.prompt();
                }
                if self.commands.preview.take().is_some() {
                    self.notice(b'e', 0);
                }
            }
            ShellEvent::Edit(line) => {
                let rule = self.catalog.editing_line(line);
                if rule != self.commands.preview {
                    self.commands.preview = rule;
                    self.notice(b'e', rule.unwrap_or(0));
                }
            }
            ShellEvent::Exec(line) => {
                // A typed preview ends here; zsh already reported the final edit.
                if self.commands.typed.as_mut().is_some_and(|t| t.end()) {
                    self.notice(b'e', 0);
                }
                let rule = self.catalog.running(line);
                self.commands.active = rule;
                match rule {
                    Some(rule) if rule != 0 => self.notice(b'r', rule),
                    _ if self.commands.preview.is_some() => self.notice(b'e', 0),
                    _ => {}
                }
                self.commands.preview = None;
            }
            ShellEvent::Done(status) => match self.commands.active.take() {
                Some(_) if status == 127 => self.notice(b'n', 0),
                Some(rule) if rule != 0 => {
                    let phase = match status {
                        0 => b'+',
                        130 => b'i',
                        _ => b'-',
                    };
                    self.notice(phase, rule);
                }
                _ => {}
            },
            ShellEvent::Read => {
                if self.commands.typed.as_mut().is_some_and(|t| t.end()) {
                    self.notice(b'e', 0);
                }
            }
        }
    }

    fn resized(&mut self, _cols: u16, _rows: u16) {
        self.prompt.clear_tail();
        self.echoed_input = None;
        self.pet.forget_food();
        self.food_deadline = None;
        self.pet.invalidate();
    }
}
