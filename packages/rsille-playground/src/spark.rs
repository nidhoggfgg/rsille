//! Brief editing effects anchored to the shell's actual cursor.
mod config;
mod effects;
mod picker;
mod span;

use config::{EffectKind, Settings};
use span::CellSpan;

use rsille::render::area::Area;
use rsille_overlay::{Attach, Context, Overlay, Session, ShellEvent};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const MAX_STROKES: usize = 4;
const MAX_HITS: usize = 9;
const FRAME: Duration = Duration::from_millis(16);
type Point = (u16, u16); // (column, row), zero-based

#[derive(clap::Subcommand)]
pub enum Command {
    /// Preview effects and choose which ones can play
    Config,
}

pub fn run(command: Option<Command>) -> io::Result<()> {
    let path = config::path();
    if matches!(command, Some(Command::Config)) {
        let path = path?;
        return picker::run(&path, Settings::load(&path)?);
    }
    let settings = path
        .and_then(|path| Settings::load(&path))
        .unwrap_or_else(|error| {
            eprintln!("rsille spark: {error}\nStarting with default effect settings.");
            Settings::default()
        });
    Session::new()
        .name("rsille spark")
        .prompt_bottom_margin(settings.bottom_margin)
        .run(Spark {
            settings,
            ..Spark::default()
        })?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gesture {
    CutWord,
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
    let start = span::first_row(screen, row);
    let end = span::last_row(screen, row);
    screen.contents_between(start, 0, end, screen.size().1.get())
}

// Look back from the inserted space, following only soft-wrapped rows.
fn long_word_before(screen: &rsille_overlay::vt100::Screen, (mut x, mut y): Point) -> bool {
    let mut count = 0;
    while count < 4 {
        if x == 0 {
            if y == 0 || !screen.row_wrapped(y - 1) {
                return false;
            }
            y -= 1;
            x = screen.size().1.get();
        }
        x -= 1;
        let Some(cell) = screen.cell(y, x) else {
            return false;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        if cell.contents().trim().is_empty() {
            return false;
        }
        count += 1;
    }
    true
}

// fish negotiates the Kitty keyboard protocol. Ctrl+letter and Tab/Shift+Tab
// presses can then arrive as CSI <codepoint>[:alternate keys][;<mods>]u instead
// of a C0 byte or CSI Z.
fn kitty_key(key: &[u8]) -> Option<u8> {
    let params = std::str::from_utf8(key.strip_prefix(b"\x1b[")?.strip_suffix(b"u")?).ok()?;
    let mut fields = params.split(';');
    let codes = fields.next()?;
    let modifiers = fields.next().unwrap_or("1");
    if fields.next().is_some() && fields.next().is_some() {
        return None;
    }
    let (modifiers, event) = modifiers.split_once(':').unwrap_or((modifiers, "1"));
    // Caps Lock and Num Lock are independent of the shortcut modifiers.
    let mods = modifiers.parse::<u8>().ok()?.checked_sub(1)? & !(64 | 128);
    if !matches!(event, "1" | "2") {
        return None;
    }
    let code = codes.split(':').next()?.parse::<u8>().ok()?;
    match (code, mods) {
        (b'a'..=b'z', 4) => Some(code - b'a' + 1),
        (b'\t', 0 | 1) => Some(b'\t'),
        _ => None,
    }
}

struct Pending {
    gesture: Gesture,
    when: Instant,
    before: Option<String>,
    prefix: Option<CellSpan>,
    space_origin: Option<Point>, // Raw VT position, including delayed wrap.
}

impl Pending {
    fn new(gesture: Gesture) -> Self {
        Self {
            gesture,
            when: Instant::now(),
            before: None,
            prefix: None,
            space_origin: None,
        }
    }

    fn triggered(
        &self,
        screen: &rsille_overlay::vt100::Screen,
        from: Point,
        to: Point,
        input_last: u16,
    ) -> bool {
        let cells = (i64::from(to.1) - i64::from(from.1)) * i64::from(screen.size().1.get())
            + i64::from(to.0)
            - i64::from(from.0);
        let changed = || {
            self.before
                .as_ref()
                .is_some_and(|before| *before != edited_line(screen, to.1))
        };
        match self.gesture {
            Gesture::Jump => cells.abs() >= 3,
            Gesture::Step => cells != 0,
            Gesture::Space => {
                let (row, col) = screen.cursor_position();
                let (x, y) = self.space_origin.unwrap_or(from);
                (i64::from(row) - i64::from(y)) * i64::from(screen.size().1.get()) + i64::from(col)
                    - i64::from(x)
                    == 1
            }
            Gesture::Type | Gesture::Complete | Gesture::Yank => cells > 0 || changed(),
            Gesture::Backspace | Gesture::CutWord => cells < 0 || changed(),
            Gesture::History => self
                .prefix
                .as_ref()
                .is_some_and(|before| before.history_changes(screen, input_last).next().is_some()),
            Gesture::Delete | Gesture::Transpose => changed(),
        }
    }
}

#[derive(Clone, Copy)]
struct Hit {
    col: u16,
    when: Instant,
}

fn relay_hits(hits: &[Hit]) -> &[Hit] {
    let start = hits
        .windows(2)
        .rposition(|w| w[1].when.saturating_duration_since(w[0].when) > Duration::from_millis(145))
        .map_or(0, |i| i + 1);
    &hits[start..]
}

enum Effect {
    ComicPanels,
    HardDrop(CellSpan),
    Chomp {
        phase: f32,
    },
    Seismic,
    DitherDrift {
        span: CellSpan,
        width: usize,
        older: bool,
    },
    CubeTurn(CellSpan),
    Roll {
        span: CellSpan,
        returning: bool,
    },
    TerrainScan(CellSpan),
    HardCut {
        span: CellSpan,
        width: usize,
        older: bool,
    },
    Lightcycle,
    Scope(Vec<f32>), // Seconds before the most recent keystroke.
    Gravity {
        span: CellSpan,
        returning: bool,
    },
    Inkbrush(CellSpan),
    Etching {
        span: CellSpan,
        width: usize,
    },
    Grapple,
    Ember,
    Flipboard(CellSpan),
    Overprint(CellSpan),
    Slash(CellSpan),
    Rejoin(CellSpan),
    TapeSeek {
        span: CellSpan,
        width: usize,
        older: bool,
        phase: f32,
    },
    Relay(Vec<u16>),
    Swallow(CellSpan),
    Release(CellSpan),
    Zipper(CellSpan),
    Comet,
    Portals,
    Shadow,
    Fountain,
    Vortex,
    Shatter,
    Ripples,
    Chevron,
    Pages,
    Crossing,
}

impl Effect {
    fn lifetime(&self) -> Duration {
        Duration::from_millis(match self {
            Self::ComicPanels => 480,
            Self::HardDrop(_) => 490,
            Self::Chomp { .. } => 275,
            Self::Seismic => 510,
            Self::DitherDrift { .. } => 580,
            Self::CubeTurn(_) => 370,
            Self::Roll { span, .. } => 430 + 14 * span.cells.len().min(22) as u64,
            Self::TerrainScan(_) => 550,
            Self::HardCut { .. } => 270,
            Self::Lightcycle => 540,
            Self::Scope(_) => 660,
            Self::Ember => 350,
            Self::Gravity { .. } => 720,
            Self::Inkbrush(_) => 420,
            Self::Etching { .. } => 460,
            Self::Grapple => 440,
            Self::Slash(_) | Self::Rejoin(_) => 380,
            Self::Overprint(_) => 300,
            Self::TapeSeek { .. } => 440,
            Self::Flipboard(s) => effects::flipboard_millis(s),
            Self::Relay(_) => 300,
            Self::Swallow(s) | Self::Release(s) => 260 + 15 * s.cells.len().min(36) as u64,
            Self::Zipper(s) => 290 + 16 * s.cells.len().min(32) as u64,
            Self::Fountain => 340,
            Self::Comet => 310,
            Self::Portals => 1200,
            Self::Shadow => 560,
            Self::Vortex | Self::Shatter => 340,
            Self::Ripples => 400,
            Self::Chevron => 190,
            Self::Pages => 390,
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
    settings: Settings,
    editing: bool,
    spaces: u8,
    history_older: bool,
    paired_yank: Option<EffectKind>,
    cursor: Option<Point>,
    // Visible rows reached by the current input, including its soft wraps.
    input_first: u16,
    input_last: u16,
    scrolled_rows: u64,
    pending: Option<Pending>,
    key_prefix: Vec<u8>,
    pasting: bool,
    hits: Vec<Hit>,
    last_hit: Option<(Point, Instant)>,
    strokes: Vec<Stroke>,
    painted: Vec<Area>,
    next_frame: Option<Instant>,
}

impl Spark {
    fn reset(&mut self) {
        self.key_prefix.clear();
        self.pasting = false;
        self.pending = None;
        self.paired_yank = None;
        self.cursor = None;
        self.hits.clear();
        self.last_hit = None;
        self.strokes.clear();
        self.next_frame = None;
    }

    fn track_typing(&mut self, from: Point, to: Point, when: Instant) {
        let consecutive = self.last_hit.is_some_and(|(point, time)| {
            point == from && when.saturating_duration_since(time) <= Duration::from_millis(650)
        });
        if !consecutive {
            self.hits.clear();
        }
        self.last_hit = None;
        if from.1 != to.1 || !(1..=2).contains(&to.0.saturating_sub(from.0)) {
            self.hits.clear();
            return;
        }
        self.last_hit = Some((to, when));
        if self.hits.len() == MAX_HITS {
            self.hits.remove(0);
        }
        self.hits.push(Hit { col: from.0, when });
    }

    fn effect(
        &mut self,
        mut pending: Pending,
        screen: &rsille_overlay::vt100::Screen,
        from: Point,
        to: Point,
    ) -> Option<Effect> {
        let seismic = pending.gesture == Gesture::Space
            && self.settings.enabled(EffectKind::Seismic)
            && long_word_before(screen, pending.space_origin.unwrap_or(from));
        let ripple = self.spaces == 1 && self.settings.enabled(EffectKind::Ripples);
        if pending.gesture == Gesture::Space && !seismic && !ripple {
            pending.gesture = Gesture::Type;
        }
        if pending.gesture == Gesture::Type
            && (self.settings.enabled(EffectKind::Relay)
                || self.settings.enabled(EffectKind::Scope))
        {
            self.track_typing(from, to, pending.when);
        }
        let relay = self.settings.enabled(EffectKind::Relay) && relay_hits(&self.hits).len() >= 3;
        // Keep the tape rolling while a history key repeats. The final key
        // gets a complete settling phase after the shell stops changing.
        let rolling = self.strokes.last().and_then(|stroke| match stroke.effect {
            Effect::TapeSeek { older, phase, .. } if older == self.history_older => {
                let t = pending
                    .when
                    .saturating_duration_since(stroke.start)
                    .as_secs_f32()
                    / stroke.effect.lifetime().as_secs_f32();
                (t < 0.70).then_some((phase + t / 0.70).fract())
            }
            _ => None,
        });
        let continuing = self
            .strokes
            .last()
            .filter(|s| pending.when.saturating_duration_since(s.start) < s.effect.lifetime());
        let keep_cut = continuing.is_some_and(|s| matches!(s.effect, Effect::HardCut { .. }));
        let keep_scope = self.hits.len() >= 2
            && continuing.is_some_and(|s| matches!(s.effect, Effect::Scope(_)));
        let paired_yank = self.paired_yank.filter(|&kind| self.settings.enabled(kind));
        if pending.gesture == Gesture::CutWord {
            self.paired_yank = None;
        }
        let kind = self.settings.choose(pending.gesture, |kind| match kind {
            EffectKind::Release
            | EffectKind::Rejoin
            | EffectKind::GravityReturn
            | EffectKind::Unroll => paired_yank.is_none_or(|pair| pair == kind),
            EffectKind::ComicPanels => from.1 != to.1,
            EffectKind::Seismic => seismic,
            EffectKind::Ripples => ripple,
            EffectKind::Vortex => !continuing
                .is_some_and(|s| matches!(s.effect, Effect::Chomp { .. }) && s.to == from),
            EffectKind::Comet | EffectKind::Shadow | EffectKind::Grapple => from.1 == to.1,
            EffectKind::HardCut => rolling.is_none(),
            EffectKind::TapeSeek => !keep_cut,
            EffectKind::Pages | EffectKind::Etching | EffectKind::DitherDrift => {
                rolling.is_none() && !keep_cut
            }
            EffectKind::Scope => self.hits.len() >= 2,
            EffectKind::Ember => !keep_scope,
            EffectKind::Relay => relay && !keep_scope,
            EffectKind::Fountain => !relay && !keep_scope,
            _ => true,
        })?;
        let effect = kind.build(
            pending.prefix,
            screen,
            &self.hits,
            self.history_older,
            rolling.unwrap_or(0.0),
            self.input_last,
        )?;
        match kind {
            EffectKind::Rollup => self.paired_yank = Some(EffectKind::Unroll),
            EffectKind::GravityWell => self.paired_yank = Some(EffectKind::GravityReturn),
            EffectKind::Slash => self.paired_yank = Some(EffectKind::Rejoin),
            EffectKind::Swallow => self.paired_yank = Some(EffectKind::Release),
            _ => {}
        }
        Some(effect)
    }

    fn push_stroke(&mut self, mut stroke: Stroke) {
        if let Effect::Chomp { phase } = &mut stroke.effect {
            if let Some(previous) = self.strokes.last().filter(|s| s.to == stroke.from) {
                if let Effect::Chomp { phase: last } = previous.effect {
                    let elapsed = stroke.start.saturating_duration_since(previous.start);
                    if elapsed < previous.effect.lifetime() {
                        *phase =
                            (last + elapsed.as_secs_f32() * effects::CHOMPS_PER_SECOND).fract();
                    }
                }
            }
        }
        if matches!(stroke.effect, Effect::Ember)
            || (matches!(stroke.effect, Effect::Fountain) && stroke.from.1 == stroke.to.1)
        {
            self.strokes
                .retain(|s| matches!(s.effect, Effect::Ember | Effect::Fountain));
            if self.strokes.len() == MAX_STROKES {
                self.strokes.remove(0);
            }
        } else {
            self.strokes.clear();
        }
        self.strokes.push(stroke);
    }

    fn record_painted(&mut self, x: u16, y: u16, width: u16) {
        // Neighboring dots often occupy one continuous strip of cells.
        if let Some(last) = self.painted.last_mut() {
            if last.y() == y && last.x() + last.width() == x {
                *last = Area::new(last.pos(), (last.width() + width, 1).into());
                return;
            }
        }
        self.painted
            .push(Area::new((x, y).into(), (width, 1).into()));
    }

    fn mark(
        &mut self,
        cx: &Context<'_>,
        out: &mut Vec<u8>,
        point: Point,
        glyph: effects::Glyph,
        color: [u8; 3],
        split_wide: &mut Option<Point>,
    ) {
        let (x, y) = point;
        let Some(grid) = cx.screen.as_ref().map(|s| s.grid()) else {
            return;
        };
        let Some(cell) = grid.cell(y, x) else {
            return;
        };
        let cover = self.settings.cover_output;
        // A mark must never leave a split glyph or repaint either half of the cursor cell.
        let blank = |cell: &rsille_overlay::vt100::Cell| {
            !cell.is_wide_continuation() && (!cell.has_contents() || cell.contents() == " ")
        };
        let single_column_cover = match &glyph {
            effects::Glyph::Dots(_) => cover,
            effects::Glyph::Paper(_) | effects::Glyph::Block(_) | effects::Glyph::Flap(_) => true,
            effects::Glyph::Echo(echo) | effects::Glyph::PaperEcho(echo) => {
                cover && !echo.is_wide()
            }
            effects::Glyph::Crocodile | effects::Glyph::Tint => false,
        };
        let mut utf8 = [0; 4];
        let text = match &glyph {
            effects::Glyph::Dots(dots) if cover || blank(cell) => {
                dots.to_char().encode_utf8(&mut utf8)
            }
            effects::Glyph::Dots(_) => cell.contents(),
            effects::Glyph::Paper(block)
            | effects::Glyph::Block(block)
            | effects::Glyph::Flap(block) => block.encode_utf8(&mut utf8),
            effects::Glyph::Crocodile => "🐊",
            effects::Glyph::Tint => cell.contents(),
            effects::Glyph::Echo(echo) | effects::Glyph::PaperEcho(echo) => echo.contents(),
        };
        if cell.is_wide_continuation() {
            let continuation = split_wide.take();
            if !single_column_cover {
                return;
            }
            if continuation == Some((x, y)) {
                write!(out, "\x1b[{};{}H", y + 1, x + 1).unwrap();
                write_style(&glyph, color, out);
                out.extend_from_slice(text.as_bytes());
                return;
            }
            let Some(base_x) = x.checked_sub(1) else {
                return;
            };
            if self
                .painted
                .last()
                .is_some_and(|area| area.y() == y && base_x < area.x() + area.width())
            {
                return;
            }
            if (base_x + 2 == cx.cols && grid.row_wrapped(y))
                || self
                    .cursor
                    .is_some_and(|(col, row)| row == y && col >= base_x && col - base_x < 2)
            {
                return;
            }
            write!(out, "\x1b[{};{}H\x1b[0m ", y + 1, base_x + 1).unwrap();
            write_style(&glyph, color, out);
            out.extend_from_slice(text.as_bytes());
            self.record_painted(base_x, y, 2);
            return;
        }
        *split_wide = None;
        let width = match &glyph {
            effects::Glyph::Echo(echo) | effects::Glyph::PaperEcho(echo) => {
                let width = if echo.is_wide() { 2 } else { 1 };
                // A cut in mid-line shifts the suffix underneath the old word.
                // Cover complete glyphs only, so restoring the suffix stays lossless.
                if (width == 1 && cell.is_wide() && !cover)
                    || (width == 2 && grid.cell(y, x + 1).is_none_or(|next| next.is_wide()))
                {
                    return;
                }
                if width == 1 && cell.is_wide() {
                    2
                } else {
                    width
                }
            }
            effects::Glyph::Crocodile => 2,
            effects::Glyph::Tint if blank(cell) => return,
            _ if cell.is_wide() => 2,
            _ => 1,
        };
        // A two-column echo from the old line can cover two currently blank cells.
        if self
            .painted
            .last()
            .is_some_and(|area| area.y() == y && x < area.x() + area.width())
        {
            return;
        }
        // Erasing the rightmost cell can sever the terminal's soft wrap,
        // even if the original character is subsequently painted back.
        if (x + width == cx.cols && grid.row_wrapped(y))
            || self
                .cursor
                .is_some_and(|(col, row)| row == y && col >= x && col - x < width)
        {
            return;
        }
        write!(out, "\x1b[{};{}H", y + 1, x + 1).unwrap();
        write_style(&glyph, color, out);
        out.extend_from_slice(text.as_bytes());
        if width == 2 && single_column_cover {
            if matches!(
                glyph,
                effects::Glyph::Paper(_) | effects::Glyph::Block(_) | effects::Glyph::Flap(_)
            ) {
                out.extend_from_slice(text.as_bytes());
            } else {
                out.push(b' ');
            }
            *split_wide = Some((x + 1, y));
        }
        self.record_painted(x, y, width);
    }
}

fn write_style(glyph: &effects::Glyph, [red, green, blue]: [u8; 3], out: &mut Vec<u8>) {
    if matches!(
        glyph,
        effects::Glyph::Paper(_) | effects::Glyph::PaperEcho(_)
    ) {
        out.extend_from_slice(b"\x1b[0m");
    } else {
        write!(out, "\x1b[0;38;2;{red};{green};{blue}m").unwrap();
    }
    if matches!(glyph, effects::Glyph::Flap(_)) {
        out.extend_from_slice(b"\x1b[48;2;49;39;34m");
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
        if matches!(event, ShellEvent::Edit(_)) {
            return;
        }
        self.reset();
        self.editing = matches!(event, ShellEvent::Prompt);
    }

    fn input(&mut self, bytes: &[u8]) {
        if !self.editing {
            return;
        }
        // A fast edit can arrive in one PTY write. Animate its last key when
        // the shell echoes the batch, and treat escape sequences as units.
        let mut prefix = std::mem::take(&mut self.key_prefix);
        let mut bytes = if prefix.is_empty() {
            bytes
        } else {
            prefix.extend_from_slice(bytes);
            &prefix
        };
        // Only the closing marker is meaningful inside a bracketed paste.
        // Keep at most a partial marker between reads, never the pasted text.
        while !bytes.is_empty() {
            let marker = if self.pasting {
                b"\x1b[201~"
            } else {
                b"\x1b[200~"
            };
            let Some(start) = bytes.windows(marker.len()).position(|w| w == marker) else {
                if self.pasting {
                    if let Some(i) = bytes.iter().rposition(|&b| b == 0x1b) {
                        if marker.starts_with(&bytes[i..]) {
                            self.key_prefix.extend_from_slice(&bytes[i..]);
                        }
                    }
                    return;
                }
                break;
            };
            self.pasting = !self.pasting;
            self.last_hit = None;
            self.pending = (!self.pasting).then(|| Pending::new(Gesture::Yank));
            bytes = &bytes[start + marker.len()..];
        }
        if bytes.is_empty() {
            return;
        }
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
        let decoded = kitty_key(key);
        let key = decoded.as_ref().map_or(key, std::slice::from_ref);
        let gesture = match key {
            b"\x01" | b"\x05" => Some(Gesture::Jump),
            b"\x1b[D" | b"\x1bOD" | b"\x02" | b"\x1b[C" | b"\x1bOC" | b"\x06" => {
                Some(Gesture::Step)
            }
            b"\x1b[A" | b"\x1bOA" | b"\x10" | b"\x1b[B" | b"\x1bOB" | b"\x0e" => {
                self.history_older = matches!(key, b"\x1b[A" | b"\x1bOA" | b"\x10");
                Some(Gesture::History)
            }
            b"\x19" | b"\x16" => Some(Gesture::Yank),
            b"\x14" => Some(Gesture::Transpose),
            b"\x1bb" | b"\x1bf" | b"\x1b[1;5C" | b"\x1b[1;5D" => Some(Gesture::Jump),
            b"\x1b[H" | b"\x1b[F" | b"\x1bOH" | b"\x1bOF" => Some(Gesture::Jump),
            b"\x04" | b"\x1b[3~" | b"\x0b" => Some(Gesture::Delete),
            b"\t" | b"\x1b[Z" | b"\x1b[27;2;9~" => Some(Gesture::Complete),
            b"\x17" => Some(Gesture::CutWord),
            b"\x15" => Some(Gesture::Backspace),
            b"\x08" | b"\x7f" => Some(Gesture::Backspace),
            b" " if bytes == b" "
                && (self.settings.enabled(EffectKind::Ripples)
                    || self.settings.enabled(EffectKind::Seismic)) =>
            {
                self.spaces = (self.spaces + 1) % 3;
                Some(
                    if self.spaces == 1 || self.settings.enabled(EffectKind::Seismic) {
                        Gesture::Space
                    } else {
                        Gesture::Type
                    },
                )
            }
            // UTF-8 may arrive across reads. Confirm text or cursor movement
            // on the child's screen before painting even for a partial read.
            [32..=126 | 128..=255] => Some(Gesture::Type),
            _ => None,
        };
        if gesture != Some(Gesture::Type) {
            self.last_hit = None;
        }
        self.pending = gesture.map(Pending::new);
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        self.hide(cx, out);
        let Some(screen) = cx.screen.as_ref().filter(|_| self.editing && !cx.alternate) else {
            self.reset();
            return Ok(());
        };
        let (row, col) = screen.grid().cursor_position();
        let to = (col.min(cx.cols - 1), row);
        let scrolled = screen.scrolled_rows();
        let shift = scrolled
            .saturating_sub(self.scrolled_rows)
            .min(u64::from(cx.rows)) as u16;
        self.scrolled_rows = scrolled;
        let first = span::first_row(screen.grid(), row);
        let last = span::last_row(screen.grid(), row);
        if self.cursor.is_none() {
            self.input_first = first;
            self.input_last = last;
        } else {
            self.input_first = self.input_first.saturating_sub(shift).min(first);
            self.input_last = self.input_last.saturating_sub(shift).max(last);
        }
        if shift > 0 {
            // The previous frame and pre-edit captures used the old viewport.
            // Compare the key against its original text at the scrolled position.
            if let Some((_, y)) = &mut self.cursor {
                *y = y.saturating_sub(shift);
            }
            if let Some(pending) = &mut self.pending {
                if let Some((_, y)) = &mut pending.space_origin {
                    *y = y.saturating_sub(shift);
                }
                if let Some(before) = &mut pending.prefix {
                    before.scroll_up(shift, cx.cols);
                }
            }
            self.strokes.clear();
            self.last_hit = None;
        }
        if let Some(from) = self.cursor.replace(to) {
            if from != to && self.pending.is_none() {
                self.last_hit = None;
                self.strokes.clear();
            }
            if self.pending.as_ref().is_some_and(|p| {
                cx.now.saturating_duration_since(p.when) >= Duration::from_millis(300)
            }) {
                self.pending = None;
            }
            if let Some(pending) = self
                .pending
                .take_if(|p| p.triggered(screen.grid(), from, to, self.input_last))
            {
                let effect = self.effect(pending, screen.grid(), from, to);
                if let Some(effect) = effect {
                    self.push_stroke(Stroke {
                        from,
                        // The VT caret can sit one column past the right edge before wrapping.
                        to: if matches!(effect, Effect::Ember) {
                            (col, row)
                        } else {
                            to
                        },
                        start: cx.now,
                        effect,
                    });
                } else {
                    self.strokes.clear();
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
            frame.paint(stroke, t, screen.grid(), self.settings.cover_output);
            let next = (cx.now + FRAME).min(stroke.start + life);
            self.next_frame = Some(self.next_frame.unwrap_or(next).min(next));
        }
        let mut split_wide = None;
        for (point, dot, color) in frame.cells() {
            self.mark(cx, out, point, dot, color, &mut split_wide);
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
            if pending.gesture == Gesture::Space && pending.space_origin.is_none() {
                let (row, col) = screen.grid().cursor_position();
                pending.space_origin = Some((col, row));
            }
            if pending.gesture == Gesture::History && pending.prefix.is_none() {
                pending.prefix = Some(CellSpan::capture_history(screen.grid(), self.input_first));
            }
            if pending.before.is_none()
                && !matches!(
                    pending.gesture,
                    Gesture::Jump | Gesture::Step | Gesture::Space | Gesture::History
                )
            {
                pending.before = Some(edited_line(screen.grid(), row));
                if matches!(
                    pending.gesture,
                    Gesture::CutWord | Gesture::Yank | Gesture::Complete
                ) || (pending.gesture == Gesture::Transpose
                    && self.settings.enabled(EffectKind::CubeTurn))
                {
                    pending.prefix = Some(CellSpan::capture(screen.grid(), pending.gesture));
                }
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
    fn relay_needs_three_adjacent_strikes_and_restarts_after_a_pause_or_wrap() {
        let mut spark = Spark::default();
        spark.settings.overrides.extend([
            (EffectKind::Scope, false),
            (EffectKind::Fountain, true),
            (EffectKind::Relay, true),
        ]);
        let screen = Screen::new(2, 24, (1, 1)).unwrap();
        let start = Instant::now();
        let mut hit = |from, to, ms| {
            spark
                .effect(
                    Pending {
                        gesture: Gesture::Type,
                        when: start + Duration::from_millis(ms),
                        before: None,
                        prefix: None,
                        space_origin: None,
                    },
                    screen.grid(),
                    from,
                    to,
                )
                .unwrap()
        };
        assert!(matches!(hit((3, 0), (4, 0), 0), Effect::Fountain));
        assert!(matches!(hit((4, 0), (6, 0), 50), Effect::Fountain));
        assert!(matches!(hit((6, 0), (7, 0), 100), Effect::Relay(cols) if cols == [3, 4, 6]));
        assert!(matches!(hit((7, 0), (8, 0), 400), Effect::Fountain));
        assert!(matches!(hit((8, 0), (0, 1), 450), Effect::Fountain));
        assert!(matches!(hit((0, 1), (1, 1), 500), Effect::Fountain));
    }

    #[test]
    fn disabled_portals_leave_only_same_row_candidates() {
        let mut spark = Spark::default();
        spark.settings.overrides.insert(EffectKind::Portals, false);
        spark.settings.overrides.insert(EffectKind::Shadow, false);
        spark.settings.overrides.insert(EffectKind::Grapple, false);
        let shell = Screen::new(2, 24, (1, 1)).unwrap();
        let jump = || Pending {
            gesture: Gesture::Jump,
            when: Instant::now(),
            before: None,
            prefix: None,
            space_origin: None,
        };
        assert!(spark
            .effect(jump(), shell.grid(), (12, 1), (0, 0))
            .is_none());
        assert!(matches!(
            spark.effect(jump(), shell.grid(), (12, 1), (0, 1)),
            Some(Effect::Comet)
        ));
        spark.settings.overrides.insert(EffectKind::Comet, false);
        assert!(spark
            .effect(jump(), shell.grid(), (12, 1), (0, 1))
            .is_none());
    }

    #[test]
    fn seismic_counts_glyphs_across_soft_wraps_and_waits_for_the_space_echo() {
        let mut term = Screen::new(3, 8, (1, 1)).unwrap();
        term.feed("ab 水水".as_bytes());
        assert!(!long_word_before(term.grid(), (7, 0)));
        term.feed(b"cde");
        assert!(long_word_before(term.grid(), (2, 1)));
        term.feed(b"\r\nxyz");
        assert!(!long_word_before(term.grid(), (3, 2)));

        let mut term = Screen::new(3, 8, (1, 1)).unwrap();
        term.feed(b"12345678");
        let pending = Pending {
            gesture: Gesture::Space,
            when: Instant::now(),
            before: None,
            prefix: None,
            space_origin: Some((8, 0)),
        };
        assert!(!pending.triggered(term.grid(), (7, 0), (7, 0), 0));
        term.feed(b" ");
        assert!(pending.triggered(term.grid(), (7, 0), (1, 1), 1));
    }

    #[test]
    fn repeating_backspace_keeps_one_mouth_and_its_phase() {
        let mut spark = Spark::default();
        let start = Instant::now();
        for (index, x) in [9, 8, 7].into_iter().enumerate() {
            spark.push_stroke(Stroke {
                effect: Effect::Chomp { phase: 0.0 },
                from: (x, 0),
                to: (x - 1, 0),
                start: start + Duration::from_millis(index as u64 * 80),
            });
        }
        assert_eq!(spark.strokes.len(), 1);
        assert!(
            matches!(spark.strokes[0].effect, Effect::Chomp { phase } if (phase - 0.8).abs() < 0.001)
        );
    }

    #[test]
    fn returning_to_the_prompt_leaves_the_animation_idle() {
        for status in [0, 1] {
            let mut spark = Spark::default();
            spark.shell(ShellEvent::Exec("command"));
            spark.shell(ShellEvent::Done(status));
            spark.shell(ShellEvent::Prompt);
            assert!(spark.editing);
            assert!(spark.strokes.is_empty());
            assert!(spark.wake_at(Instant::now()).is_none());
        }
    }

    #[test]
    fn fish_ctrl_and_shift_tab_reports_survive_split_writes_and_optional_fields() {
        for (report, expected) in [
            (&b"\x1b[119;5u"[..], Some(Gesture::CutWord)),
            (b"\x1b[116::116;5u", Some(Gesture::Transpose)),
            (b"\x1b[118;5u", Some(Gesture::Yank)),     // Ctrl+V
            (b"\x1b[121;133:2u", Some(Gesture::Yank)), // Ctrl + Num Lock, repeat
            (b"\x1b[116;5:3u", None),                  // release
            (b"\x1b[116;7u", None),                    // Ctrl + Alt
            (b"\x1b[119u", None),                      // unmodified letter
            (b"\x1b[?5u", None),                       // terminal query reply
            (b"\x1b[u", None),                         // empty CSI u
            (b"\x1b[Z", Some(Gesture::Complete)),      // Shift+Tab (CSI Z)
            (b"\x1b[27;2;9~", Some(Gesture::Complete)), // Shift+Tab (modifyOtherKeys)
            (b"\x1b[9;2u", Some(Gesture::Complete)),   // Kitty Shift+Tab
            (b"\x1b[9::9;2u", Some(Gesture::Complete)), // Kitty Shift+Tab with alternates
            (b"\x1b[9;130:2u", Some(Gesture::Complete)), // Kitty Shift+Tab + Num Lock, repeat
            (b"\x1b[9u", Some(Gesture::Complete)),     // Kitty Tab
            (b"\x1b[9;1:2u", Some(Gesture::Complete)), // Kitty Tab repeat
            (b"\x1b[9;1;9u", Some(Gesture::Complete)), // Kitty Tab with associated text
            (b"\x1b[9;2:3u", None),                    // Kitty Shift+Tab release
            (b"\x1b[9;5u", None),                      // Kitty Ctrl+Tab
            (b"\x1b[9;6u", None),                      // Kitty Ctrl+Shift+Tab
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
    fn bracketed_paste_is_one_yank_even_when_markers_are_split() {
        let paste = b"\x1b[200~a\n\x17\x1b[A\x1b[200~b\x1b[201~";
        for chunk_size in 1..=paste.len() {
            let mut spark = Spark {
                editing: true,
                ..Spark::default()
            };
            for chunk in paste.chunks(chunk_size) {
                assert!(spark.pending.is_none());
                spark.input(chunk);
            }
            assert!(matches!(
                spark.pending,
                Some(Pending {
                    gesture: Gesture::Yank,
                    ..
                })
            ));
            spark.input(b"x");
            assert!(matches!(
                spark.pending,
                Some(Pending {
                    gesture: Gesture::Type,
                    ..
                })
            ));
            spark.input(b"\x1b[200~more\x1b[201~\x7f");
            assert!(matches!(
                spark.pending,
                Some(Pending {
                    gesture: Gesture::Backspace,
                    ..
                })
            ));
        }
    }

    #[test]
    fn history_ignores_movement_within_a_wrapped_line_but_sees_a_same_width_edit() {
        let mut shell = Screen::new(3, 8, (1, 1)).unwrap();
        shell.feed(b"echo abcdef");
        let pending = Pending {
            gesture: Gesture::History,
            when: Instant::now(),
            before: None,
            prefix: Some(CellSpan::capture_history(shell.grid(), 0)),
            space_origin: None,
        };
        assert!(!pending.triggered(shell.grid(), (3, 1), (0, 0), 1));
        // Replace a character on the first row, leaving the suffix and cursor intact.
        shell.feed(b"\x1b[1;6HZ\x1b[2;4H");
        assert!(pending.triggered(shell.grid(), (3, 1), (3, 1), 1));
    }

    #[test]
    fn multiline_history_animates_only_changed_command_text() {
        let now = Instant::now();
        let mut screen = Screen::new(5, 24, (1, 1));
        screen.as_mut().unwrap().feed(b"old output\r\n$ ");
        let mut cx = Context {
            now,
            epoch: now,
            cols: 24,
            rows: 5,
            cell: CellPixels {
                width: 8,
                height: 16,
            },
            graphics: Graphics::Text,
            alternate: false,
            support: rsille_overlay::ScreenSupport::Primary,
            screen: &mut screen,
        };
        let mut out = Vec::new();
        let mut spark = Spark::default();
        spark.shell(ShellEvent::Prompt);
        for &kind in EffectKind::ALL {
            spark
                .settings
                .overrides
                .insert(kind, kind == EffectKind::TapeSeek);
        }
        spark.draw(&mut cx, &mut out).unwrap();
        cx.screen.as_mut().unwrap().feed(b"echo one\r\n> two");
        spark.draw(&mut cx, &mut out).unwrap();

        for (key, redraw, expected) in [
            (&b"\x1b[A"[..], &b"\x1b[2;5H"[..], false),
            (b"\x1b[B", b"\x1b[3;1H\x1b[32m> two\x1b[0m", false),
            (b"\x1b[A", b"\x1b[1;1Hnew output\x1b[2;5H", false),
            // Recall an equal-width entry with the same first line and caret.
            (b"\x1b[A", b"\x1b[3;3Hsix\x1b[2;5H", true),
        ] {
            spark.input(key);
            spark.hide(&mut cx, &mut out);
            cx.screen.as_mut().unwrap().feed(redraw);
            spark.draw(&mut cx, &mut out).unwrap();
            assert_eq!(!spark.strokes.is_empty(), expected);
        }
        let Effect::TapeSeek { span, width, .. } = &spark.strokes[0].effect else {
            panic!("expected tape-seek");
        };
        assert_eq!(span.point(0, cx.cols), (2, 2));
        assert_eq!(*width, 3);
    }

    #[test]
    fn new_effects_follow_shell_edits_and_restore_wide_and_styled_cells() {
        let short = "$ cd ";
        let long = "$ cd \x1b[32;44m水e\u{301}xyz\x1b[0m";
        for (kind, key, old, new, caret, next_caret) in [
            (EffectKind::HardDrop, &b"\t"[..], short, long, 6, 12),
            (EffectKind::HardDrop, &b"\x1b[Z"[..], short, long, 6, 12),
            (EffectKind::HardDrop, &b"\x1b[9;2u"[..], short, long, 6, 12),
            (
                EffectKind::Overprint,
                &b"\x1b[Z"[..],
                "$ cd longer",
                "$ cd a",
                12,
                7,
            ),
            (EffectKind::DitherDrift, &b"\x1b[A"[..], short, long, 6, 6),
            (EffectKind::DitherDrift, &b"\x1b[B"[..], long, short, 6, 6),
            (EffectKind::CubeTurn, &b"\x14"[..], "$ a水z", "$ az水", 5, 7),
            (EffectKind::Seismic, &b" "[..], "$ echo", "$ echo ", 7, 8),
            (EffectKind::Chomp, &b"\x7f"[..], "$ 12345", "$ 1234", 8, 7),
            (EffectKind::Rollup, &b"\x17"[..], long, short, 12, 6),
            (EffectKind::Unroll, &b"\x19"[..], short, long, 6, 12),
            (EffectKind::Unroll, &b"\x16"[..], short, long, 6, 12),
            (
                EffectKind::Unroll,
                &b"\x1b[200~abc\x1b[201~"[..],
                short,
                long,
                6,
                12,
            ),
            (EffectKind::TerrainScan, &b"\t"[..], short, long, 6, 12),
            (EffectKind::HardCut, &b"\x1b[A"[..], long, short, 6, 6),
            (EffectKind::GravityWell, &b"\x17"[..], long, short, 12, 6),
            (EffectKind::GravityReturn, &b"\x19"[..], short, long, 6, 12),
            (EffectKind::Inkbrush, &b"\t"[..], short, long, 6, 12),
            (EffectKind::Etching, &b"\x1b[A"[..], short, long, 6, 6),
            (EffectKind::Slash, &b"\x17"[..], long, short, 12, 6),
            (EffectKind::Rejoin, &b"\x19"[..], short, long, 6, 12),
            (EffectKind::Overprint, &b"\t"[..], short, long, 6, 12),
            (EffectKind::TapeSeek, &b"\x1b[A"[..], short, long, 6, 6),
            (EffectKind::TapeSeek, &b"\x0e"[..], long, short, 6, 6),
        ] {
            for cover_output in [true, false] {
                let mut screen = Screen::new(4, 24, (1, 1));
                let mut display = Screen::new(4, 24, (1, 1)).unwrap();
                let before = format!("\x1b[1;8Hlog\x1b[2;1H{old} tail\x1b[2;{caret}H");
                let update = format!("\x1b[2;1H\x1b[K{new} tail\x1b[2;{next_caret}H");
                screen.as_mut().unwrap().feed(before.as_bytes());
                display.feed(before.as_bytes());
                let mut spark = Spark {
                    editing: true,
                    ..Spark::default()
                };
                spark.settings.cover_output = cover_output;
                for &k in EffectKind::ALL {
                    spark.settings.overrides.insert(k, k == kind);
                }
                let now = Instant::now();
                let mut cx = Context {
                    now,
                    epoch: now,
                    cols: 24,
                    rows: 4,
                    cell: CellPixels {
                        width: 8,
                        height: 16,
                    },
                    graphics: Graphics::Text,
                    alternate: false,
                    support: rsille_overlay::ScreenSupport::Primary,
                    screen: &mut screen,
                };
                let mut out = Vec::new();
                spark.draw(&mut cx, &mut out).unwrap();
                spark.input(key);
                spark.hide(&mut cx, &mut out);
                cx.screen.as_mut().unwrap().feed(update.as_bytes());
                display.feed(update.as_bytes());
                cx.now = Instant::now();
                spark.draw(&mut cx, &mut out).unwrap();
                assert_eq!(spark.strokes.len(), 1, "{kind:?} cover={cover_output}");
                if let Effect::TapeSeek { older, .. } = spark.strokes[0].effect {
                    assert_eq!(older, key == b"\x1b[A");
                }
                let start = cx.now;
                for ms in (0..=752).step_by(16) {
                    display.consume(&out);
                    if !cover_output {
                        let underlying = cx.screen.as_ref().unwrap().grid();
                        for x in 7..10 {
                            assert_eq!(
                                display.grid().cell(0, x),
                                underlying.cell(0, x),
                                "{kind:?}"
                            );
                        }
                    }
                    out.clear();
                    cx.now = start + Duration::from_millis(ms);
                    spark.draw(&mut cx, &mut out).unwrap();
                }
                display.consume(&out);
                assert!(spark.strokes.is_empty());
                for y in 0..4 {
                    for x in 0..24 {
                        assert_eq!(
                            display.grid().cell(y, x),
                            cx.screen.as_ref().unwrap().grid().cell(y, x),
                            "{kind:?} cover={cover_output}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn swallowing_leaves_a_wide_afterimage_and_restores_the_underlying_cells() {
        let (cols, rows) = (16, 3);
        let mut shell = Screen::new(rows, cols, (1, 1)).unwrap();
        shell.feed("echo a水e\u{301}".as_bytes());
        let before = CellSpan::capture(shell.grid(), Gesture::CutWord);
        // The post-cut shell line has a styled blank underneath the wide ghost.
        let cut = b"\x1b[1;6H\x1b[K\x1b[1C\x1b[44m  \x1b[0m\x1b[1;6H";
        shell.feed(cut);
        let span = before.edit(shell.grid(), Gesture::CutWord).unwrap();
        let mut display = Screen::new(rows, cols, (1, 1)).unwrap();
        display.feed("echo a水e\u{301}".as_bytes());
        display.feed(cut);
        let now = Instant::now();
        let mut spark = Spark {
            editing: true,
            strokes: vec![Stroke {
                from: (9, 0),
                to: (5, 0),
                start: now,
                effect: Effect::Swallow(span),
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
            support: rsille_overlay::ScreenSupport::Primary,
            screen: &mut screen,
        };
        let mut bytes = Vec::new();
        spark.draw(&mut cx, &mut bytes).unwrap();
        display.consume(&bytes);
        assert_eq!(display.grid().cell(0, 6).unwrap().contents(), "水");
        assert!(display.grid().cell(0, 7).unwrap().is_wide_continuation());
        assert_eq!(display.grid().cell(0, 8).unwrap().contents(), "e\u{301}");
        assert_eq!(display.grid().cell(0, 9).unwrap().contents(), "🐊");
        assert!(display.grid().cell(0, 10).unwrap().is_wide_continuation());
        cx.now += Duration::from_secs(1);
        bytes.clear();
        spark.draw(&mut cx, &mut bytes).unwrap();
        display.consume(&bytes);
        let shell = cx.screen.as_ref().unwrap().grid();
        assert_eq!(display.grid().cursor_position(), shell.cursor_position());
        for y in 0..rows {
            for x in 0..cols {
                assert_eq!(display.grid().cell(y, x), shell.cell(y, x));
            }
        }
    }

    #[test]
    fn flipboard_restores_styled_wide_and_combining_text_in_mid_line() {
        let mut shell = Screen::new(3, 24, (1, 1)).unwrap();
        shell.feed(b"cd p tail\x1b[1;5H");
        let before = CellSpan::capture(shell.grid(), Gesture::Complete);
        let completed = "cd p\x1b[1;32;44m水e\u{301}\x1b[0m tail\x1b[1;8H".as_bytes();
        shell.feed(b"\r");
        shell.feed(completed);
        let mut display = Screen::new(3, 24, (1, 1)).unwrap();
        display.feed(completed);
        let span = before.edit(shell.grid(), Gesture::Complete).unwrap();
        let effect = Effect::Flipboard(span);
        let life = effect.lifetime();
        let now = Instant::now();
        let mut spark = Spark {
            editing: true,
            strokes: vec![Stroke {
                from: (4, 0),
                to: (7, 0),
                start: now,
                effect,
            }],
            ..Spark::default()
        };
        let mut screen = Some(shell);
        let mut cx = Context {
            now,
            epoch: now,
            cols: 24,
            rows: 3,
            cell: CellPixels {
                width: 8,
                height: 16,
            },
            graphics: Graphics::Text,
            alternate: false,
            support: rsille_overlay::ScreenSupport::Primary,
            screen: &mut screen,
        };
        for time in [Duration::ZERO, life] {
            cx.now = now + time;
            let mut bytes = Vec::new();
            spark.draw(&mut cx, &mut bytes).unwrap();
            display.consume(&bytes);
            let actual = display.grid();
            let expected = cx.screen.as_ref().unwrap().grid();
            for x in 0..24 {
                if time.is_zero() && (4..7).contains(&x) {
                    assert_eq!(
                        actual.cell(0, x).unwrap().contents(),
                        if x < 6 { "▀" } else { "-" }
                    );
                } else {
                    assert_eq!(actual.cell(0, x), expected.cell(0, x));
                }
            }
        }
        assert!(spark.next_frame.is_none());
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
            support: rsille_overlay::ScreenSupport::Primary,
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

    #[test]
    fn cover_output_overlays_and_restores_wide_styled_and_wrapped_output() {
        let (cols, rows) = (20, 5);
        // Fill rows 0..4 with styled ASCII + CJK wide characters, including a
        // soft-wrapped line from row 2 into row 3, with the prompt on the bottom row.
        let output_lines = concat!(
            "\x1b[1;1H\x1b[33m输出0123456789abcdef\x1b[0m",
            "\x1b[2;1H\x1b[36;44m中文测试输出abcdefgh\x1b[0m",
            "\x1b[3;1H\x1b[32mwrapped-line-0123456中文输出终端测试文字\x1b[0m",
        );
        let run_case = |cover_output: bool, kind: EffectKind, stroke: Stroke| -> (bool, bool) {
            let mut shell = Screen::new(rows, cols, (1, 1)).unwrap();
            let mut display = Screen::new(rows, cols, (1, 1)).unwrap();
            let setup = format!(
                "{output_lines}\x1b[5;1H$ echo spark\x1b[{};{}H",
                stroke.to.1 + 1,
                stroke.to.0 + 1
            );
            shell.feed(setup.as_bytes());
            display.feed(setup.as_bytes());
            assert!(shell.grid().row_wrapped(2));
            let expected_wrapped = shell.grid().contents();
            let now = stroke.start;
            let life = stroke.effect.lifetime().as_millis() as u64;
            let mut spark = Spark {
                settings: Settings {
                    cover_output,
                    ..Settings::default()
                },
                editing: true,
                cursor: Some(stroke.to),
                strokes: vec![stroke],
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
                support: rsille_overlay::ScreenSupport::Primary,
                screen: &mut screen,
            };
            let mut replaced_output_glyph = false;
            let mut touched_output_cell = false;
            for ms in (0..life).step_by(16).chain([life]) {
                cx.now = now + Duration::from_millis(ms);
                let mut bytes = Vec::new();
                spark.draw(&mut cx, &mut bytes).unwrap();
                display.consume(&bytes);
                let underlying = cx.screen.as_ref().unwrap().grid();
                for y in 0..4 {
                    for x in 0..cols {
                        let shown = display.grid().cell(y, x).unwrap();
                        let orig = underlying.cell(y, x).unwrap();
                        if shown != orig {
                            touched_output_cell = true;
                        }
                        if shown.contents() != orig.contents() {
                            replaced_output_glyph = true;
                        }
                    }
                }
            }
            assert!(spark.strokes.is_empty(), "{kind:?} cover={cover_output}");
            let underlying = cx.screen.as_ref().unwrap().grid();
            assert_eq!(
                display.grid().contents(),
                expected_wrapped,
                "{kind:?} cover={cover_output}"
            );
            assert!(
                display.grid().row_wrapped(2),
                "{kind:?} cover={cover_output}"
            );
            for y in 0..rows {
                for x in 0..cols {
                    assert_eq!(
                        display.grid().cell(y, x),
                        underlying.cell(y, x),
                        "{kind:?} cover={cover_output} at ({x}, {y})"
                    );
                }
            }
            (replaced_output_glyph, touched_output_cell)
        };

        let now = Instant::now();
        // on_blank effects (Scope, Grapple): cover when enabled, untouched when disabled.
        for (kind, effect, from, to) in [
            (
                EffectKind::Scope,
                Effect::Scope(vec![0.12, 0.06, 0.0]),
                (11, 4),
                (12, 4),
            ),
            (EffectKind::Grapple, Effect::Grapple, (2, 4), (12, 4)),
        ] {
            let (replaced_on, _) = run_case(
                true,
                kind,
                Stroke {
                    from,
                    to,
                    start: now,
                    effect: match kind {
                        EffectKind::Scope => Effect::Scope(vec![0.12, 0.06, 0.0]),
                        _ => Effect::Grapple,
                    },
                },
            );
            let (replaced_off, touched_off) = run_case(
                false,
                kind,
                Stroke {
                    from,
                    to,
                    start: now,
                    effect,
                },
            );
            assert!(replaced_on, "{kind:?} should cover output when enabled");
            assert!(
                !replaced_off && !touched_off,
                "{kind:?} should skip output when disabled"
            );
        }

        // Brush / Dots effects (Fountain, Ripples, Portals): replace text with Braille
        // when enabled, keep original characters intact (tint only) when disabled.
        for kind in [
            EffectKind::Fountain,
            EffectKind::Ripples,
            EffectKind::Portals,
        ] {
            let make = || match kind {
                EffectKind::Fountain => Stroke {
                    from: (11, 4),
                    to: (12, 4),
                    start: now,
                    effect: Effect::Fountain,
                },
                EffectKind::Ripples => Stroke {
                    from: (11, 4),
                    to: (12, 4),
                    start: now,
                    effect: Effect::Ripples,
                },
                _ => Stroke {
                    from: (3, 4),
                    to: (12, 4),
                    start: now,
                    effect: Effect::Portals,
                },
            };
            let (replaced_on, _) = run_case(true, kind, make());
            let (replaced_off, _) = run_case(false, kind, make());
            assert!(
                replaced_on,
                "{kind:?} should draw Braille over output when enabled"
            );
            assert!(
                !replaced_off,
                "{kind:?} should keep output text characters intact when disabled"
            );
        }

        // Adjacent-row effects (Overprint, HardDrop, CubeTurn): cover row above when
        // at bottom row and enabled, skip row above when disabled.
        let mut span_screen = Screen::new(rows, cols, (1, 1)).unwrap();
        span_screen.feed(b"\x1b[5;1H$ cd ");
        let before_complete = CellSpan::capture(span_screen.grid(), Gesture::Complete);
        span_screen.feed(b"spark");
        let complete_span = || {
            before_complete
                .edit(span_screen.grid(), Gesture::Complete)
                .unwrap()
        };
        for kind in [
            EffectKind::Overprint,
            EffectKind::HardDrop,
            EffectKind::CubeTurn,
        ] {
            let make = || Stroke {
                from: (5, 4),
                to: (10, 4),
                start: now,
                effect: match kind {
                    EffectKind::Overprint => Effect::Overprint(complete_span()),
                    EffectKind::HardDrop => Effect::HardDrop(complete_span()),
                    _ => Effect::CubeTurn(complete_span()),
                },
            };
            let (replaced_on, _) = run_case(true, kind, make());
            let (replaced_off, touched_off) = run_case(false, kind, make());
            assert!(replaced_on, "{kind:?} should cover output row when enabled");
            assert!(
                !replaced_off && !touched_off,
                "{kind:?} should leave output row untouched when disabled"
            );
        }
    }

    #[test]
    fn mark_covers_either_or_both_halves_of_a_wide_glyph_and_guards_cursor_and_wrap() {
        use rsille::canvas::braille::{Pixel, PixelOp};
        use rsille_overlay::vt100::Color;

        let mut dot_a = Pixel::new();
        dot_a.set(0, 0);
        let mut dot_b = Pixel::new();
        dot_b.set(1, 3);
        let char_a = dot_a.to_char().to_string();
        let char_b = dot_b.to_char().to_string();

        let (cols, rows) = (8, 2);
        // Row 0 wraps: "ab水cd星" fills 8 columns and wraps onto row 1 ("tail").
        let content = "\x1b[32;44mab水cd星\x1b[0mtail";
        let run = |cursor: Option<Point>, marks: &[(Point, Pixel, [u8; 3])]| -> (Screen, Screen) {
            let mut shell = Screen::new(rows, cols, (1, 1)).unwrap();
            let mut display = Screen::new(rows, cols, (1, 1)).unwrap();
            shell.feed(content.as_bytes());
            display.feed(content.as_bytes());
            assert!(shell.grid().row_wrapped(0));
            let now = Instant::now();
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
                support: rsille_overlay::ScreenSupport::Primary,
                screen: &mut screen,
            };
            let mut spark = Spark {
                editing: true,
                cursor,
                ..Spark::default()
            };
            let mut out = Vec::new();
            let mut split_wide = None;
            for &(point, pixel, color) in marks {
                spark.mark(
                    &cx,
                    &mut out,
                    point,
                    effects::Glyph::Dots(pixel),
                    color,
                    &mut split_wide,
                );
            }
            display.consume(&out);
            let mut snapshot = Screen::new(rows, cols, (1, 1)).unwrap();
            snapshot.feed(content.as_bytes());
            snapshot.consume(&out);
            out.clear();
            spark.hide(&mut cx, &mut out);
            display.consume(&out);
            assert!(display.grid().row_wrapped(0));
            for y in 0..rows {
                for x in 0..cols {
                    assert_eq!(
                        display.grid().cell(y, x),
                        cx.screen.as_ref().unwrap().grid().cell(y, x),
                        "restore mismatch at ({x}, {y})"
                    );
                }
            }
            (snapshot, display)
        };

        // Left half only of '水' (cols 2..4): col 2 gets dot_a, col 3 is cleared to space.
        let (snap, _) = run(None, &[((2, 0), dot_a, [10, 20, 30])]);
        assert_eq!(snap.grid().cell(0, 2).unwrap().contents(), char_a);
        assert_eq!(
            snap.grid().cell(0, 2).unwrap().fgcolor(),
            Color::Rgb(10, 20, 30)
        );
        assert_eq!(snap.grid().cell(0, 3).unwrap().contents(), " ");

        // Right half only (wide continuation col 3 of '水'): col 2 cleared, col 3 gets dot_b.
        let (snap, _) = run(None, &[((3, 0), dot_b, [40, 50, 60])]);
        assert_eq!(snap.grid().cell(0, 2).unwrap().contents(), " ");
        assert_eq!(snap.grid().cell(0, 3).unwrap().contents(), char_b);
        assert_eq!(
            snap.grid().cell(0, 3).unwrap().fgcolor(),
            Color::Rgb(40, 50, 60)
        );

        // Both halves of '水': distinct Braille dots and colors on cols 2 and 3.
        let (snap, _) = run(
            None,
            &[((2, 0), dot_a, [10, 20, 30]), ((3, 0), dot_b, [40, 50, 60])],
        );
        assert_eq!(snap.grid().cell(0, 2).unwrap().contents(), char_a);
        assert_eq!(
            snap.grid().cell(0, 2).unwrap().fgcolor(),
            Color::Rgb(10, 20, 30)
        );
        assert_eq!(snap.grid().cell(0, 3).unwrap().contents(), char_b);
        assert_eq!(
            snap.grid().cell(0, 3).unwrap().fgcolor(),
            Color::Rgb(40, 50, 60)
        );

        // Cursor on col 2 protects col 3 (wide continuation); wrapped right edge '星' (6..8) is protected.
        let (snap, _) = run(
            Some((2, 0)),
            &[
                ((3, 0), dot_b, [40, 50, 60]),
                ((6, 0), dot_a, [10, 20, 30]),
                ((7, 0), dot_b, [40, 50, 60]),
            ],
        );
        assert_eq!(snap.grid().cell(0, 2).unwrap().contents(), "水");
        assert!(snap.grid().cell(0, 3).unwrap().is_wide_continuation());
        assert_eq!(snap.grid().cell(0, 6).unwrap().contents(), "星");
        assert!(snap.grid().cell(0, 7).unwrap().is_wide_continuation());
    }
}
