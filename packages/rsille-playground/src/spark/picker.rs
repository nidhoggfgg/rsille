use super::{
    CellSpan, Context, Effect, EffectKind, Gesture, Overlay, Settings, Spark, Stroke, FRAME,
};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use rsille_overlay::{CellPixels, Graphics, Screen};
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

fn preview_rows(rows: u16) -> u16 {
    (rows / 3).clamp(5, 9)
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            SetAttribute(Attribute::Reset),
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

pub(super) fn run(path: &Path, mut settings: Settings) -> io::Result<()> {
    let original = settings.clone();
    terminal::enable_raw_mode()?;
    let guard = TerminalGuard;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, Hide)?;
    let mut selected = 0;
    let mut page_size = 0;
    let mut redraw = true;
    let mut preview = None;
    let mut bytes = Vec::new();
    loop {
        let kind = EffectKind::ALL[selected];
        if redraw {
            let (cols, rows) = terminal::size()?;
            bytes.clear();
            queue!(bytes, Hide, Clear(ClearType::All), MoveTo(0, 0))?;
            preview = if cols >= 36 && rows >= 11 {
                page_size = menu(&mut bytes, cols, rows, selected, &settings, path)?;
                Some(Preview::new(
                    kind,
                    cols.min(80),
                    preview_rows(rows),
                    settings.cover_output,
                ))
            } else {
                queue!(bytes, Print("Resize to 36 x 11 (Esc to exit)"))?;
                None
            };
            out.write_all(&bytes)?;
            redraw = false;
        }
        let timeout = if let Some(sample) = &mut preview {
            bytes.clear();
            let delay = sample.draw(Instant::now(), &mut bytes)?;
            out.write_all(&bytes)?;
            delay
        } else {
            Duration::from_secs(60)
        };
        out.flush()?;
        if !event::poll(timeout)? {
            continue;
        }
        match event::read()? {
            Event::Resize(..) => redraw = true,
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(())
                    }
                    _ if preview.is_none() => continue,
                    KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => {
                        selected = (selected + 1).min(EffectKind::ALL.len() - 1)
                    }
                    KeyCode::PageUp => selected = selected.saturating_sub(page_size),
                    KeyCode::PageDown => {
                        selected = (selected + page_size).min(EffectKind::ALL.len() - 1)
                    }
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        settings.bottom_margin = settings.bottom_margin.saturating_add(1);
                    }
                    KeyCode::Char('-') => {
                        settings.bottom_margin = settings.bottom_margin.saturating_sub(1);
                    }
                    KeyCode::Char('c')
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        settings.cover_output = !settings.cover_output;
                    }
                    KeyCode::Char(' ') => {
                        settings.overrides.insert(kind, !settings.enabled(kind));
                    }
                    KeyCode::Char('r') => {
                        settings.overrides.remove(&kind);
                    }
                    KeyCode::Enter => {
                        drop(guard);
                        return settings.save_changes(path, &original).map_err(|e| {
                            io::Error::new(e.kind(), format!("{}: {e}", path.display()))
                        });
                    }
                    _ => continue,
                }
                redraw = true;
            }
            _ => {}
        }
    }
}

// Leave the final column free to avoid wrapping the help or a long config path.
fn line(out: &mut Vec<u8>, col: u16, row: u16, cols: u16, text: &str) -> io::Result<()> {
    use unicode_width::UnicodeWidthChar;
    let mut width = usize::from(col);
    queue!(out, MoveTo(col, row))?;
    for ch in text.chars().filter(|ch| !ch.is_control()) {
        width += ch.width().unwrap_or(0);
        if width >= usize::from(cols) {
            break;
        }
        write!(out, "{ch}")?;
    }
    Ok(())
}

impl EffectKind {
    fn shell_keys(self) -> &'static str {
        match self.gesture() {
            Gesture::Type if self == Self::Relay => "Type 3+ letters quickly",
            Gesture::Type if self == Self::Scope => "Type a few letters",
            Gesture::Type => "Type a letter",
            Gesture::Jump if self == Self::ComicPanels => "Home/End across rows",
            Gesture::Space if self == Self::Seismic => "Space after 4+ chars",
            Gesture::Jump => "Home/End or Ctrl+A/Ctrl+E",
            Gesture::Step => "Left/Right",
            Gesture::Complete => "Tab or Shift+Tab",
            Gesture::Backspace => "Backspace",
            Gesture::Delete => "Delete or Ctrl+D",
            Gesture::CutWord => "Ctrl+W",
            Gesture::Yank => "Ctrl+Y or paste",
            Gesture::Space => "Space (every third press)",
            Gesture::History => "Up/Down",
            Gesture::Transpose => "Ctrl+T",
        }
    }
}

fn menu(
    out: &mut Vec<u8>,
    cols: u16,
    rows: u16,
    selected: usize,
    settings: &Settings,
    path: &Path,
) -> io::Result<usize> {
    let header = preview_rows(rows);
    let effects = EffectKind::ALL;
    let total = effects.len();
    // Catalog names and key hints are ASCII. Measure the whole list so paging
    // never shifts columns when a longer name enters or leaves the viewport.
    let name_width = effects.iter().map(|kind| kind.name().len()).max().unwrap();
    let hint_width = effects
        .iter()
        .map(|kind| kind.shell_keys().len())
        .max()
        .unwrap();
    let gesture_width = effects
        .iter()
        .map(|kind| kind.gesture().label().len())
        .max()
        .unwrap();
    // Gesture + " [x] " + name + " *  " precede the shell keys.
    let hint_offset = gesture_width + 5 + name_width + 4;
    let stacked = usize::from(cols) < 2 + hint_offset + hint_width + 1;
    let row_height = if stacked { 2 } else { 1 };
    // At the minimum height, give the last row to the controls instead of the path.
    let show_path = rows - header >= 5 + row_height;
    let footer = rows - 3 - u16::from(show_path);
    let visible = usize::from((footer - header - 1) / row_height).min(total);
    let start = selected.saturating_sub(visible / 2).min(total - visible);
    let item_col = if visible < total { 2 } else { 1 };
    let position = selected + 1;
    if stacked {
        line(
            out,
            1,
            header,
            cols,
            &format!("Spark {position}/{total}   [x] on   * override"),
        )?;
    } else {
        line(
            out,
            1,
            header,
            cols,
            &format!("Spark effects {position}/{total}   * override"),
        )?;
        line(
            out,
            item_col + hint_offset as u16,
            header,
            cols,
            "Shell keys",
        )?;
    }
    if visible < total {
        let track = visible * usize::from(row_height);
        let thumb = (track * visible / total).max(1);
        let top = start * (track - thumb) / (total - visible);
        for offset in 0..track {
            let mark = if (top..top + thumb).contains(&offset) {
                '█'
            } else {
                '│'
            };
            queue!(out, MoveTo(0, header + 1 + offset as u16), Print(mark))?;
        }
    }
    for (index, &kind) in EffectKind::ALL[start..start + visible].iter().enumerate() {
        let active = start + index == selected;
        if active {
            queue!(out, SetAttribute(Attribute::Reverse))?;
        }
        let checked = if settings.enabled(kind) { 'x' } else { ' ' };
        let overridden = if settings.overrides.contains_key(&kind) {
            '*'
        } else {
            ' '
        };
        let item = format!(
            "{:<gesture_width$} [{checked}] {:<name_width$} {overridden}",
            kind.gesture().label(),
            kind.name()
        );
        let row = header + 1 + index as u16 * row_height;
        if stacked {
            line(out, item_col, row, cols, &item)?;
            line(
                out,
                item_col,
                row + 1,
                cols,
                &format!("  Keys  {}", kind.shell_keys()),
            )?;
        } else {
            line(
                out,
                item_col,
                row,
                cols,
                &format!("{item}  {}", kind.shell_keys()),
            )?;
        }
        if active {
            queue!(out, SetAttribute(Attribute::Reset))?;
        }
    }
    line(out, 1, footer, cols, "↑/↓ move  PgUp/PgDn  Space toggle")?;
    let cover = if settings.cover_output { "on" } else { "off" };
    let options = if cols >= 52 {
        format!(
            "-/+ bottom margin: {} rows  c cover output: {cover}",
            settings.bottom_margin
        )
    } else {
        format!("-/+ margin: {}  c cover: {cover}", settings.bottom_margin)
    };
    line(out, 1, footer + 1, cols, &options)?;
    line(
        out,
        1,
        footer + 2,
        cols,
        "r default  Enter save  Esc cancel",
    )?;
    if show_path {
        line(out, 1, rows - 1, cols, &path.display().to_string())?;
    }
    Ok(visible)
}

const COMMAND_COL: u16 = 5;
const BEFORE_EDIT: Duration = Duration::from_millis(310);
const BETWEEN_KEYS: Duration = Duration::from_millis(85);
const AFTER_EFFECT: Duration = Duration::from_millis(320);

// All sample commands are ASCII, so byte offsets are also terminal columns.
#[derive(Clone, Copy)]
struct CommandLine {
    text: &'static str,
    caret: usize,
}

impl CommandLine {
    fn end(text: &'static str) -> Self {
        Self {
            text,
            caret: text.len(),
        }
    }

    fn at(self, caret: usize) -> Self {
        Self { caret, ..self }
    }
}

struct Sample {
    before: CommandLine,
    after: CommandLine,
}

impl Sample {
    fn new(gesture: Gesture, cols: u16) -> Self {
        let end = CommandLine::end;
        // Leave space beyond the destination for the arriving particles.
        let command = end(if cols >= 54 {
            "cat spark-terminal-animation-preview.rs"
        } else {
            "cat spark-preview.rs"
        });
        let (before, after) = match gesture {
            Gesture::Complete => (end("cat spa"), command),
            Gesture::Jump => (command.at(0), command),
            Gesture::Step => (command.at(0), command),
            Gesture::Type => (
                end(""),
                end(if cols >= 54 {
                    "cargo test -p rsille-playground --bin rsille"
                } else {
                    "cargo test --workspace"
                }),
            ),
            Gesture::Backspace => (end("echo debug:spark").at(11), end("echo spark").at(5)),
            Gesture::Delete => (end("echo debug:spark").at(5), end("echo spark").at(5)),
            Gesture::CutWord => (command, end("cat ")),
            Gesture::Yank => (end("cat "), command),
            Gesture::Space => (end("echo"), end("echo ")),
            Gesture::History => (end("git log --oneline"), end("cargo test --lib")),
            Gesture::Transpose => (end("git statsu"), end("git status")),
        };
        Self { before, after }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Start,
    EditAt(Instant),
    ReplayAt(Instant),
}

struct Preview {
    kind: EffectKind,
    cols: u16,
    rows: u16,
    cover_output: bool,
    sample: Sample,
    history_older: bool,
    screen: Option<Screen>,
    spark: Spark,
    phase: Phase,
}

impl Preview {
    fn new(kind: EffectKind, cols: u16, rows: u16, cover_output: bool) -> Self {
        Self {
            kind,
            cols,
            rows,
            cover_output,
            history_older: true,
            sample: match kind {
                EffectKind::HardDrop => Sample {
                    before: CommandLine::end("git che"),
                    after: CommandLine::end("git checkout"),
                },
                EffectKind::ComicPanels => {
                    let commands = [
                        "cargo test --workspace --release --all-features",
                        "cargo test --workspace --release --all-features --no-fail-fast",
                        "cargo test --workspace --release --all-features --no-fail-fast -- --show-output --test-threads=1",
                    ];
                    let line = CommandLine::end(
                        commands
                            .into_iter()
                            .find(|cmd| cmd.len() >= usize::from(cols) + 3)
                            .expect("preview width is at most 80 columns"),
                    );
                    Sample {
                        before: line.at(0),
                        after: line,
                    }
                }
                EffectKind::Seismic => Sample {
                    before: CommandLine::end("echo supernova"),
                    after: CommandLine::end("echo supernova "),
                },
                EffectKind::Rollup => Sample {
                    before: CommandLine::end("cat README.md"),
                    after: CommandLine::end("cat "),
                },
                EffectKind::Unroll => Sample {
                    before: CommandLine::end("cat "),
                    after: CommandLine::end("cat README.md"),
                },
                EffectKind::TerrainScan => Sample {
                    before: CommandLine::end("cd src/pla"),
                    after: CommandLine::end("cd src/playground/spark/"),
                },
                EffectKind::Scope => Sample {
                    before: CommandLine::end(""),
                    after: CommandLine::end("echo spark"),
                },
                EffectKind::Etching => Sample {
                    before: CommandLine::end("git log --stat"),
                    after: CommandLine::end("git log --oneline"),
                },
                EffectKind::Inkbrush => Sample {
                    before: CommandLine::end("cd src/ren"),
                    after: CommandLine::end("cd src/render/"),
                },
                EffectKind::GravityWell => Sample {
                    before: CommandLine::end("echo stardust"),
                    after: CommandLine::end("echo "),
                },
                EffectKind::GravityReturn => Sample {
                    before: CommandLine::end("echo "),
                    after: CommandLine::end("echo stardust"),
                },
                _ => Sample::new(kind.gesture(), cols),
            },
            screen: Screen::new(rows, cols, (1, 1)),
            spark: Spark::default(),
            phase: Phase::Start,
        }
    }

    fn caret(&self, line: CommandLine) -> (u16, u16) {
        let offset = COMMAND_COL + line.caret as u16;
        (offset % self.cols, self.rows / 2 + offset / self.cols)
    }

    fn show_line(&mut self, line: CommandLine, out: &mut Vec<u8>) -> io::Result<()> {
        let row = self.rows / 2;
        let start = out.len();
        for y in 0..self.rows {
            queue!(out, MoveTo(0, y), Clear(ClearType::CurrentLine))?;
        }
        let (col, caret_row) = self.caret(line);
        queue!(
            out,
            MoveTo(COMMAND_COL - 2, row),
            Print("$ "),
            Print(line.text),
            MoveTo(col, caret_row),
            Show
        )?;
        self.screen.as_mut().unwrap().feed(&out[start..]);
        self.spark = Spark {
            settings: Settings {
                cover_output: self.cover_output,
                ..Settings::default()
            },
            editing: true,
            cursor: Some((col, caret_row)),
            ..Spark::default()
        };
        Ok(())
    }

    fn apply_edit(&mut self, now: Instant, out: &mut Vec<u8>) -> io::Result<()> {
        let gesture = self.kind.gesture();
        let grid = self.screen.as_ref().unwrap().grid();
        let (row, col) = grid.cursor_position();
        let before = CellSpan::capture(grid, gesture);
        let target = self.sample.after;
        // Restore the real command before changing its cells, just as a shell echo does.
        self.spark.hide(
            &mut preview_context(now, self.cols, self.rows, &mut self.screen),
            out,
        );
        let start = out.len();
        let (target_col, target_row) = self.caret(target);
        queue!(out, MoveTo(col, row))?;
        match gesture {
            Gesture::Type => {
                let i = usize::from(col - COMMAND_COL);
                queue!(out, Print(&target.text[i..i + 1]))?;
            }
            Gesture::Step => {
                let next = if col < target_col { col + 1 } else { col - 1 };
                queue!(out, MoveTo(next, row))?;
            }
            Gesture::Backspace | Gesture::Delete => {
                let next = col - u16::from(gesture == Gesture::Backspace);
                queue!(out, MoveTo(next, row))?;
                out.extend_from_slice(b"\x1b[P"); // DCH shifts the suffix one cell to the left.
            }
            Gesture::Jump => queue!(out, MoveTo(target_col, target_row))?,
            _ => {
                queue!(
                    out,
                    MoveTo(COMMAND_COL, row),
                    Clear(ClearType::UntilNewLine),
                    Print(target.text),
                    MoveTo(target_col, row)
                )?;
            }
        }
        let screen = self.screen.as_mut().unwrap();
        screen.feed(&out[start..]);
        let grid = screen.grid();
        let (next_row, next_col) = grid.cursor_position();
        let to = (next_col, next_row);
        self.spark.cursor = Some(to);
        let next_key = match gesture {
            Gesture::Type if next_col < target_col => Some(if self.kind == EffectKind::Scope {
                Duration::from_millis([74, 90, 230, 65, 190][usize::from(col - COMMAND_COL) % 5])
            } else {
                BETWEEN_KEYS
            }),
            Gesture::Step if next_col != target_col => Some(Duration::from_millis(160)),
            Gesture::Backspace | Gesture::Delete
                if grid.contents_between(row, COMMAND_COL, row, self.cols) != target.text =>
            {
                Some(if self.kind == EffectKind::Chomp {
                    BETWEEN_KEYS
                } else {
                    Duration::from_millis(225)
                })
            }
            _ => None,
        };
        if matches!(self.kind, EffectKind::Scope | EffectKind::Relay) {
            self.spark.track_typing((col, row), to, now);
            let required_hits = if self.kind == EffectKind::Relay { 3 } else { 2 };
            if self.spark.hits.len() < required_hits {
                self.phase = Phase::EditAt(now + next_key.unwrap_or(BETWEEN_KEYS));
                return Ok(());
            }
        }
        let effect = self
            .kind
            .build(
                Some(before),
                grid,
                &self.spark.hits,
                self.history_older,
                0.0,
                super::span::last_row(grid, row.max(next_row)),
            )
            .unwrap();
        self.phase = match next_key {
            Some(delay) => Phase::EditAt(now + delay),
            None => Phase::ReplayAt(now + preview_lifetime(&effect) + AFTER_EFFECT),
        };
        self.spark.push_stroke(Stroke {
            from: (col, row),
            to,
            start: now,
            effect,
        });
        Ok(())
    }

    fn draw(&mut self, now: Instant, out: &mut Vec<u8>) -> io::Result<Duration> {
        match self.phase {
            Phase::ReplayAt(at) if now < at => {}
            Phase::ReplayAt(_)
                if matches!(self.kind.gesture(), Gesture::Jump | Gesture::Step)
                    || matches!(
                        self.kind,
                        EffectKind::TapeSeek
                            | EffectKind::Etching
                            | EffectKind::HardCut
                            | EffectKind::DitherDrift
                    ) =>
            {
                self.history_older = !self.history_older;
                std::mem::swap(&mut self.sample.before, &mut self.sample.after);
                self.apply_edit(now, out)?;
            }
            Phase::Start | Phase::ReplayAt(_) => {
                self.show_line(self.sample.before, out)?;
                self.phase = Phase::EditAt(now + BEFORE_EDIT);
                return Ok(BEFORE_EDIT);
            }
            Phase::EditAt(at) if now >= at => self.apply_edit(now, out)?,
            Phase::EditAt(_) => {}
        }
        // Drive the existing renderer with preview time while polling keys in real time.
        let frame_time = self.spark.strokes.first().map_or(now, |stroke| {
            // Overlapping typing strokes share one clock, including their start times.
            if matches!(
                stroke.effect,
                Effect::Ember | Effect::Fountain | Effect::Scope(_) | Effect::Chomp { .. }
            ) {
                return now;
            }
            let life = stroke.effect.lifetime();
            let elapsed = now.duration_since(stroke.start);
            let progress = elapsed.as_secs_f64() / preview_lifetime(&stroke.effect).as_secs_f64();
            stroke.start + life.mul_f64(progress.min(1.0))
        });
        let mut cx = preview_context(frame_time, self.cols, self.rows, &mut self.screen);
        self.spark.draw(&mut cx, out)?;
        // Marks move the terminal cursor as they paint. Return it to the sample caret.
        if let Some((col, row)) = self.spark.cursor {
            queue!(out, MoveTo(col, row))?;
        }
        let deadline = match self.phase {
            Phase::EditAt(at) | Phase::ReplayAt(at) => at,
            Phase::Start => unreachable!(),
        };
        let wait = deadline.saturating_duration_since(now);
        Ok(if self.spark.next_frame.is_some() {
            FRAME.min(wait)
        } else {
            wait
        })
    }
}

fn preview_context(now: Instant, cols: u16, rows: u16, screen: &mut Option<Screen>) -> Context<'_> {
    Context {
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
        support: rsille_overlay::ScreenSupport::Primary,
        screen,
    }
}

fn preview_lifetime(effect: &Effect) -> Duration {
    match effect {
        Effect::Ember | Effect::Fountain | Effect::Scope(_) | Effect::Chomp { .. } => {
            effect.lifetime()
        }
        _ => effect
            .lifetime()
            .mul_f64(1.6)
            .max(Duration::from_millis(850)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_shows_the_prefix_before_animating_only_the_added_text() {
        for (cols, rows) in [(36, 11), (80, 30)] {
            let rows = preview_rows(rows);
            let mut preview = Preview::new(EffectKind::Flipboard, cols, rows, true);
            let mut display = Screen::new(rows, cols, (1, 1)).unwrap();
            let start = Instant::now();
            let mut frame = |preview: &mut Preview, at| {
                let mut bytes = Vec::new();
                preview.draw(at, &mut bytes).unwrap();
                display.feed(&bytes);
                display.grid().contents().trim().to_owned()
            };
            assert_eq!(frame(&mut preview, start), "$ cat spa");
            let edit = start + BEFORE_EDIT;
            assert_eq!(
                frame(&mut preview, edit - Duration::from_millis(1)),
                "$ cat spa"
            );
            assert!(frame(&mut preview, edit).starts_with("$ cat spa"));
            let stroke = &preview.spark.strokes[0];
            let super::super::Effect::Flipboard(span) = &stroke.effect else {
                panic!("expected flipboard");
            };
            assert_eq!(span.point(0, cols), stroke.from);
            assert_eq!(
                span.cells.len(),
                preview.sample.after.caret - "cat spa".len()
            );
            assert!(stroke.to.0 + 4 < cols);
            let end = edit + preview_lifetime(&stroke.effect);
            let expected = format!("$ {}", preview.sample.after.text);
            assert_eq!(frame(&mut preview, end), expected);
            assert_eq!(frame(&mut preview, end + AFTER_EFFECT), "$ cat spa");
        }
    }

    #[test]
    fn long_jump_effects_keep_animating_between_the_two_ends() {
        for &kind in &[
            EffectKind::Portals,
            EffectKind::Comet,
            EffectKind::Shadow,
            EffectKind::Grapple,
        ] {
            let mut preview = Preview::new(kind, 80, 9, true);
            let mut out = Vec::new();
            let start = Instant::now();
            preview.draw(start, &mut out).unwrap();
            let home = COMMAND_COL;
            let end = home + preview.sample.after.text.len() as u16;
            let mut at = start + BEFORE_EDIT;
            for (from, to) in [(home, end), (end, home), (home, end)] {
                out.clear();
                preview.draw(at, &mut out).unwrap();
                let stroke = &preview.spark.strokes[0];
                assert_eq!((stroke.from.0, stroke.to.0), (from, to));
                let Phase::ReplayAt(next) = preview.phase else {
                    panic!("expected another jump");
                };
                at = next;
            }
        }
    }

    #[test]
    fn each_typed_letter_lights_immediately_while_the_previous_letters_cool() {
        use rsille_overlay::vt100::Color;
        let mut preview = Preview::new(EffectKind::Ember, 36, 5, true);
        let mut display = Screen::new(5, 36, (1, 1)).unwrap();
        let mut out = Vec::new();
        let start = Instant::now();
        preview.draw(start, &mut out).unwrap();
        display.feed(&out);
        let warm_white = Color::Rgb(255, 249, 212);
        for (i, ch) in "cargo".char_indices() {
            let Phase::EditAt(at) = preview.phase else {
                panic!("expected another key");
            };
            out.clear();
            preview.draw(at, &mut out).unwrap();
            display.feed(&out);
            let x = COMMAND_COL + i as u16;
            let cell = display.grid().cell(2, x).unwrap();
            assert_eq!(cell.contents(), ch.to_string());
            assert_eq!(cell.fgcolor(), warm_white);
            if i > 0 {
                let color = display.grid().cell(2, x - 1).unwrap().fgcolor();
                assert!(matches!(color, Color::Rgb(..)) && color != warm_white);
            }
        }
        // The trail is bounded just as it is in a real Spark session.
        assert_eq!(
            display.grid().cell(2, COMMAND_COL).unwrap().fgcolor(),
            Color::Default
        );
    }

    #[test]
    fn cursor_step_visits_every_column_in_both_directions() {
        let mut preview = Preview::new(EffectKind::Chevron, 36, 5, true);
        let mut out = Vec::new();
        let start = Instant::now();
        preview.draw(start, &mut out).unwrap();
        let length = preview.sample.after.caret as u16;
        let mut previous = 0;
        for next in (1..=length).chain((0..length).rev()).chain([1]) {
            let (Phase::EditAt(at) | Phase::ReplayAt(at)) = preview.phase else {
                panic!("expected cursor movement");
            };
            out.clear();
            preview.draw(at, &mut out).unwrap();
            let stroke = &preview.spark.strokes[0];
            assert_eq!(
                (stroke.from.0, stroke.to.0),
                (COMMAND_COL + previous, COMMAND_COL + next)
            );
            previous = next;
        }
    }

    #[test]
    fn backspace_and_delete_remove_the_same_word_one_character_at_a_time() {
        for kind in [EffectKind::Vortex, EffectKind::Shatter] {
            let mut preview = Preview::new(kind, 36, 5, true);
            let mut out = Vec::new();
            preview.draw(Instant::now(), &mut out).unwrap();
            let word = "debug:";
            for deleted in 1..=word.len() {
                let Phase::EditAt(at) = preview.phase else {
                    panic!("expected another deletion");
                };
                out.clear();
                preview.draw(at, &mut out).unwrap();
                let (remaining, caret) = if kind == EffectKind::Vortex {
                    (&word[..word.len() - deleted], 11 - deleted)
                } else {
                    (&word[deleted..], 5)
                };
                let grid = preview.screen.as_ref().unwrap().grid();
                assert_eq!(grid.contents().trim(), format!("$ echo {remaining}spark"));
                assert_eq!(grid.cursor_position(), (2, COMMAND_COL + caret as u16));
            }
            assert!(matches!(preview.phase, Phase::ReplayAt(_)));
        }
    }

    #[test]
    fn effect_columns_stay_aligned_and_readable_across_pages() {
        for (cols, rows) in [(36, 11), (60, 24), (80, 30), (80, 60)] {
            let mut marker_col = None;
            for (selected, &kind) in EffectKind::ALL.iter().enumerate() {
                let mut settings = Settings::default();
                settings.overrides.insert(kind, true);
                let mut out = Vec::new();
                menu(
                    &mut out,
                    cols,
                    rows,
                    selected,
                    &settings,
                    Path::new("spark.toml"),
                )
                .unwrap();
                let mut screen = Screen::new(rows, cols, (1, 1)).unwrap();
                screen.feed(&out);
                let contents = screen.grid().contents();
                let lines: Vec<_> = contents.lines().collect();
                let i = lines.iter().position(|l| l.contains(kind.name())).unwrap();
                let col = lines[i].chars().position(|ch| ch == '*').unwrap();
                assert_eq!(col, *marker_col.get_or_insert(col), "{kind:?}");
                let heading = lines[usize::from(preview_rows(rows))];
                if let Some(hint_col) = heading.find("Shell keys") {
                    let hint: String = lines[i].chars().skip(hint_col).collect();
                    assert_eq!(hint.trim_end(), kind.shell_keys());
                } else {
                    assert!(lines[i + 1].contains(kind.shell_keys()));
                }
            }
        }
    }

    #[test]
    fn scrollbar_tracks_the_list_at_both_ends_and_hides_when_every_item_fits() {
        let last = EffectKind::ALL.len() - 1;
        for (cols, rows) in [(36, 11), (80, 24), (80, 60)] {
            for selected in [0, last] {
                let mut out = Vec::new();
                let visible = menu(
                    &mut out,
                    cols,
                    rows,
                    selected,
                    &Settings::default(),
                    Path::new("spark.toml"),
                )
                .unwrap();
                let mut screen = Screen::new(rows, cols, (1, 1)).unwrap();
                screen.feed(&out);
                let grid = screen.grid();
                if visible == EffectKind::ALL.len() {
                    assert!(!grid.contents().contains(['█', '│']));
                    continue;
                }
                let first_row = preview_rows(rows) + 1;
                let last_row = first_row + visible as u16 * (if cols == 36 { 2 } else { 1 }) - 1;
                let ends = if selected == 0 {
                    ["█", "│"]
                } else {
                    ["│", "█"]
                };
                for (row, mark) in [first_row, last_row].into_iter().zip(ends) {
                    assert_eq!(grid.cell(row, 0).unwrap().contents(), mark);
                }
            }
        }
    }

    #[test]
    fn footer_shows_cover_output_option_at_narrow_and_wide_widths() {
        for (cols, rows, expected_on, expected_off) in [
            (36, 11, "c cover: on", "c cover: off"),
            (80, 30, "c cover output: on", "c cover output: off"),
        ] {
            for (cover_output, expected) in [(true, expected_on), (false, expected_off)] {
                let settings = Settings {
                    cover_output,
                    ..Settings::default()
                };
                let mut out = Vec::new();
                menu(&mut out, cols, rows, 0, &settings, Path::new("spark.toml")).unwrap();
                let mut screen = Screen::new(rows, cols, (1, 1)).unwrap();
                screen.feed(&out);
                assert!(
                    screen.grid().contents().contains(expected),
                    "cols={cols} cover={cover_output}: {}",
                    screen.grid().contents()
                );
            }
        }
    }

    #[test]
    fn each_sample_reaches_its_final_command_and_caret() {
        for &kind in EffectKind::ALL {
            let mut preview = Preview::new(kind, 36, 5, true);
            let start = Instant::now();
            let mut out = Vec::new();
            preview.draw(start, &mut out).unwrap();
            let mut edits = 0;
            while let Phase::EditAt(at) = preview.phase {
                edits += 1;
                assert!(edits <= preview.sample.after.text.len().max(1));
                out.clear();
                preview.draw(at, &mut out).unwrap();
                if kind.gesture() == Gesture::Type {
                    let typed = &preview.sample.after.text[..edits];
                    assert_eq!(
                        preview.screen.as_ref().unwrap().grid().contents().trim(),
                        format!("$ {typed}").trim_end()
                    );
                }
            }
            let grid = preview.screen.as_ref().unwrap().grid();
            assert_eq!(
                grid.contents().trim(),
                format!("$ {}", preview.sample.after.text).trim()
            );
            let (col, row) = preview.caret(preview.sample.after);
            assert_eq!(grid.cursor_position(), (row, col));
            assert!(!preview.spark.strokes.is_empty());
        }
    }
}
