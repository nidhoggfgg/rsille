//! Brief editing effects anchored to the shell's actual cursor.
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
    Type,
    Backspace,
    Delete,
    Complete,
    Space,
}

// Look at the text around the edit as well as the cursor. Delete leaves the
// cursor in place, as do edits to combining marks and some shell redraws.
fn edited_line(screen: &rsille_overlay::vt100::Screen, row: u16) -> String {
    let (rows, cols) = screen.size();
    let mut end = row;
    while end + 1 < rows.get() && screen.row_wrapped(end) {
        end += 1;
    }
    screen.contents_between(row, 0, end, cols.get())
}

struct Pending {
    gesture: Gesture,
    when: Instant,
    before: Option<String>,
}

impl Pending {
    fn triggered(&self, screen: &rsille_overlay::vt100::Screen, from: Point, to: Point) -> bool {
        let cells = (i64::from(to.1) - i64::from(from.1)) * i64::from(screen.size().1.get())
            + i64::from(to.0)
            - i64::from(from.0);
        let changed = || {
            self.before
                .as_ref()
                .is_some_and(|before| *before != edited_line(screen, from.1))
        };
        match self.gesture {
            Gesture::Jump => cells.abs() >= 3,
            Gesture::Space => cells == 1,
            Gesture::Type | Gesture::Complete => cells > 0 || changed(),
            Gesture::Backspace => cells < 0 || changed(),
            Gesture::Delete => changed(),
        }
    }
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
    pending: Option<Pending>,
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
                    [46 + shade / 2, 98 + shade, 120 + shade],
                    false,
                );
                previous = Some(point);
            }
        }
    }

    fn particles(
        &mut self,
        cx: &Context<'_>,
        out: &mut Vec<u8>,
        to: Point,
        gesture: Gesture,
        t: f32,
    ) {
        // Fold the accent row into the viewport at the upper edge. Keep one
        // fleck beside the cursor so the gesture also reads on a single row.
        let dy = if to.1 == 0 && cx.rows > 1 { 1 } else { -1 };
        let outward = if t < 0.45 { 1 } else { 2 };
        let inward = 3 - outward;
        let (dots, rgb): ([(i16, i16, &str); 3], [u8; 3]) = match gesture {
            Gesture::Type => (
                [
                    (-1, 0, "⠂"),
                    (0, dy, if t < 0.45 { "⡀" } else { "⠁" }),
                    (outward, dy, "⠈"),
                ],
                [94, 238, 177],
            ),
            Gesture::Backspace => (
                [(inward, 0, "⠤"), (inward, dy, "⠢"), (inward - 1, dy, "⡀")],
                [255, 166, 80],
            ),
            Gesture::Delete => (
                [
                    (outward, 0, "⠒"),
                    (outward, dy, "⠔"),
                    (outward + 1, dy, "⠈"),
                ],
                [246, 116, 160],
            ),
            Gesture::Complete => (
                [(-outward, dy, "⠑"), (0, dy, "⠺"), (outward, dy, "⠊")],
                [180, 138, 255],
            ),
            Gesture::Space => (
                [(-outward, dy, "⢀"), (outward, dy, "⠄"), (outward, 0, "⠈")],
                [103, 213, 235],
            ),
            Gesture::Jump => return,
        };
        let color = rgb.map(|channel| (f32::from(channel) * (1.0 - 0.65 * t)) as u8);
        for (dx, dy, dot) in dots {
            if let Some(y) = to.1.checked_add_signed(dy) {
                let x = to.0.saturating_add_signed(dx).min(cx.cols - 1);
                self.mark(
                    cx,
                    out,
                    (x, y),
                    dot,
                    color,
                    matches!(gesture, Gesture::Space),
                );
            }
        }
    }

    fn mark(
        &mut self,
        cx: &Context<'_>,
        out: &mut Vec<u8>,
        point: Point,
        dot: &str,
        [red, green, blue]: [u8; 3],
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
            red,
            green,
            blue,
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
        // A fast edit can arrive in one PTY write. Animate its last key when
        // the shell echoes the batch, and treat escape sequences as units.
        let start = bytes
            .iter()
            .rposition(|&byte| byte == 0x1b)
            .unwrap_or_else(|| bytes.len().saturating_sub(1));
        let gesture = match &bytes[start..] {
            b"\x01" | b"\x05" | b"\x1bb" | b"\x1bf" | b"\x1b[1;5C" | b"\x1b[1;5D" | b"\x1b[H"
            | b"\x1b[F" | b"\x1bOH" | b"\x1bOF" => Some(Gesture::Jump),
            b"\x04" | b"\x1b[3~" | b"\x0b" => Some(Gesture::Delete),
            b"\t" => Some(Gesture::Complete),
            b"\x17" | b"\x15" => Some(Gesture::Backspace),
            b"\x08" | b"\x7f" => Some(Gesture::Backspace),
            b" " if self.splash && bytes == b" " => {
                self.spaces = (self.spaces + 1) % 3;
                Some(if self.spaces == 1 {
                    Gesture::Space
                } else {
                    Gesture::Type
                })
            }
            // UTF-8 may arrive across reads. Confirm text or cursor movement
            // on the child's screen before painting even for a partial read.
            [32..=126 | 128..=255] => Some(Gesture::Type),
            _ => None,
        };
        self.pending = gesture.map(|gesture| Pending {
            gesture,
            when: Instant::now(),
            before: None,
        });
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        self.hide(cx, out);
        let Some(screen) = cx.screen.as_ref().filter(|_| self.editing && !cx.alternate) else {
            self.reset();
            return Ok(());
        };
        let (row, col) = screen.grid().cursor_position();
        let to = (col.min(cx.cols - 1), row);
        if let Some(from) = self.cursor.replace(to) {
            if from != to {
                self.stroke = None;
            }
            if self.pending.as_ref().is_some_and(|p| {
                cx.now.saturating_duration_since(p.when) >= Duration::from_millis(300)
            }) {
                self.pending = None;
            }
            if let Some(pending) = &self.pending {
                if pending.triggered(screen.grid(), from, to) {
                    self.stroke = Some(Stroke {
                        from,
                        to,
                        start: cx.now,
                        gesture: pending.gesture,
                    });
                    self.pending = None;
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
            _ => self.particles(cx, out, to, gesture, t),
        }
        if !self.painted.is_empty() {
            out.extend_from_slice(b"\x1b[0m");
        }
        self.next_frame = Some((cx.now + FRAME).min(start + LIFETIME));
        Ok(())
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        // The session hides the overlay before applying a new child-output
        // batch. The shadow screen still contains the pre-edit line here.
        if let (Some(pending), Some(screen), Some((_, row))) =
            (&mut self.pending, cx.screen.as_ref(), self.cursor)
        {
            if pending.before.is_none()
                && matches!(
                    pending.gesture,
                    Gesture::Delete | Gesture::Backspace | Gesture::Type | Gesture::Complete
                )
            {
                pending.before = Some(edited_line(screen.grid(), row));
            }
        }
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
