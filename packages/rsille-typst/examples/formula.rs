//! Typst block math displayed directly through rsille's raster widget.

use std::{error::Error, sync::Arc, time::Duration};

use rsille::tui::prelude::*;
use rsille_typst::{MathRenderer, RenderOptions};

const DEFAULT_FORMULA: &str = "sum_(k=1)^n k = frac(n(n+1), 2)";
const HELP: &str = "Typst block formula — direct terminal display

Usage: formula [OPTIONS] ['Typst math contents']
  --backend MODE       auto (default), kitty or sixel
  --cell-pixels WxH    Measured physical pixels per character cell
  --force-cell-pixels  Confirm a measured override equal to the terminal grid
  --headless           Check the same widget/Runtime in memory, without TTY I/O
  --help, -h           Show usage
  --                   Treat the remaining argument as formula source

q / Esc quits. Formula defaults to sum_(k=1)^n k = frac(n(n+1), 2).
Use Typst math contents, without surrounding dollar signs; not LaTeX.
Inline on the normal screen, without mouse capture or an alternate screen.
The overlay uses the formula's natural size and clips to narrow or short terminals.
Auto negotiates Kitty first, then advertised Sixel. Explicit modes assume support.
Sixel requires safe positioned graphics, local line erasure and transparent band padding.
Cell pixels are the physical dimensions of one character cell. If measurement
fails, supply --cell-pixels WxH. Restart after font or DPI changes.
Headless mode never probes. Supply cell pixels to also check encoded output.";

#[derive(Default, Debug)]
struct Options {
    backend: Option<RasterBackend>,
    pixels: Option<CellPixels>,
    force_cell_pixels: bool,
    headless: bool,
    help: bool,
    formula: Option<String>,
}

impl Options {
    fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = arguments.into_iter();
        let mut literal = false;
        while let Some(argument) = args.next() {
            if literal || !argument.starts_with('-') {
                if options.formula.replace(argument).is_some() {
                    return Err("provide one quoted Typst formula; use --help".into());
                }
                continue;
            }
            match argument.as_str() {
                "--" => literal = true,
                "--backend" => {
                    options.backend = Some(args.next().ok_or("--backend needs a mode")?.parse()?)
                }
                "--cell-pixels" => {
                    let value = args.next().ok_or("--cell-pixels needs WxH")?;
                    let (width, height) = value.split_once('x').ok_or("cell pixels must be WxH")?;
                    options.pixels = Some(CellPixels {
                        width: width.parse().map_err(|_| "invalid cell pixel width")?,
                        height: height.parse().map_err(|_| "invalid cell pixel height")?,
                    });
                }
                "--force-cell-pixels" => options.force_cell_pixels = true,
                "--headless" => options.headless = true,
                "--help" | "-h" => options.help = true,
                _ => return Err(format!("unknown argument: {argument}; use --help")),
            }
        }

        if options.force_cell_pixels && options.pixels.is_none() {
            return Err("--force-cell-pixels requires --cell-pixels WxH".into());
        }
        Ok(options)
    }

    fn session(&self, grid: (u16, u16)) -> Result<Option<InlineRasterSession>, Box<dyn Error>> {
        if let Some(pixels) = self.pixels {
            CellPixels::resolve(Some(pixels))?;
            if (pixels.width, pixels.height) == grid && !self.force_cell_pixels {
                return Err("--cell-pixels matches columns x rows; confirm measured values with --force-cell-pixels".into());
            }
        }
        let backend = self.backend.unwrap_or(RasterBackend::Auto);
        if self.headless {
            return Ok(self.pixels.map(|pixels| match backend {
                RasterBackend::Sixel => InlineRasterSession::Sixel(pixels),
                _ => InlineRasterSession::Kitty(pixels),
            }));
        }
        Ok(Some(match backend {
            RasterBackend::Auto => {
                backend.negotiate_inline(self.pixels, Duration::from_millis(500))?
            }
            RasterBackend::Kitty => InlineRasterSession::Kitty(CellPixels::resolve(self.pixels)?),
            RasterBackend::Sixel => InlineRasterSession::Sixel(CellPixels::resolve(self.pixels)?),
        }))
    }
}

// MathRenderer exposes composited RGB. Rendering over black and white recovers
// coverage even for custom-colored ink. RasterCanvas has a binary opacity mask.
fn render_formula(
    renderer: &MathRenderer,
    formula: &str,
    pixels: CellPixels,
) -> Result<RasterCanvas, Box<dyn Error>> {
    let options = RenderOptions {
        foreground: Rgb(245, 245, 245),
        background: Rgb(0, 0, 0),
        ..RenderOptions::default()
    };
    let dark = renderer.render_with_diagnostics(formula, &options)?;
    for warning in dark.warnings {
        eprintln!("Typst warning: {}", warning.message);
    }
    let light = renderer.render(
        formula,
        &RenderOptions {
            background: Rgb(255, 255, 255),
            ..options
        },
    )?;
    // Pad the final partial cell here: Original scale otherwise letterboxes it
    // with an opaque color outside the source image.
    let mut canvas = RasterCanvas::new_transparent(
        light.width().next_multiple_of(u32::from(pixels.width)),
        light.height().next_multiple_of(u32::from(pixels.height)),
    )?;
    for (i, (&Rgb(r, g, b), white)) in dark.canvas.pixels().iter().zip(light.pixels()).enumerate() {
        let alpha = 255 - white.0.saturating_sub(r);
        if alpha >= 128 {
            let straight = |c: u8| {
                ((u32::from(c) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8
            };
            canvas.set_pixel(
                (i as u32 % light.width()) as i32,
                (i as u32 / light.width()) as i32,
                Rgb(straight(r), straight(g), straight(b)),
            );
        }
    }
    Ok(canvas)
}

struct State {
    canvas: Arc<RasterCanvas>,
    formula_size: (u16, u16),
}

// Headless metadata checks use synthetic cell dimensions, never terminal discovery.
fn cell_pixels(session: Option<InlineRasterSession>) -> CellPixels {
    session
        .map(InlineRasterSession::cell_pixels)
        .unwrap_or(CellPixels {
            width: 10,
            height: 20,
        })
}

fn formula_size(canvas: &RasterCanvas, session: Option<InlineRasterSession>) -> (u16, u16) {
    cell_pixels(session)
        .size_for_pixels(canvas.width(), canvas.height())
        .expect("validated cell metrics and bounded Typst dimensions")
        .into()
}

#[derive(Clone)]
enum Msg {
    Quit,
}

fn view(state: &State) -> impl Widget<Msg> {
    // A root flex paints its surface across the row. A stack leaves it untouched.
    stack().child(
        col().key("layout").align_items(AlignItems::Start).child(
            raster_canvas(Arc::clone(&state.canvas))
                .key("formula")
                .overlay()
                .scale(RasterScale::Original)
                .align_x(RasterAlign::Start)
                .align_y(RasterAlign::Start)
                .fixed(state.formula_size.0, state.formula_size.1),
        ),
    )
}

fn application(
    state: State,
    session: Option<InlineRasterSession>,
    size: (u16, u16),
) -> Runtime<State, Msg> {
    let app = App::new(state)
        .mode(Mode::Inline)
        .disable_mouse_capture()
        .with_motion_policy(MotionPolicy::disabled())
        .with_quit_key(KeyCode::Esc)
        .on_key(KeyCode::Char('q'), || Msg::Quit);
    match session {
        Some(session) => app.inline_raster_session(session),
        None => app,
    }
    .update(|_: &mut State, Msg::Quit, ctx: &mut UpdateCtx<Msg>| ctx.exit())
    .view(view)
    .build()
    .size(size.0, size.1)
}

// Exercise the same renderer used by the terminal loop, not just layout metadata.
fn check_output(
    frame: &rsille::render::buffer::Buffer,
    session: InlineRasterSession,
) -> Result<(), Box<dyn Error>> {
    use rsille::render::{area::Size, buffer::Buffer, chunk::Chunk, Builder, Draw, DrawErr};
    struct Snapshot(Buffer);
    impl Draw for Snapshot {
        fn draw(&mut self, mut target: Chunk) -> Result<Size, DrawErr> {
            for (x, y, cell) in self.0.all_cells() {
                target.set_forced(x, y, cell.content.clone())?;
            }
            for (x, y, raster) in self.0.overlay_cells() {
                target.overlay_raster_cell(x, y, raster.clone())?;
            }
            Ok(self.0.size())
        }
    }
    assert!(frame.raster_cells().next().is_none());
    assert!(frame.overlay_cells().next().is_some());
    assert!(frame.all_cells().all(|(_, _, cell)| cell
        .content
        .style
        .colors
        .and_then(|c| c.background)
        .is_none()));
    let mut bytes = Vec::new();
    let mut renderer = Builder::new()
        .size(frame.size().into())
        .inline_mode(true)
        .inline_max_height(frame.size().height)
        .inline_raster_session(session)
        .build_render(Snapshot(frame.clone()), &mut bytes);
    renderer.render()?;
    let stats = renderer.raster_stats();
    renderer.render()?;
    assert_eq!(
        renderer.raster_stats(),
        stats,
        "unchanged frame resends tiles"
    );
    drop(renderer);
    for forbidden in [b"\x1b[?1049h".as_slice(), b"\x1b[?1000h", b"\x1b[2J"] {
        assert!(!bytes.windows(forbidden.len()).any(|part| part == forbidden));
    }
    let prefix = if matches!(session, InlineRasterSession::Kitty(_)) {
        b"\x1b_G".as_slice()
    } else {
        b"\x1bP"
    };
    assert!(bytes.windows(prefix.len()).any(|part| part == prefix));
    Ok(())
}

fn headless(
    canvas: Arc<RasterCanvas>,
    session: Option<InlineRasterSession>,
) -> Result<(), Box<dyn Error>> {
    let formula_size = formula_size(&canvas, session);
    let rows = formula_size.1.min(50);
    for key in [KeyCode::Char('q'), KeyCode::Esc] {
        let mut runtime = application(
            State {
                canvas: Arc::clone(&canvas),
                formula_size,
            },
            session,
            (100, rows.min(29)),
        );
        runtime.step(&[])?;
        assert!(runtime.frame().has_raster());
        if let Some(session) = session {
            check_output(runtime.frame(), session)?;
        }
        let bounds = runtime
            .bounds(&WidgetPath::root().child("layout").child("formula"))
            .unwrap();
        assert_eq!(bounds.size().width, formula_size.0.min(100));
        assert_eq!(bounds.size().height, formula_size.1.min(rows.min(29)));
        runtime.step(&[Event::Resize(12, rows.min(15))])?;
        assert!(runtime.frame().has_raster());
        if let Some(session) = session {
            check_output(runtime.frame(), session)?;
        }
        runtime.step(&[Event::Resize(100, rows.min(29))])?;
        if let Some(session) = session {
            check_output(runtime.frame(), session)?;
        }
        runtime.step(&[Event::Key(key.into())])?;
        assert!(runtime.exit_reason().is_some());
    }
    println!("Headless checks passed: inline, natural size {formula_size:?}, content cap {rows} rows, no alternate screen/mouse/global erase; Typst -> RasterCanvas -> App/raster_canvas, resize and q/Esc; native configurations additionally check encoded output and unchanged-frame reuse. Real terminal behavior was not tested.");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = Options::parse(std::env::args().skip(1))?;
    if options.help {
        println!("{HELP}");
        return Ok(());
    }
    let size = if options.headless {
        (100, 30)
    } else {
        crossterm::terminal::size()?
    };
    let session = options.session(size)?;

    // Fixed, explicit font assets; no system font search or runtime downloads.
    let renderer = MathRenderer::new(typst_assets::fonts(), "New Computer Modern Math")?;
    let canvas = Arc::new(render_formula(
        &renderer,
        options.formula.as_deref().unwrap_or(DEFAULT_FORMULA),
        cell_pixels(session),
    )?);
    if options.headless {
        headless(canvas, session)
    } else {
        let formula_size = formula_size(&canvas, session);
        application(
            State {
                canvas,
                formula_size,
            },
            session,
            size,
        )
        .run()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn natural_dimensions_use_cell_metrics_not_viewport() {
        let renderer =
            MathRenderer::new(typst_assets::fonts(), "New Computer Modern Math").unwrap();
        let canvas = renderer
            .render(DEFAULT_FORMULA, &RenderOptions::default())
            .unwrap();
        for (width, height) in [(10, 20), (8, 18), (1, 1)] {
            let session = Some(InlineRasterSession::Kitty(CellPixels { width, height }));
            assert_eq!(
                formula_size(&canvas, session),
                (
                    canvas.width().div_ceil(u32::from(width)) as u16,
                    canvas.height().div_ceil(u32::from(height)) as u16,
                )
            );
        }
        headless(Arc::new(canvas), None).unwrap();
    }

    #[test]
    fn explicit_modes_and_arguments() {
        let default = options(&[]).unwrap();
        assert!(!default.help && !default.headless && default.pixels.is_none());
        assert!(options(&["--cell-pixels", "8x18"]).is_ok());
        assert!(options(&["--sixel"]).is_err());
        assert!(options(&["--help"]).unwrap().help);
        assert!(options(&["-h"]).unwrap().help);
        assert!(options(&["--force-cell-pixels"]).is_err());
        assert!(options(&["--text-only"]).is_err());
        assert!(options(&["x", "y"]).is_err());
        assert_eq!(
            options(&["--", "-x"]).unwrap().formula.as_deref(),
            Some("-x")
        );
    }

    #[test]
    fn gaussian_integral_reaches_both_native_backends_with_transparency() {
        let renderer =
            MathRenderer::new(typst_assets::fonts(), "New Computer Modern Math").unwrap();
        let canvas = Arc::new(
            render_formula(
                &renderer,
                "integral_(-infinity)^infinity e^(-x^2) dif x = sqrt(pi)",
                cell_pixels(None),
            )
            .unwrap(),
        );
        assert!((0..canvas.height())
            .any(|y| (0..canvas.width()).any(|x| canvas.visible_pixel(x, y).is_none())));
        assert!((0..canvas.height())
            .any(|y| (0..canvas.width()).any(|x| canvas.visible_pixel(x, y).is_some())));
        for mode in ["kitty", "sixel"] {
            let session = options(&["--backend", mode, "--headless", "--cell-pixels", "10x20"])
                .unwrap()
                .session((100, 30))
                .unwrap();
            headless(Arc::clone(&canvas), session).unwrap();
        }
    }

    #[test]
    fn headless_validates_metrics_without_probing() {
        assert!(options(&["--headless"])
            .unwrap()
            .session((100, 30))
            .unwrap()
            .is_none());
        for pixels in ["0x18", "100x30"] {
            assert!(options(&["--headless", "--cell-pixels", pixels])
                .unwrap()
                .session((100, 30))
                .is_err());
        }
        assert!(options(&[
            "--headless",
            "--cell-pixels",
            "100x30",
            "--force-cell-pixels"
        ])
        .unwrap()
        .session((100, 30))
        .is_ok());
    }
}
