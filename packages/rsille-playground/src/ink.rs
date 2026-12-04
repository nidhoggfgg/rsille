//! A short-lived ink stroke anchored to the shell's actual cursor.
use rsille::render::area::Area;
use rsille_overlay::{Attach, Context, Overlay, Session, ShellEvent};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_millis(150);
const FRAME: Duration = Duration::from_millis(16);
type Point = (u16, u16); // (column, row), zero-based

pub fn run(splash: bool) -> io::Result<()> {
    Session::new().name("rsille ink").run(Ink {
        splash,
        ..Ink::default()
    })?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Gesture {
    Jump,
    Space,
}

struct Stroke {
    from: Point,
    to: Point,
    start: Instant,
    gesture: Gesture,
}

#[derive(Default)]
struct Ink {
    splash: bool,
    editing: bool,
    spaces: u8,
    cursor: Option<Point>,
    pending: Option<(Gesture, Instant)>,
    stroke: Option<Stroke>,
    painted: Vec<Area>,
    next_frame: Option<Instant>,
}

impl Ink {
    fn reset(&mut self) {
        self.pending = None;
        self.cursor = None;
        self.stroke = None;
        self.next_frame = None;
    }

    fn trail(&mut self, cx: &Context<'_>, out: &mut Vec<u8>, from: Point, to: Point, t: f32) {
        let distance = from.0.abs_diff(to.0).max(from.1.abs_diff(to.1));
        let steps = distance.clamp(1, 96);
        // Bow long strokes into the adjacent row so the ink has a visible
        // silhouette even when the command itself fills the whole line.
        let bend = if from.1 == to.1 && distance >= 8 && cx.rows > 1 {
            if to.1 + 1 < cx.rows {
                1.0
            } else {
                -1.0
            }
        } else {
            0.0
        };
        let mut previous = None;
        for i in 0..steps {
            let u = i as f32 / steps as f32;
            if u < t {
                continue;
            }
            let lerp = |a: u16, b: u16| a as f32 + (b as f32 - a as f32) * u;
            let y = lerp(from.1, to.1) + bend * 4.0 * u * (1.0 - u);
            let point = (lerp(from.0, to.0).round() as u16, y.round() as u16);
            if previous != Some(point) {
                let shade = ((0.3 + 0.7 * u) * (1.0 - t) * 125.0) as u8;
                self.mark(
                    cx,
                    out,
                    point,
                    if y - y.round() < -0.15 {
                        "⠉"
                    } else if y - y.round() > 0.15 {
                        "⣀"
                    } else {
                        "⠒"
                    },
                    shade,
                    false,
                );
                previous = Some(point);
            }
        }
    }

    fn mark(
        &mut self,
        cx: &Context<'_>,
        out: &mut Vec<u8>,
        point: Point,
        dot: &str,
        shade: u8,
        blanks_only: bool,
    ) {
        let (x, y) = point;
        let Some(cell) = cx.screen.as_ref().and_then(|s| s.grid().cell(y, x)) else {
            return;
        };
        // A mark must never split a glyph or repaint either half of the cursor cell.
        let width = if cell.is_wide() { 2 } else { 1 };
        if cell.is_wide_continuation()
            || self
                .cursor
                .is_some_and(|(col, row)| row == y && col >= x && col - x < width)
        {
            return;
        }
        let blank = !cell.has_contents() || cell.contents() == " ";
        if blanks_only && !blank {
            return;
        }
        let glyph = if blank { dot } else { cell.contents() };
        // Tint the existing letters along a stroke, using Braille for the gaps.
        write!(
            out,
            "\x1b[{};{}H\x1b[0;38;2;{};{};{}m{}",
            y + 1,
            x + 1,
            46 + shade / 2,
            98 + shade,
            120 + shade,
            glyph
        )
        .unwrap();
        self.painted
            .push(Area::new(point.into(), (width, 1).into()));
    }
}

impl Overlay for Ink {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        if attach.shell.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "rsille ink needs a bash, fish or zsh prompt",
            ));
        }
        Ok(())
    }

    fn shell(&mut self, event: ShellEvent<'_>) {
        if !matches!(event, ShellEvent::Edit(_)) {
            self.editing = matches!(event, ShellEvent::Prompt);
            self.reset();
        }
    }

    fn input(&mut self, bytes: &[u8]) {
        if !self.editing {
            return;
        }
        let gesture = match bytes {
            b"\x01" | b"\x05" | b"\x1bb" | b"\x1bf" | b"\x1b[1;5C" | b"\x1b[1;5D" | b"\x1b[H"
            | b"\x1b[F" | b"\x1bOH" | b"\x1bOF" => Some(Gesture::Jump),
            b" " if self.splash => {
                self.spaces = (self.spaces + 1) % 3;
                (self.spaces == 1).then_some(Gesture::Space)
            }
            _ => None,
        };
        self.pending = gesture.map(|g| (g, Instant::now()));
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        self.hide(cx, out);
        let Some(screen) = cx.screen.as_ref().filter(|_| self.editing && !cx.alternate) else {
            self.reset();
            return Ok(());
        };
        let (row, col) = screen.grid().cursor_position();
        let to = (col.min(cx.cols - 1), row);
        if let Some(from) = self.cursor.replace(to).filter(|p| *p != to) {
            self.stroke = None;
            if let Some((gesture, when)) = self.pending.take() {
                // Wait for the actual shell redraw. Keybindings can be customized
                // and a jump key at the edge of the line may do nothing.
                let cells = (i64::from(to.1) - i64::from(from.1)) * i64::from(cx.cols)
                    + i64::from(to.0)
                    - i64::from(from.0);
                let triggered = match gesture {
                    Gesture::Jump => cells.abs() >= 3,
                    Gesture::Space => cells == 1,
                };
                if triggered && cx.now.saturating_duration_since(when) < Duration::from_millis(300)
                {
                    self.stroke = Some(Stroke {
                        from,
                        to,
                        start: cx.now,
                        gesture,
                    });
                }
            }
        }

        self.next_frame = None;
        let Some(Stroke {
            from,
            to,
            start,
            gesture,
        }) = self.stroke
        else {
            return Ok(());
        };
        let age = cx.now.duration_since(start);
        if age >= LIFETIME {
            self.stroke = None;
            return Ok(());
        }
        let t = age.as_secs_f32() / LIFETIME.as_secs_f32();
        match gesture {
            Gesture::Jump => {
                self.trail(cx, out, from, to, t);
            }
            Gesture::Space => {
                let spread = if t < 0.45 { 1 } else { 2 };
                for (dx, dy, dot) in [(-spread, -1, "⢀"), (spread, -1, "⠄"), (spread, 0, "⠈")]
                {
                    if let (Some(x), Some(y)) =
                        (to.0.checked_add_signed(dx), to.1.checked_add_signed(dy))
                    {
                        self.mark(cx, out, (x, y), dot, ((1.0 - t) * 115.0) as u8, true);
                    }
                }
            }
        }
        if !self.painted.is_empty() {
            out.extend_from_slice(b"\x1b[0m");
        }
        self.next_frame = Some((cx.now + FRAME).min(start + LIFETIME));
        Ok(())
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        for area in self.painted.drain(..) {
            cx.erase(area, out);
        }
    }

    fn resized(&mut self, _: u16, _: u16) {
        self.painted.clear();
        self.reset();
    }

    fn wake_at(&mut self, _: Instant) -> Option<Instant> {
        self.next_frame
    }
}
