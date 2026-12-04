//! Brief editing effects anchored to the shell's actual cursor.
mod effects;

use rsille::render::area::Area;
use rsille_overlay::{Attach, Context, Overlay, Session, ShellEvent};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const MAX_STROKES: usize = 4;
const FRAME: Duration = Duration::from_millis(16);
type Point = (u16, u16); // (column, row), zero-based

pub fn run(splash: bool) -> io::Result<()> {
    Session::new().name("rsille spark").run(Spark {
        splash,
        ..Spark::default()
    })?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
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

impl Gesture {
    fn lifetime(self) -> Duration {
        Duration::from_millis(match self {
            Self::Type => 340,
            Self::Jump => 310,
            Self::Backspace | Self::Delete => 340,
            Self::Space => 400,
            Self::Complete => 490,
        })
    }
}

struct Stroke {
    from: Point,
    to: Point,
    start: Instant,
    gesture: Gesture,
}

#[derive(Default)]
struct Spark {
    splash: bool,
    editing: bool,
    spaces: u8,
    cursor: Option<Point>,
    pending: Option<Pending>,
    strokes: Vec<Stroke>,
    painted: Vec<Area>,
    next_frame: Option<Instant>,
}

impl Spark {
    fn reset(&mut self) {
        self.pending = None;
        self.cursor = None;
        self.strokes.clear();
        self.next_frame = None;
    }

    fn mark(
        &mut self,
        cx: &Context<'_>,
        out: &mut Vec<u8>,
        point: Point,
        dot: char,
        [red, green, blue]: [u8; 3],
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
        let mut utf8 = [0; 4];
        let glyph = if blank {
            dot.encode_utf8(&mut utf8)
        } else {
            cell.contents()
        };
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
        // Neighboring dots often occupy one continuous strip of cells.
        if let Some(last) = self.painted.last_mut() {
            if last.y() == y && last.x() + last.width() == x {
                *last = Area::new(last.pos(), (last.width() + width, 1).into());
                return;
            }
        }
        self.painted
            .push(Area::new(point.into(), (width, 1).into()));
    }
}

impl Overlay for Spark {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        if attach.shell.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "rsille spark needs a bash, fish or zsh prompt",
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
            if from != to && self.pending.is_none() {
                self.strokes.clear();
            }
            if self.pending.as_ref().is_some_and(|p| {
                cx.now.saturating_duration_since(p.when) >= Duration::from_millis(300)
            }) {
                self.pending = None;
            }
            if let Some(pending) = &self.pending {
                if pending.triggered(screen.grid(), from, to) {
                    // Keep a few overlapping type strikes so a fast phrase
                    // leaves a continuous wake. Other gestures start cleanly.
                    if pending.gesture == Gesture::Type && from.1 == to.1 {
                        self.strokes.retain(|s| s.gesture == Gesture::Type);
                        if self.strokes.len() == MAX_STROKES {
                            self.strokes.remove(0);
                        }
                    } else {
                        self.strokes.clear();
                    }
                    self.strokes.push(Stroke {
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
        self.strokes
            .retain(|s| cx.now.duration_since(s.start) < s.gesture.lifetime());
        let mut frame = effects::Frame::default();
        for stroke in &self.strokes {
            let life = stroke.gesture.lifetime();
            let t = cx.now.duration_since(stroke.start).as_secs_f32() / life.as_secs_f32();
            frame.paint(stroke, t, cx.cols, cx.rows);
            let next = (cx.now + FRAME).min(stroke.start + life);
            self.next_frame = Some(self.next_frame.unwrap_or(next).min(next));
        }
        for (point, dot, color) in frame.cells() {
            self.mark(cx, out, point, dot, color);
        }
        if !self.painted.is_empty() {
            out.extend_from_slice(b"\x1b[0m");
        }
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
