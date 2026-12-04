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
    LineJump,
    Jump,
    Type,
    Backspace,
    Delete,
    Complete,
    Space,
    Step,
    History,
    Yank,
    Transpose,
}

// Look at the text around the edit as well as the cursor. Delete leaves the
// cursor in place, as do edits to combining marks and some shell redraws.
fn edited_line(screen: &rsille_overlay::vt100::Screen, row: u16) -> String {
    let (rows, cols) = screen.size();
    let mut start = row;
    while start > 0 && screen.row_wrapped(start - 1) {
        start -= 1;
    }
    let mut end = row;
    while end + 1 < rows.get() && screen.row_wrapped(end) {
        end += 1;
    }
    screen.contents_between(start, 0, end, cols.get())
}

// fish negotiates the Kitty keyboard protocol. A Ctrl+letter press can then
// arrive as CSI <codepoint>[:alternate keys];5u instead of a C0 byte.
fn kitty_ctrl(key: &[u8]) -> Option<u8> {
    let params = std::str::from_utf8(key.strip_prefix(b"\x1b[")?.strip_suffix(b"u")?).ok()?;
    let (codes, modifiers) = params.split_once(';')?;
    let (modifiers, event) = modifiers.split_once(':').unwrap_or((modifiers, "1"));
    // Caps Lock and Num Lock are independent of the shortcut modifiers.
    let flags = modifiers.parse::<u8>().ok()?.checked_sub(1)?;

    let code = codes.split(':').next()?.parse::<u8>().ok()?;
    if code.is_ascii_lowercase() && flags & !(64 | 128) == 4 && matches!(event, "1" | "2") {
        Some(code - b'a' + 1)
    } else {
        None
    }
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
                .is_some_and(|before| *before != edited_line(screen, to.1))
        };
        match self.gesture {
            Gesture::LineJump | Gesture::Jump => cells.abs() >= 3,
            Gesture::Step => cells != 0,
            Gesture::Space => cells == 1,
            Gesture::Type | Gesture::Complete => cells > 0 || changed(),
            Gesture::Backspace => cells < 0 || changed(),
            Gesture::Delete | Gesture::History | Gesture::Yank | Gesture::Transpose => changed(),
        }
    }
}

impl Gesture {
    fn effects(self) -> &'static [Effect] {
        match self {
            Self::LineJump => &[Effect::Comet, Effect::Shadow],
            Self::Jump => &[Effect::Comet],
            Self::Type => &[Effect::Fountain],
            Self::Backspace => &[Effect::Vortex],
            Self::Delete => &[Effect::Shatter],
            Self::Complete => &[Effect::Bloom],
            Self::Space => &[Effect::Ripples],
            Self::Step => &[Effect::Chevron],
            Self::History => &[Effect::Pages],
            Self::Yank => &[Effect::Ribbon],
            Self::Transpose => &[Effect::Crossing],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    Comet,
    Shadow,
    Fountain,
    Vortex,
    Shatter,
    Bloom,
    Ripples,
    Chevron,
    Pages,
    Ribbon,
    Crossing,
}

impl Effect {
    fn lifetime(self) -> Duration {
        Duration::from_millis(match self {
            Self::Fountain => 340,
            Self::Comet => 310,
            Self::Shadow => 560,
            Self::Vortex | Self::Shatter => 340,
            Self::Ripples => 400,
            Self::Bloom => 490,
            Self::Chevron => 190,
            Self::Pages => 390,
            Self::Ribbon => 420,
            Self::Crossing => 320,
        })
    }
}

struct Stroke {
    from: Point,
    to: Point,
    start: Instant,
    effect: Effect,
}

#[derive(Default)]
struct Spark {
    splash: bool,
    editing: bool,
    spaces: u8,
    cursor: Option<Point>,
    pending: Option<Pending>,
    key_prefix: Vec<u8>,
    strokes: Vec<Stroke>,
    painted: Vec<Area>,
    next_frame: Option<Instant>,
}

impl Spark {
    fn reset(&mut self) {
        self.key_prefix.clear();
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
        glyph: effects::Glyph,
        [red, green, blue]: [u8; 3],
    ) {
        let (x, y) = point;
        let Some(grid) = cx.screen.as_ref().map(|s| s.grid()) else {
            return;
        };
        let Some(cell) = grid.cell(y, x) else {
            return;
        };
        // A mark must never split a glyph or repaint either half of the cursor cell.
        let width = if cell.is_wide() { 2 } else { 1 };
        // Erasing the rightmost cell can sever the terminal's soft wrap,
        // even if the original character is subsequently painted back.
        if (x + width == cx.cols && grid.row_wrapped(y))
            || cell.is_wide_continuation()
            || self
                .cursor
                .is_some_and(|(col, row)| row == y && col >= x && col - x < width)
        {
            return;
        }
        let blank = !cell.has_contents() || cell.contents() == " ";
        let mut utf8 = [0; 4];
        let text = match glyph {
            effects::Glyph::Dots(dots) if blank => dots.to_char().encode_utf8(&mut utf8),
            effects::Glyph::Dots(_) => cell.contents(),
            effects::Glyph::Block(block) => block.encode_utf8(&mut utf8),
        };
        write!(
            out,
            "\x1b[{};{}H\x1b[0;38;2;{};{};{}m{}",
            y + 1,
            x + 1,
            red,
            green,
            blue,
            text
        )
        .unwrap();
        if matches!(glyph, effects::Glyph::Block(_)) && width == 2 {
            out.extend_from_slice(text.as_bytes());
        }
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
        let mut prefix = std::mem::take(&mut self.key_prefix);
        let bytes = if prefix.is_empty() || bytes.contains(&0x1b) {
            bytes
        } else {
            prefix.extend_from_slice(bytes);
            &prefix
        };
        let start = bytes
            .iter()
            .rposition(|&byte| byte == 0x1b)
            .unwrap_or_else(|| bytes.len().saturating_sub(1));
        let key = &bytes[start..];
        // A PTY write may end in the middle of a key report.
        if key == b"\x1b"
            || key.strip_prefix(b"\x1b[").is_some_and(|params| {
                params.len() < 64 && params.iter().all(|b| (0x20..=0x3f).contains(b))
            })
        {
            self.key_prefix.extend_from_slice(key);
            return;
        }
        let ctrl = kitty_ctrl(key);
        let key = ctrl.as_ref().map_or(key, std::slice::from_ref);
        let gesture = match key {
            b"\x01" | b"\x05" => Some(Gesture::LineJump),
            b"\x1b[D" | b"\x1bOD" | b"\x02" | b"\x1b[C" | b"\x1bOC" | b"\x06" => {
                Some(Gesture::Step)
            }
            b"\x1b[A" | b"\x1bOA" | b"\x10" | b"\x1b[B" | b"\x1bOB" | b"\x0e" => {
                Some(Gesture::History)
            }
            b"\x19" => Some(Gesture::Yank),
            b"\x14" => Some(Gesture::Transpose),
            b"\x1bb" | b"\x1bf" | b"\x1b[1;5C" | b"\x1b[1;5D" | b"\x1b[H" | b"\x1b[F"
            | b"\x1bOH" | b"\x1bOF" => Some(Gesture::Jump),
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
                        self.strokes.retain(|s| s.effect == Effect::Fountain);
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
                        effect: *fastrand::choice(pending.gesture.effects())
                            .expect("every gesture has an effect"),
                    });
                    self.pending = None;
                }
            }
        }

        self.next_frame = None;
        self.strokes
            .retain(|s| cx.now.duration_since(s.start) < s.effect.lifetime());
        let mut frame = effects::Frame::default();
        for stroke in &self.strokes {
            let life = stroke.effect.lifetime();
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
                && !matches!(
                    pending.gesture,
                    Gesture::LineJump | Gesture::Jump | Gesture::Step | Gesture::Space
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

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_overlay::{CellPixels, Graphics, Screen};

    #[test]
    fn fish_ctrl_reports_survive_split_writes_and_optional_fields() {
        for (report, expected) in [
            (&b"\x1b[119;5u"[..], Some(Gesture::Backspace)),
            (b"\x1b[116::116;5u", Some(Gesture::Transpose)),
            (b"\x1b[121;133:2u", Some(Gesture::Yank)), // Ctrl + Num Lock, repeat
            (b"\x1b[116;5:3u", None),                  // release
            (b"\x1b[116;7u", None),                    // Ctrl + Alt
            (b"\x1b[?5u", None),                       // terminal query reply
        ] {
            for split in 1..report.len() {
                let mut spark = Spark {
                    editing: true,
                    ..Spark::default()
                };
                spark.input(&report[..split]);
                assert!(spark.pending.is_none());
                spark.input(&report[split..]);
                assert!(
                    spark.pending.map(|p| p.gesture) == expected,
                    "split {split} in {report:?}"
                );
            }
        }
    }

    #[test]
    fn history_ignores_movement_within_a_wrapped_line_but_sees_a_same_width_edit() {
        let mut shell = Screen::new(3, 8, (1, 1)).unwrap();
        shell.feed(b"echo abcdef");
        let pending = Pending {
            gesture: Gesture::History,
            when: Instant::now(),
            before: Some(edited_line(shell.grid(), 1)),
        };
        assert!(!pending.triggered(shell.grid(), (3, 1), (0, 0)));
        // Replace a character on the first row, leaving the suffix and cursor intact.
        shell.feed(b"\x1b[1;6HZ\x1b[2;4H");
        assert!(pending.triggered(shell.grid(), (3, 1), (3, 1)));
    }

    #[test]
    fn block_shadow_crosses_styled_wide_text_and_restores_its_soft_wrap() {
        let (cols, rows) = (15, 3);
        let mut shell = Screen::new(rows, cols, (1, 1)).unwrap();
        let command = "\x1b[32m你好 world 你好 wrapped\x1b[0m".as_bytes();
        shell.feed(command);
        let mut display = Screen::new(rows, cols, (1, 1)).unwrap();
        display.feed(command);
        assert!(shell.grid().row_wrapped(0));
        let expected = shell.grid().contents();
        let (row, col) = shell.grid().cursor_position();
        let now = Instant::now();
        let mut spark = Spark {
            editing: true,
            strokes: vec![Stroke {
                from: (0, 0),
                to: (col, row),
                start: now,
                effect: Effect::Shadow,
            }],
            ..Spark::default()
        };
        let mut screen = Some(shell);
        let mut cx = Context {
            now,
            epoch: now,
            cols,
            rows,
            cell: CellPixels {
                width: 8,
                height: 16,
            },
            graphics: Graphics::Text,
            alternate: false,
            screen: &mut screen,
        };
        let mut crossed = [false; 2];
        let duration = Effect::Shadow.lifetime().as_millis() as u64;
        for ms in (0..duration).step_by(16).chain([duration]) {
            cx.now = now + Duration::from_millis(ms);
            let mut bytes = Vec::new();
            spark.draw(&mut cx, &mut bytes).unwrap();
            display.consume(&bytes);
            for (row, seen) in crossed.iter_mut().enumerate() {
                *seen |= (0..cols)
                    .any(|x| display.grid().cell(row as u16, x).unwrap().contents() == "█");
            }
        }
        assert_eq!(crossed, [true, true]);
        assert_eq!(display.grid().contents(), expected);
        assert!(display.grid().row_wrapped(0));
        for y in 0..rows {
            for x in 0..cols {
                assert_eq!(
                    display.grid().cell(y, x),
                    cx.screen.as_ref().unwrap().grid().cell(y, x)
                );
            }
        }
    }
}
