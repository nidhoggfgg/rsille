//! Terminal graphics capability diagnostics and live multi-backend comparison lab.
//!
//! Probes Kitty, Sixel, cell pixel metrics, TrueColor, synchronized updates
//! (DEC Mode 2026), East Asian ambiguous-width behavior, shell, and multiplexer
//! environment once at startup, then renders the same animated calibration
//! pattern side-by-side across Braille, HalfBlock, Quadrant, and (when
//! supported) native Kitty/Sixel pixel graphics.

mod probe;

pub use probe::{AmbiguousWidth, SyncUpdateSupport, TerminalQuirks};

use crossterm::{
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    style::{Attribute, Attributes, Color, Colors},
};
use rsille::{
    canvas::{Canvas, Encoding},
    raster::{RasterCanvas, RasterOptions, RasterScale, Rgb},
    render::{
        area::{Area, Size},
        buffer::Buffer,
        chunk::Chunk,
        raster_output::{CellPixels, InlineRasterSession, RasterBackend},
        style::Style,
        Builder, Draw, DrawErr, Update,
    },
};
use std::{
    env,
    error::Error,
    f32::consts::TAU,
    io::{self, IsTerminal},
    time::{Duration, Instant},
};

const INLINE_MAX_HEIGHT: u16 = 28;
const TARGET_INLINE_HEIGHT: u16 = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RasterSupport {
    #[default]
    Unknown,
    None,
    Sixel,
    Kitty,
    Both,
}

impl RasterSupport {
    pub fn has_any(self) -> bool {
        matches!(self, Self::Sixel | Self::Kitty | Self::Both)
    }

    pub fn has_kitty(self) -> bool {
        matches!(self, Self::Kitty | Self::Both)
    }

    pub fn has_sixel(self) -> bool {
        matches!(self, Self::Sixel | Self::Both)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Both => "Kitty + Sixel",
            Self::Kitty => "Kitty",
            Self::Sixel => "Sixel",
            Self::None => "Unicode Only",
            Self::Unknown => "Unprobed",
        }
    }
}

/// Snapshot of terminal capabilities collected cleanly before managed input starts.
#[derive(Clone, Debug)]
pub struct TerminalCaps {
    pub grid: (u16, u16),
    pub raster: RasterSupport,
    pub cell_pixels: Option<CellPixels>,
    pub inline_session: Option<InlineRasterSession>,
    pub kitty_session: Option<InlineRasterSession>,
    pub sixel_session: Option<InlineRasterSession>,
    pub quirks: TerminalQuirks,
    pub truecolor: bool,
    pub term: String,
    pub terminal_name: String,
    pub multiplexer: Option<String>,
    pub shell: String,
}

impl Default for TerminalCaps {
    fn default() -> Self {
        Self {
            grid: (100, 28),
            raster: RasterSupport::Unknown,
            cell_pixels: None,
            inline_session: None,
            kitty_session: None,
            sixel_session: None,
            quirks: TerminalQuirks::default(),
            truecolor: true,
            term: "xterm-256color".to_owned(),
            terminal_name: "Unknown".to_owned(),
            multiplexer: None,
            shell: "shell".to_owned(),
        }
    }
}

impl TerminalCaps {
    pub fn session_for(&self, backend: RasterBackend) -> Option<InlineRasterSession> {
        match backend {
            RasterBackend::Auto => self
                .kitty_session
                .or(self.sixel_session)
                .or(self.inline_session),
            RasterBackend::Kitty => self.kitty_session.or_else(|| {
                self.inline_session
                    .filter(|s| matches!(s, InlineRasterSession::Kitty(_)))
            }),
            RasterBackend::Sixel => self.sixel_session.or_else(|| {
                self.inline_session
                    .filter(|s| matches!(s, InlineRasterSession::Sixel(_)))
            }),
        }
    }

    pub fn can_switch_backend(&self) -> bool {
        self.session_for(RasterBackend::Kitty).is_some()
            && self.session_for(RasterBackend::Sixel).is_some()
    }
}

fn detect_env_caps() -> TerminalCaps {
    let grid = crossterm::terminal::size().unwrap_or((100, 28));
    let term = env::var("TERM").unwrap_or_else(|_| "unknown".to_owned());
    let colorterm = env::var("COLORTERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term_program = env::var("TERM_PROGRAM").ok();
    let terminal_name = if env::var_os("KITTY_WINDOW_ID").is_some() {
        "Kitty".to_owned()
    } else if env::var_os("GHOSTTY_RESOURCES_DIR").is_some() {
        "Ghostty".to_owned()
    } else if env::var_os("WEZTERM_EXECUTABLE").is_some() {
        "WezTerm".to_owned()
    } else if env::var_os("WT_SESSION").is_some() {
        "Windows Terminal".to_owned()
    } else if let Some(prog) = term_program {
        prog
    } else if env::var_os("ALACRITTY_SOCKET").is_some() {
        "Alacritty".to_owned()
    } else {
        term.clone()
    };
    let truecolor = colorterm.contains("truecolor")
        || colorterm.contains("24bit")
        || matches!(
            terminal_name.as_str(),
            "Kitty" | "Ghostty" | "WezTerm" | "Windows Terminal" | "Alacritty" | "iTerm.app"
        );
    let multiplexer = if env::var_os("TMUX").is_some() {
        Some("tmux".to_owned())
    } else if env::var_os("ZELLIJ").is_some() {
        Some("zellij".to_owned())
    } else if env::var_os("STY").is_some() {
        Some("GNU screen".to_owned())
    } else {
        None
    };
    #[cfg(windows)]
    let shell = env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_owned());
    #[cfg(not(windows))]
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());

    TerminalCaps {
        grid,
        raster: RasterSupport::Unknown,
        cell_pixels: CellPixels::from_terminal(),
        inline_session: None,
        kitty_session: None,
        sixel_session: None,
        quirks: TerminalQuirks::default(),
        truecolor,
        term,
        terminal_name,
        multiplexer,
        shell,
    }
}

fn can_wire_probe(caps: &TerminalCaps) -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && !caps.term.eq_ignore_ascii_case("dumb")
}

/// Fast startup capability probe used by the inline launcher (single wire round-trip).
pub(crate) fn probe_fast(timeout: Duration) -> TerminalCaps {
    let mut caps = detect_env_caps();
    if !can_wire_probe(&caps) {
        return caps;
    }
    match RasterBackend::Auto.negotiate_inline(None, timeout) {
        Ok(session) => {
            caps.cell_pixels = Some(session.cell_pixels());
            caps.raster = match session {
                InlineRasterSession::Kitty(_) => {
                    caps.kitty_session = Some(session);
                    RasterSupport::Kitty
                }
                InlineRasterSession::Sixel(_) => {
                    caps.sixel_session = Some(session);
                    RasterSupport::Sixel
                }
                _ => RasterSupport::None,
            };
            caps.inline_session = Some(session);
        }
        Err(err) if err.kind() == io::ErrorKind::Unsupported => {
            caps.raster = RasterSupport::None;
        }
        Err(_) => {
            caps.raster = RasterSupport::Unknown;
        }
    }
    caps
}

/// Full diagnostic probe testing Kitty, Sixel, ambiguous-width glyphs, and Mode 2026.
pub fn probe_full(timeout: Duration) -> TerminalCaps {
    let mut caps = detect_env_caps();
    if !can_wire_probe(&caps) {
        return caps;
    }

    let mut has_kitty = false;
    let mut has_sixel = false;
    let mut kitty_timed_out = false;
    let mut sixel_timed_out = false;

    match RasterBackend::Kitty.negotiate_inline(None, timeout) {
        Ok(session) => {
            has_kitty = true;
            caps.cell_pixels = Some(session.cell_pixels());
            caps.kitty_session = Some(session);
        }
        Err(err) if err.kind() == io::ErrorKind::TimedOut => kitty_timed_out = true,
        Err(_) => {}
    }

    match RasterBackend::Sixel.negotiate_inline(None, timeout) {
        Ok(session) => {
            has_sixel = true;
            if caps.cell_pixels.is_none() {
                caps.cell_pixels = Some(session.cell_pixels());
            }
            caps.sixel_session = Some(session);
        }
        Err(err) if err.kind() == io::ErrorKind::TimedOut => sixel_timed_out = true,
        Err(_) => {}
    }

    caps.inline_session = caps.kitty_session.or(caps.sixel_session);

    if !(kitty_timed_out && sixel_timed_out) && caps.cell_pixels.is_none() {
        caps.cell_pixels = CellPixels::probe(timeout).ok();
    }

    let any_timed_out = kitty_timed_out || sixel_timed_out;
    caps.raster = match (has_kitty, has_sixel, any_timed_out) {
        (true, true, _) => RasterSupport::Both,
        (true, false, _) => RasterSupport::Kitty,
        (false, true, _) => RasterSupport::Sixel,
        (false, false, true) => RasterSupport::Unknown,
        (false, false, false) => RasterSupport::None,
    };

    if !(kitty_timed_out && sixel_timed_out) {
        caps.quirks = probe::probe_terminal_quirks(timeout);
    }
    caps
}

/// Collects terminal-specific compatibility notes and measured rendering caveats.
pub fn terminal_notes(caps: &TerminalCaps) -> Vec<String> {
    let mut notes = Vec::new();
    if caps.quirks.ambiguous_width == AmbiguousWidth::Wide {
        notes.push(
            "Ambiguous-width chars (│, ─, ▀) measured 2 cells wide; disable 'Treat ambiguous-width characters as double width' in terminal settings to prevent border overlap."
                .to_owned(),
        );
    }
    if caps.terminal_name == "iTerm.app" {
        if caps.raster == RasterSupport::Both {
            notes.push(
                "iTerm2 translates Kitty onto its native inline image grid (Retina multi-block c/r sizing may overlap borders); press 'b' or run --backend sixel to compare Sixel."
                    .to_owned(),
            );
        } else if caps.raster.has_kitty() {
            notes.push(
                "iTerm2 translates Kitty onto its native inline image grid; Retina multi-block c/r sizing may overlap adjacent borders."
                    .to_owned(),
            );
        }
        if caps.raster.has_sixel() {
            let advice = if caps.raster.has_kitty() {
                "use Kitty (--backend kitty / auto) for transparent overlays"
            } else {
                "transparent Sixel overlays cannot blend with the terminal background on iTerm2"
            };
            notes.push(format!(
                "iTerm2's Sixel decoder ignores P2=1 transparency and fills unset pixels with opaque white, leaving white boxes and hollow trails in transparent overlays like rsille pet --backend sixel; {advice}."
            ));
        }
    } else if caps.terminal_name == "WezTerm" && caps.raster == RasterSupport::Both {
        notes.push(
            "WezTerm advertises both Kitty and Sixel; press 'b' or run --backend kitty|sixel to compare."
                .to_owned(),
        );
    }
    if let Some(mux) = &caps.multiplexer {
        notes.push(format!(
            "Running inside {mux}: graphics passthrough, cell pixel queries, and Mode 2026 depend on multiplexer configuration."
        ));
    }
    if caps.quirks.sync_update == SyncUpdateSupport::Unsupported {
        notes.push(
            "Synchronized Output (DEC Mode 2026) is not supported; fast animations may tear."
                .to_owned(),
        );
    }
    if !caps.truecolor {
        notes.push(
            "TrueColor was not detected via env; set COLORTERM=truecolor if your terminal supports 24-bit RGB."
                .to_owned(),
        );
    }
    notes
}

/// Formats a crisp copy-pasteable plain-text diagnostic report.
pub fn format_plain_report(caps: &TerminalCaps) -> String {
    let cell_px = match caps.cell_pixels {
        Some(px) => format!("{}×{} px", px.width, px.height),
        None => "unavailable".to_owned(),
    };
    let kitty = if caps.raster.has_kitty() {
        "✓ Supported"
    } else if caps.raster == RasterSupport::Unknown {
        "? Unconfirmed (non-TTY or timed out)"
    } else {
        "✗ Not advertised"
    };
    let sixel = if caps.raster.has_sixel() {
        "✓ Supported"
    } else if caps.raster == RasterSupport::Unknown {
        "? Unconfirmed (non-TTY or timed out)"
    } else {
        "✗ Not advertised"
    };
    let sync = match caps.quirks.sync_update {
        SyncUpdateSupport::Supported => "✓ Supported (DEC 2026)",
        SyncUpdateSupport::Unsupported => "✗ Unsupported (DEC 2026)",
        SyncUpdateSupport::NotAdvertised => "· Not advertised (no DECRPM reply)",
        SyncUpdateSupport::Unknown => "? Unconfirmed",
    };
    let ambig = match caps.quirks.ambiguous_width {
        AmbiguousWidth::Narrow => "✓ 1 cell (standard)",
        AmbiguousWidth::Wide => "⚠ 2 cells (wide — may shift borders)",
        AmbiguousWidth::Unknown => "? Unconfirmed",
    };
    let mux = caps.multiplexer.as_deref().unwrap_or("none");
    let color = if caps.truecolor {
        "TrueColor (24-bit RGB)"
    } else {
        "256-color / unverified (set COLORTERM=truecolor if supported)"
    };
    let raster_note = match caps.raster {
        RasterSupport::Both => "✓ Ready (Kitty + Sixel · switchable via --backend / 'b')",
        RasterSupport::Kitty => "✓ Ready (Kitty)",
        RasterSupport::Sixel => "✓ Ready (Sixel)",
        RasterSupport::None | RasterSupport::Unknown => {
            "✗ Needs Kitty or Sixel terminal (e.g. Ghostty, Kitty, WezTerm, Windows Terminal 1.22+)"
        }
    };

    let pet_mark = if caps.raster.has_any() { "✓" } else { "·" };
    let mut lines = vec![
        "rsille doctor · Terminal Graphics & Capability Report".to_owned(),
        "─────────────────────────────────────────────────────────────".to_owned(),
        format!(
            "Terminal       : {} ({}) · {}×{} cells",
            caps.terminal_name, caps.term, caps.grid.0, caps.grid.1
        ),
        format!("Cell Pixels    : {cell_px}"),
        format!("Color Depth    : {color}"),
        format!("Multiplexer    : {mux}"),
        format!("Shell          : {}", caps.shell),
        format!("Kitty Graphics : {kitty}"),
        format!("Sixel Graphics : {sixel}"),
        format!("Sync Update    : {sync}"),
        format!("Ambiguous Width: {ambig}"),
        format!("Raster Status  : {raster_note}"),
        "─────────────────────────────────────────────────────────────".to_owned(),
        "Experience Readiness:".to_owned(),
        "  ✓ rsille voxel      (HalfBlock 3D · Universal)".to_owned(),
        "  ✓ rsille clockwork  (HalfBlock/Braille 3D · Universal)".to_owned(),
        "  ✓ rsille desk       (Floating TUI + FX · Universal)".to_owned(),
        "  ✓ rsille hud        (Live Shell Overlay · Universal)".to_owned(),
        "  ✓ rsille jellyfish  (HalfBlock Aquarium · Universal)".to_owned(),
        format!("  {pet_mark} rsille pet        (Live Shell Pet · Kitty/Sixel)"),
        format!("  {pet_mark} rsille draw       (2D/3D Math REPL · Kitty/Sixel)"),
        "  ✓ rsille doctor     (Diagnostics & 4-Backend Lab · Universal)".to_owned(),
    ];
    let notes = terminal_notes(caps);
    if !notes.is_empty() {
        lines.push("─────────────────────────────────────────────────────────────".to_owned());
        lines.push("Terminal Notes:".to_owned());
        for note in notes {
            lines.push(format!("  ! {note}"));
        }
    }
    lines.join("\n") + "\n"
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    SpectrumOrb,
    PrecisionGrid,
    PrismTorus,
    ChromaSwatches,
}

impl Pattern {
    pub const ALL: [Self; 4] = [
        Self::SpectrumOrb,
        Self::PrecisionGrid,
        Self::PrismTorus,
        Self::ChromaSwatches,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SpectrumOrb => "Spectrum Orb",
            Self::PrecisionGrid => "Precision Lines",
            Self::PrismTorus => "Neon Torus",
            Self::ChromaSwatches => "Chroma Swatches",
        }
    }

    fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Evaluates the calibration test pattern at normalized coordinates `(u, v)` in `[-1, 1]`.
pub(crate) fn sample_pattern(pattern: Pattern, u: f32, v: f32, time: f32) -> [u8; 3] {
    match pattern {
        Pattern::SpectrumOrb => {
            let r2 = u * u + v * v;
            let r = r2.sqrt();
            if r < 0.72 {
                let z = (0.72 * 0.72 - r2).max(0.0).sqrt();
                let nx = u / 0.72;
                let ny = v / 0.72;
                let nz = z / 0.72;
                let lx = (time * 1.1).cos() * 0.65;
                let ly = -0.45;
                let lz = (time * 1.1).sin().abs() * 0.5 + 0.55;
                let l_len = (lx * lx + ly * ly + lz * lz).sqrt();
                let diff = ((nx * lx + ny * ly + nz * lz) / l_len).max(0.0);
                let d2 = diff * diff;
                let d4 = d2 * d2;
                let spec = d4 * d4 * d4 * 0.75;
                let angle = v.atan2(u) + time * 0.85;
                let hue = (angle / TAU).rem_euclid(1.0);
                let base = hsv_to_rgb(hue, 0.78, 0.28 + 0.72 * diff);
                [
                    ((base[0] as f32 + spec * 255.0).min(255.0)) as u8,
                    ((base[1] as f32 + spec * 255.0).min(255.0)) as u8,
                    ((base[2] as f32 + spec * 255.0).min(255.0)) as u8,
                ]
            } else {
                let ring = ((r - 0.82).abs() * 14.0).clamp(0.0, 1.0);
                let glow = (1.0 - ring) * (0.55 + 0.35 * (time * 2.5 + u * 4.0).sin());
                [
                    (11.0 + glow * 72.0) as u8,
                    (15.0 + glow * 215.0) as u8,
                    (25.0 + glow * 255.0) as u8,
                ]
            }
        }
        Pattern::PrecisionGrid => {
            let c = (time * 0.45).cos();
            let s = (time * 0.45).sin();
            let rx = u * c - v * s;
            let ry = u * s + v * c;
            let gx = ((rx * 6.0).fract().abs() - 0.5).abs();
            let gy = ((ry * 6.0).fract().abs() - 0.5).abs();
            let line = (gx > 0.44) || (gy > 0.44);
            let diag = (rx - ry).abs() < 0.045 || (rx + ry).abs() < 0.045;
            let circle = ((u * u + v * v).sqrt() - 0.68).abs() < 0.035;
            if circle {
                [255, 198, 92]
            } else if diag {
                [88, 232, 255]
            } else if line {
                [168, 128, 255]
            } else {
                [10, 14, 24]
            }
        }
        Pattern::PrismTorus => {
            let r = (u * u + v * v).sqrt();
            let wave = (r * 9.0 - time * 3.0).sin() * 0.5 + 0.5;
            let spokes = (v.atan2(u) * 6.0 + time * 1.4).cos() * 0.5 + 0.5;
            let band = (1.0 - ((r - 0.54).abs() / 0.34).clamp(0.0, 1.0)).powf(1.4);
            let hue = ((v.atan2(u) / TAU) + r * 0.35 + time * 0.12).rem_euclid(1.0);
            let rgb = hsv_to_rgb(hue, 0.85, (0.18 + 0.82 * wave * spokes) * band);
            [rgb[0].max(10), rgb[1].max(14), rgb[2].max(24)]
        }
        Pattern::ChromaSwatches => {
            let hue = ((u * 0.5 + 0.5) + time * 0.08).rem_euclid(1.0);
            let val = (1.0 - (v * 0.5 + 0.5) * 0.72).clamp(0.15, 1.0);
            let sat = if v > 0.62 { 0.0 } else { 0.88 };
            let checker = ((((u + 1.0) * 6.0) as i32 + ((v + 1.0) * 6.0) as i32) & 1) == 0;
            let mut rgb = hsv_to_rgb(hue, sat, val);
            if v > 0.62 && checker {
                rgb = [235, 240, 250];
            }
            rgb
        }
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1.0 - ((h6 % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

struct DoctorApp {
    caps: TerminalCaps,
    active_session: Option<InlineRasterSession>,
    pattern: Pattern,
    time: f32,
    paused: bool,
    quit: bool,
    switch_backend: bool,
    last_height: u16,
    last: Option<Instant>,
    braille: Canvas,
    halfblock: Canvas,
    quadrant: Canvas,
}

impl DoctorApp {
    fn new(caps: TerminalCaps, active_session: Option<InlineRasterSession>) -> Self {
        Self {
            caps,
            active_session,
            pattern: Pattern::SpectrumOrb,
            time: 0.0,
            paused: false,
            quit: false,
            switch_backend: false,
            last_height: 0,
            last: None,
            braille: Canvas::with_encoding(Encoding::Braille),
            halfblock: Canvas::with_encoding(Encoding::HalfBlock),
            quadrant: Canvas::with_encoding(Encoding::Quadrant),
        }
    }

    fn toggle_backend(&mut self) {
        self.active_session = match self.active_session {
            Some(InlineRasterSession::Kitty(_)) => self.caps.session_for(RasterBackend::Sixel),
            Some(InlineRasterSession::Sixel(_)) => self.caps.session_for(RasterBackend::Kitty),
            _ => self.caps.session_for(RasterBackend::Auto),
        };
    }

    fn draw_canvas_tile(
        canvas: &mut Canvas,
        encoding: Encoding,
        pattern: Pattern,
        time: f32,
        area: Area,
        parent: &mut Chunk<'_>,
    ) -> Result<(), DrawErr> {
        if area.width() < 4 || area.height() < 3 {
            return Ok(());
        }
        let (sx, sy) = encoding.samples_per_cell();
        let inner_w = area.width().saturating_sub(2);
        let inner_h = area.height().saturating_sub(2);
        let pw = usize::from(inner_w) * usize::from(sx);
        let ph = usize::from(inner_h) * usize::from(sy);

        canvas.clear();
        canvas.set_background(Color::Rgb { r: 9, g: 12, b: 20 });
        canvas.set_bound((0, inner_w as i32 - 1), (0, inner_h as i32 - 1));
        for y in 0..ph {
            let v = (y as f32 + 0.5) / ph.max(1) as f32 * 2.0 - 1.0;
            let cy = (ph - 1 - y) as f64;
            for x in 0..pw {
                let u = (x as f32 + 0.5) / pw.max(1) as f32 * 2.0 - 1.0;
                let [r, g, b] = sample_pattern(pattern, u, v, time);
                if encoding == Encoding::Braille {
                    // Raise contrast slightly so Braille dots glow brightly against obsidian bg.
                    if u16::from(r) + u16::from(g) + u16::from(b) > 75 {
                        canvas.set_color(x as f64, cy, Color::Rgb { r, g, b });
                    }
                } else {
                    canvas.set_color(x as f64, cy, Color::Rgb { r, g, b });
                }
            }
        }
        let origin = parent.area().pos();
        let inner = Area::new(
            (origin.x + area.x() + 1, origin.y + area.y() + 1).into(),
            (inner_w, inner_h).into(),
        );
        let sub = parent.from_area(inner)?;
        canvas.draw(sub)?;
        Ok(())
    }

    fn draw_raster_tile(&self, area: Area, parent: &mut Chunk<'_>) -> Result<(), DrawErr> {
        let inner_w = area.width().saturating_sub(2);
        let inner_h = area.height().saturating_sub(2);
        if inner_w < 2 || inner_h < 2 {
            return Ok(());
        }
        let Some(session) = self.active_session else {
            return Ok(());
        };
        let px = session.cell_pixels();
        let target_w = u32::from(inner_w) * u32::from(px.width);
        let target_h = u32::from(inner_h) * u32::from(px.height);
        const MAX_RASTER_SIDE: u32 = 360;
        let (rw, rh) = if target_w.max(target_h) <= MAX_RASTER_SIDE {
            (target_w.max(16), target_h.max(16))
        } else if target_w >= target_h {
            let rw = MAX_RASTER_SIDE;
            let rh = ((u64::from(target_h) * u64::from(MAX_RASTER_SIDE)) / u64::from(target_w))
                .max(16) as u32;
            (rw, rh)
        } else {
            let rh = MAX_RASTER_SIDE;
            let rw = ((u64::from(target_w) * u64::from(MAX_RASTER_SIDE)) / u64::from(target_h))
                .max(16) as u32;
            (rw, rh)
        };
        let mut pixels = Vec::with_capacity((rw * rh) as usize);
        for y in 0..rh {
            let v = (y as f32 + 0.5) / rh as f32 * 2.0 - 1.0;
            for x in 0..rw {
                let u = (x as f32 + 0.5) / rw as f32 * 2.0 - 1.0;
                let [r, g, b] = sample_pattern(self.pattern, u, v, self.time);
                pixels.push(Rgb(r, g, b));
            }
        }
        if let Ok(rc) = RasterCanvas::from_pixels(rw, rh, Rgb(9, 12, 20), pixels) {
            let origin = parent.area().pos();
            let inner = Area::new(
                (origin.x + area.x() + 1, origin.y + area.y() + 1).into(),
                (inner_w, inner_h).into(),
            );
            let mut sub = parent.from_area(inner)?;
            let options = RasterOptions {
                scale: RasterScale::Stretch,
                background: Rgb(9, 12, 20),
                ..RasterOptions::default()
            };
            let _ = sub.raster(&rc, options);
        }
        Ok(())
    }
}

impl Update for DoctorApp {
    fn on_events(&mut self, events: &[Event]) -> Result<(), DrawErr> {
        for event in events {
            if let Event::Key(key) = event {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => self.quit = true,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.quit = true
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => {
                        self.pattern = self.pattern.next();
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        self.pattern = self.pattern.prev();
                    }
                    KeyCode::Char('1') => self.pattern = Pattern::SpectrumOrb,
                    KeyCode::Char('2') => self.pattern = Pattern::PrecisionGrid,
                    KeyCode::Char('3') => self.pattern = Pattern::PrismTorus,
                    KeyCode::Char('4') => self.pattern = Pattern::ChromaSwatches,
                    KeyCode::Char('b') | KeyCode::Char('B') if self.caps.can_switch_backend() => {
                        self.switch_backend = true;
                        self.quit = true;
                    }
                    KeyCode::Char(' ') | KeyCode::Char('p') => self.paused = !self.paused,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn update(&mut self) -> Result<bool, DrawErr> {
        let now = Instant::now();
        let first = self.last.is_none();
        if !self.paused {
            if let Some(last) = self.last {
                self.time += now.duration_since(last).as_secs_f32().min(0.1);
            }
        }
        self.last = Some(now);
        Ok(first || !self.paused)
    }

    fn should_quit(&self) -> bool {
        self.quit
    }

    fn required_size(&self, current: Size) -> Option<Size> {
        Some(Size::from((
            current.width,
            current.height.min(TARGET_INLINE_HEIGHT),
        )))
    }
}

fn style_rgb(fg: [u8; 3], bg: [u8; 3], bold: bool) -> Style {
    let colors = Colors::new(
        Color::Rgb {
            r: fg[0],
            g: fg[1],
            b: fg[2],
        },
        Color::Rgb {
            r: bg[0],
            g: bg[1],
            b: bg[2],
        },
    );
    if bold {
        Style::with_both(colors, Attributes::from(Attribute::Bold))
    } else {
        Style::with_colors(colors)
    }
}

fn draw_box(
    chunk: &mut Chunk<'_>,
    area: Area,
    title: &str,
    accent: [u8; 3],
    bg: [u8; 3],
) -> Result<(), DrawErr> {
    if area.width() < 4 || area.height() < 3 {
        return Ok(());
    }
    let x = area.x();
    let y = area.y();
    let w = area.width();
    let h = area.height();
    let border = style_rgb(accent, bg, false);
    chunk.fill(x, y, w, h, ' ', style_rgb([220, 230, 248], bg, false))?;
    let _ = chunk.set_char(x, y, '╭', border);
    let _ = chunk.set_char(x + w - 1, y, '╮', border);
    let _ = chunk.set_char(x, y + h - 1, '╰', border);
    let _ = chunk.set_char(x + w - 1, y + h - 1, '╯', border);
    for dx in 1..w - 1 {
        let _ = chunk.set_char(x + dx, y, '─', border);
        let _ = chunk.set_char(x + dx, y + h - 1, '─', border);
    }
    for dy in 1..h - 1 {
        let _ = chunk.set_char(x, y + dy, '│', border);
        let _ = chunk.set_char(x + w - 1, y + dy, '│', border);
    }
    let label = format!(" {title} ");
    if w as usize > label.len() + 2 {
        let _ = chunk.set_string(x + 2, y, &label, style_rgb([240, 246, 255], bg, true));
    }
    Ok(())
}

impl Draw for DoctorApp {
    fn draw(&mut self, mut chunk: Chunk) -> Result<Size, DrawErr> {
        let size = chunk.area().size();
        self.last_height = size.height;
        if size.width < 12 || size.height < 6 {
            return Ok(size);
        }
        let bg = [9, 12, 20];
        let hdr_bg = [15, 20, 34];
        chunk.fill(
            0,
            0,
            size.width,
            size.height,
            ' ',
            style_rgb([230, 238, 252], bg, false),
        )?;

        // Header + capability summary bar (3 rows)
        chunk.fill(
            0,
            0,
            size.width,
            3,
            ' ',
            style_rgb([230, 238, 252], hdr_bg, false),
        )?;
        let _ = chunk.set_string(
            1,
            0,
            "RSILLE DOCTOR · Terminal Graphics & Backend Lab",
            style_rgb([108, 232, 255], hdr_bg, true),
        );
        let cell_str = match self.caps.cell_pixels {
            Some(px) => format!("{}×{}px", px.width, px.height),
            None => "n/a".to_owned(),
        };
        let kitty_tag = if self.caps.raster.has_kitty() {
            "Kitty ✓"
        } else {
            "Kitty ✗"
        };
        let sixel_tag = if self.caps.raster.has_sixel() {
            "Sixel ✓"
        } else {
            "Sixel ✗"
        };
        let sync_tag = match self.caps.quirks.sync_update {
            SyncUpdateSupport::Supported => " · Sync ✓",
            SyncUpdateSupport::Unsupported => " · Sync ✗",
            SyncUpdateSupport::NotAdvertised => " · Sync ?",
            SyncUpdateSupport::Unknown => "",
        };
        let width_tag = match self.caps.quirks.ambiguous_width {
            AmbiguousWidth::Narrow => " · BoxW 1c",
            AmbiguousWidth::Wide => " · BoxW 2c!",
            AmbiguousWidth::Unknown => "",
        };
        let summary = format!(
            "{} · {}×{} · Cell {} · {} · {} · TrueColor {}{}{}",
            self.caps.terminal_name,
            size.width,
            size.height,
            cell_str,
            kitty_tag,
            sixel_tag,
            if self.caps.truecolor { "✓" } else { "?" },
            sync_tag,
            width_tag,
        );
        let max_len = size.width.saturating_sub(2) as usize;
        let clipped: String = summary.chars().take(max_len).collect();
        let _ = chunk.set_string(1, 1, &clipped, style_rgb([182, 198, 224], hdr_bg, false));

        let pat_line = if self.caps.can_switch_backend() {
            let (cur, next) = match self.active_session {
                Some(InlineRasterSession::Sixel(_)) => ("Sixel", "Kitty"),
                _ => ("Kitty", "Sixel"),
            };
            format!(
                "Pattern: {} · Raster: {cur}   [1-4 / ←→ pattern · b → {next} · Space {} · q quit]",
                self.pattern.name(),
                if self.paused { "resume" } else { "pause" }
            )
        } else {
            format!(
                "Pattern: {}   [1-4 / ←→ switch · Space {} · q quit]",
                self.pattern.name(),
                if self.paused { "resume" } else { "pause" }
            )
        };
        let pat_clipped: String = pat_line.chars().take(max_len).collect();
        let _ = chunk.set_string(
            1,
            2,
            &pat_clipped,
            style_rgb([138, 156, 188], hdr_bg, false),
        );

        // 4 side-by-side (or 2x2) pipeline tiles
        let body_y = 4u16;
        let body_h = size.height.saturating_sub(body_y + 1);
        if body_h < 4 {
            return Ok(size);
        }

        let tiles = if size.width >= 84 {
            // 4 columns across
            let gap = 1u16;
            let usable = size.width.saturating_sub(2 + gap * 3);
            let tw = usable / 4;
            [
                Area::new((1, body_y).into(), (tw, body_h).into()),
                Area::new((1 + tw + gap, body_y).into(), (tw, body_h).into()),
                Area::new((1 + (tw + gap) * 2, body_y).into(), (tw, body_h).into()),
                Area::new((1 + (tw + gap) * 3, body_y).into(), (tw, body_h).into()),
            ]
        } else {
            // 2x2 grid
            let usable_w = size.width.saturating_sub(3);
            let tw = usable_w / 2;
            let th = body_h / 2;
            [
                Area::new((1, body_y).into(), (tw, th).into()),
                Area::new((2 + tw, body_y).into(), (tw, th).into()),
                Area::new((1, body_y + th).into(), (tw, body_h - th).into()),
                Area::new((2 + tw, body_y + th).into(), (tw, body_h - th).into()),
            ]
        };

        draw_box(&mut chunk, tiles[0], "Braille 2×4", [168, 128, 255], bg)?;
        Self::draw_canvas_tile(
            &mut self.braille,
            Encoding::Braille,
            self.pattern,
            self.time,
            tiles[0],
            &mut chunk,
        )?;

        draw_box(&mut chunk, tiles[1], "HalfBlock 1×2", [72, 224, 255], bg)?;
        Self::draw_canvas_tile(
            &mut self.halfblock,
            Encoding::HalfBlock,
            self.pattern,
            self.time,
            tiles[1],
            &mut chunk,
        )?;

        draw_box(&mut chunk, tiles[2], "Quadrant 2×2", [106, 232, 198], bg)?;
        Self::draw_canvas_tile(
            &mut self.quadrant,
            Encoding::Quadrant,
            self.pattern,
            self.time,
            tiles[2],
            &mut chunk,
        )?;

        let switchable = self.caps.can_switch_backend();
        let raster_title = match self.active_session {
            Some(InlineRasterSession::Kitty(_)) if switchable => "Kitty Pixel [b:Sixel]",
            Some(InlineRasterSession::Kitty(_)) => "Kitty Pixel",
            Some(InlineRasterSession::Sixel(_)) if switchable => "Sixel Pixel [b:Kitty]",
            Some(InlineRasterSession::Sixel(_)) => "Sixel Pixel",
            _ => "Native Raster",
        };
        draw_box(&mut chunk, tiles[3], raster_title, [255, 184, 96], bg)?;
        if self.active_session.is_some() {
            self.draw_raster_tile(tiles[3], &mut chunk)?;
        } else {
            let x = tiles[3].x() + 2;
            let mut y = tiles[3].y() + 2;
            let max_w = tiles[3].width().saturating_sub(4) as usize;
            let lines = [
                "Not detected here.",
                "",
                "Unicode Canvas works",
                "in ANY terminal!",
                "",
                "For Kitty / Sixel:",
                "Ghostty, Kitty,",
                "WezTerm, WT 1.22+",
            ];
            for line in lines {
                if y + 1 >= tiles[3].y() + tiles[3].height() {
                    break;
                }
                let s: String = line.chars().take(max_w).collect();
                let col = if line.starts_with("Unicode") {
                    [110, 232, 165]
                } else {
                    [156, 170, 198]
                };
                let _ = chunk.set_string(x, y, &s, style_rgb(col, bg, false));
                y += 1;
            }
        }

        // Bottom readiness / terminal notes bar
        let foot_y = size.height - 1;
        let notes = terminal_notes(&self.caps);
        let featured_note = if self.caps.quirks.ambiguous_width != AmbiguousWidth::Wide
            && matches!(self.active_session, Some(InlineRasterSession::Sixel(_)))
        {
            notes
                .iter()
                .find(|note| note.contains("Sixel decoder"))
                .or_else(|| notes.first())
        } else {
            notes.first()
        };
        let (foot_text, foot_color) = if let Some(first) = featured_note {
            let suffix = if notes.len() > 1 {
                "  (--plain for all notes)"
            } else {
                ""
            };
            (format!(" Note: {first}{suffix}"), [255, 198, 108])
        } else if self.caps.raster.has_any() {
            (
                format!(
                    " All 8 rsille experiences ready ({}) · try: rsille voxel | clockwork | desk | hud | pet | draw",
                    self.caps.raster.short_label()
                ),
                [150, 168, 198],
            )
        } else {
            (
                " Ready everywhere: voxel · clockwork · desk · hud · jellyfish · doctor (pet/draw need Kitty/Sixel)".to_owned(),
                [150, 168, 198],
            )
        };
        let foot_clipped: String = foot_text.chars().take(size.width as usize).collect();
        let _ = chunk.set_string(0, foot_y, &foot_clipped, style_rgb(foot_color, bg, false));

        Ok(size)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DoctorArgs {
    help: bool,
    plain: bool,
    headless: bool,
    backend: RasterBackend,
}

impl DoctorArgs {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut parsed = Self {
            help: false,
            plain: false,
            headless: false,
            backend: RasterBackend::Auto,
        };
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            match arg {
                "-h" | "--help" => parsed.help = true,
                "--plain" => parsed.plain = true,
                "--headless" => parsed.headless = true,
                "--backend" => {
                    i += 1;
                    let value = args.get(i).ok_or_else(|| {
                        "Missing value for --backend (expected auto, kitty, or sixel)".to_owned()
                    })?;
                    parsed.backend = value.parse::<RasterBackend>().map_err(|_| {
                        format!(
                            "Invalid --backend value '{value}' (expected auto, kitty, or sixel)"
                        )
                    })?;
                }
                _ if arg.starts_with("--backend=") => {
                    let value = &arg["--backend=".len()..];
                    parsed.backend = value.parse::<RasterBackend>().map_err(|_| {
                        format!(
                            "Invalid --backend value '{value}' (expected auto, kitty, or sixel)"
                        )
                    })?;
                }
                other => {
                    return Err(format!(
                        "Unknown option '{other}'. Run `rsille doctor --help` for usage."
                    ));
                }
            }
            i += 1;
        }
        Ok(parsed)
    }
}

fn sixel_inline_padding(session: Option<InlineRasterSession>) -> u16 {
    match session {
        Some(InlineRasterSession::Sixel(px)) => {
            let pad = (6 - px.height % 6) % 6;
            pad.div_ceil(px.height.max(1))
        }
        _ => 0,
    }
}

fn clear_inline_region(
    rendered_height: u16,
    viewport_height: u16,
    session: Option<InlineRasterSession>,
) -> io::Result<()> {
    use crossterm::{
        cursor::{MoveToColumn, MoveToNextLine, MoveToPreviousLine},
        style::ResetColor,
        terminal::{Clear, ClearType},
    };
    use std::io::Write;

    if rendered_height == 0 || viewport_height == 0 {
        return Ok(());
    }
    let pad = sixel_inline_padding(session);
    let content_h = rendered_height.min(viewport_height.saturating_sub(pad).max(1));
    let actual_pad = pad.min(viewport_height.saturating_sub(content_h));
    let total_rows = content_h.saturating_add(actual_pad).min(viewport_height);
    let mut out = io::stdout().lock();
    crossterm::queue!(out, ResetColor)?;
    if actual_pad > 0 {
        crossterm::queue!(out, MoveToNextLine(actual_pad))?;
    }
    crossterm::queue!(out, MoveToColumn(0))?;
    for row in 0..total_rows {
        crossterm::queue!(out, Clear(ClearType::CurrentLine))?;
        if row + 1 < total_rows {
            crossterm::queue!(out, MoveToPreviousLine(1))?;
        }
    }
    out.flush()
}

pub fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let opts = DoctorArgs::parse(args)?;
    if opts.help {
        println!(
            "RSILLE DOCTOR — Terminal graphics probe & multi-backend lab\n\n\
             Usage: rsille doctor [--plain | --headless] [--backend <auto|kitty|sixel>]\n\n\
             --plain                 Print a plain-text capability & quirk report (ideal for bug reports)\n\
             --headless              Verify rendering across all patterns without a TTY\n\
             --backend <protocol>    Select native raster backend: auto (default), kitty, or sixel\n\n\
             Interactive keys: 1-4 / ←→ switch pattern · b switch Kitty/Sixel · Space pause · q / Esc quit"
        );
        return Ok(());
    }
    if opts.headless {
        return verify_headless();
    }
    if opts.plain || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let caps = probe_full(Duration::from_millis(250));
        print!("{}", format_plain_report(&caps));
        return Ok(());
    }

    let caps = probe_full(Duration::from_millis(250));
    let active_session = caps.session_for(opts.backend);
    if opts.backend != RasterBackend::Auto && active_session.is_none() {
        let name = match opts.backend {
            RasterBackend::Kitty => "Kitty",
            RasterBackend::Sixel => "Sixel",
            RasterBackend::Auto => unreachable!(),
        };
        return Err(format!(
            "Requested {name} backend is not available on this terminal (detected: {}). Run `rsille doctor --plain` for details.",
            caps.raster.short_label()
        )
        .into());
    }

    let mut app = DoctorApp::new(caps, active_session);
    loop {
        let (width, height) = crossterm::terminal::size()?;
        let buf_h = height.clamp(1, INLINE_MAX_HEIGHT);
        let used_h = height.clamp(1, TARGET_INLINE_HEIGHT);

        let mut builder = Builder::new();
        builder
            .size((width, buf_h))
            .inline_mode(true)
            .inline_max_height(INLINE_MAX_HEIGHT)
            .enable_raw_mode()
            .enable_hide_cursor()
            .frame_limit(30);
        if let Some(session) = app.active_session {
            builder.inline_raster_session(session);
        }
        let mut event_loop = builder.build_event_loop(app);
        event_loop.set_initial_used_height(used_h);
        app = event_loop.run_returning()?;

        if app.switch_backend {
            let (_, current_height) = crossterm::terminal::size().unwrap_or((width, height));
            clear_inline_region(app.last_height, current_height, app.active_session)?;
            app.toggle_backend();
            app.quit = false;
            app.switch_backend = false;
            app.last = None;
            continue;
        }
        break;
    }
    println!();
    Ok(())
}

fn verify_headless() -> Result<(), Box<dyn Error>> {
    let caps = TerminalCaps::default();
    let report = format_plain_report(&caps);
    assert!(report.contains("rsille doctor"));
    assert!(report.contains("rsille voxel"));

    let mut app = DoctorApp::new(caps, None);
    for pattern in Pattern::ALL {
        app.pattern = pattern;
        app.time = 1.25;
        for (w, h) in [(110, 24), (72, 20), (40, 12)] {
            let size = Size::from((w, h));
            let mut buffer = Buffer::new(size);
            let chunk = Chunk::new(&mut buffer, size.into())?;
            app.draw(chunk)?;
        }
    }
    println!("Doctor headless verified: report formatting and 4-backend calibration lab across all patterns.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    #[test]
    fn headless_doctor_verifies_all_patterns_and_layouts() {
        verify_headless().unwrap();
    }

    #[test]
    fn plain_report_reflects_protocol_availability_and_quirks() {
        let caps = TerminalCaps {
            terminal_name: "iTerm.app".to_owned(),
            raster: RasterSupport::Both,
            cell_pixels: Some(CellPixels {
                width: 14,
                height: 32,
            }),
            quirks: TerminalQuirks {
                ambiguous_width: AmbiguousWidth::Wide,
                sync_update: SyncUpdateSupport::Supported,
            },
            ..TerminalCaps::default()
        };
        let report = format_plain_report(&caps);
        assert!(report.contains("14×32 px"));
        assert!(report.contains("Kitty Graphics : ✓ Supported"));
        assert!(report.contains("Sixel Graphics : ✓ Supported"));
        assert!(report.contains("Sync Update    : ✓ Supported (DEC 2026)"));
        assert!(report.contains("Ambiguous Width: ⚠ 2 cells"));
        assert!(report.contains("Ready (Kitty + Sixel"));
        assert!(report.contains("Terminal Notes:"));
        assert!(report.contains("iTerm2"));
        assert!(report.contains("--backend sixel"));
        assert!(report.contains("ignores P2=1 transparency"));
        assert!(report.contains("rsille pet --backend sixel"));
        assert!(report.contains("--backend kitty"));

        let iterm_sixel_only = TerminalCaps {
            terminal_name: "iTerm.app".to_owned(),
            raster: RasterSupport::Sixel,
            ..TerminalCaps::default()
        };
        let sixel_notes = terminal_notes(&iterm_sixel_only);
        assert_eq!(sixel_notes.len(), 1);
        assert!(sixel_notes[0].contains("ignores P2=1 transparency"));
        assert!(!sixel_notes[0].contains("--backend kitty"));

        let iterm_kitty_only = TerminalCaps {
            terminal_name: "iTerm.app".to_owned(),
            raster: RasterSupport::Kitty,
            ..TerminalCaps::default()
        };
        let kitty_notes = terminal_notes(&iterm_kitty_only);
        assert_eq!(kitty_notes.len(), 1);
        assert!(kitty_notes[0].contains("translates Kitty"));
        assert!(!kitty_notes[0].contains("P2=1"));

        let clean = TerminalCaps {
            terminal_name: "Ghostty".to_owned(),
            raster: RasterSupport::Kitty,
            cell_pixels: Some(CellPixels {
                width: 10,
                height: 20,
            }),
            quirks: TerminalQuirks {
                ambiguous_width: AmbiguousWidth::Narrow,
                sync_update: SyncUpdateSupport::Supported,
            },
            ..TerminalCaps::default()
        };
        let clean_report = format_plain_report(&clean);
        assert!(clean_report.contains("Ready (Kitty)"));
        assert!(!clean_report.contains("Terminal Notes:"));
    }

    #[test]
    fn parses_backend_and_mode_arguments() {
        let to_args = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let parsed = DoctorArgs::parse(&to_args(&["--backend", "sixel", "--plain"])).unwrap();
        assert_eq!(parsed.backend, RasterBackend::Sixel);
        assert!(parsed.plain);

        let eq = DoctorArgs::parse(&to_args(&["--backend=kitty"])).unwrap();
        assert_eq!(eq.backend, RasterBackend::Kitty);

        assert!(DoctorArgs::parse(&to_args(&["--backend", "invalid"])).is_err());
        assert!(DoctorArgs::parse(&to_args(&["--backend"])).is_err());
        assert!(DoctorArgs::parse(&to_args(&["--unknown"])).is_err());
    }

    #[test]
    fn b_key_switches_between_kitty_and_sixel_only_when_both_exist() {
        let px = CellPixels {
            width: 14,
            height: 32,
        };
        let kitty = InlineRasterSession::Kitty(px);
        let sixel = InlineRasterSession::Sixel(px);
        let caps = TerminalCaps {
            raster: RasterSupport::Both,
            cell_pixels: Some(px),
            inline_session: Some(kitty),
            kitty_session: Some(kitty),
            sixel_session: Some(sixel),
            ..TerminalCaps::default()
        };
        let mut app = DoctorApp::new(caps, Some(kitty));
        app.on_events(&[Event::Key(KeyEvent::new(
            KeyCode::Char('b'),
            KeyModifiers::NONE,
        ))])
        .unwrap();
        assert!(app.switch_backend);
        assert!(app.quit);
        app.toggle_backend();
        assert_eq!(app.active_session, Some(sixel));
        app.toggle_backend();
        assert_eq!(app.active_session, Some(kitty));

        // Single-backend terminal ignores 'b'.
        let kitty_only = TerminalCaps {
            raster: RasterSupport::Kitty,
            cell_pixels: Some(px),
            inline_session: Some(kitty),
            kitty_session: Some(kitty),
            ..TerminalCaps::default()
        };
        let mut single = DoctorApp::new(kitty_only, Some(kitty));
        single
            .on_events(&[Event::Key(KeyEvent::new(
                KeyCode::Char('b'),
                KeyModifiers::NONE,
            ))])
            .unwrap();
        assert!(!single.switch_backend);
        assert!(!single.quit);
    }
}
