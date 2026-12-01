# rsille

English · [中文](README_cn.md)

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=en)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)
[![platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-informational.svg)](#try-it-in-10-seconds)

<img align="right" src="examples/ai-babies/preview-deepseek.gif" width="108" alt="DeepSeek terminal pet">

**Make your terminal come alive.**

Float an animated pet or clickable HUD **directly over your live shell** — even on top of `Neovim` with zero flicker. Explore a first-person 3D voxel world, spin 3D math surfaces right in your command line, or run desktop-style floating workspaces — across **Linux, macOS, and Windows**.

## One terminal. Many possibilities.

| Pixel graphics · Kitty & Sixel | Desktop-style workspaces · TUI |
| --- | --- |
| [![3D mathematical surfaces, helix and trefoil knot rendered by rsille draw](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README.md) | [![Lumen workspace with a 3D canvas, live curves, and draggable floating windows](examples/lumen/preview-desk.png)](examples/lumen/README.md) |
| **Crisp pixels beyond character shapes.** Plot smooth 2D curves, rotating 3D surfaces, photos, and Typst math formulas directly inside your terminal UI. | **Desktop freedom inside the CLI.** Drag and resize floating windows, dock panels, live 3D canvases, glowing animations, and command palettes with fluid mouse and keyboard control. |

| Continuous 3D motion · Unicode Canvas | Graphics & controls · One live scene |
| --- | --- |
| [![132 mechanical parts disassembling and assembling into animated 3D creatures](examples/clockwork/preview.gif)](examples/clockwork/README.md) | [![Pikachu and Blastoise in a 3D terminal arena with interactive move buttons](examples/pokemon-battle/preview.png)](examples/pokemon-battle/README.md) |
| **Fluid 3D animation in any True Color terminal.** Watch 132 kinetic brass and porcelain parts assemble, scatter with magnetic pulses, and orbit smoothly — no image protocol required. | **Visuals and UI work as one.** 3D arenas, clickable buttons, light sweeps, frosted backdrops, and live status bars blend seamlessly into interactive games and expressive tools. |

*Function Plotter is an offline RGB preview; other previews are exported directly from rendered terminal frames (Clockwork GIF is sped up).*

Explore the full **[example gallery](examples/README.md)** — including a [first-person 3D voxel sandbox](examples/minecraft/README.md), a [drag-and-drop file manager](examples/orbit-files/README.md), a [perspective puzzle game](examples/folded-harbor/README.md), and a [seven-page widget showcase](examples/tui-showcase/README.md).

## Float directly over your live shell

[![Real-terminal demo of rsille pet floating over shell and Neovim](web/media/promo-cover-en.jpg)](https://rsille.vercel.app/?lang=en#overlay)

> ▶ **[Watch the 72-second real-terminal demo on rsille.vercel.app](https://rsille.vercel.app/?lang=en#overlay)**

Most terminal apps take over your entire screen. **`rsille`** can float directly on top of the shell you are already using — restoring every covered character seamlessly as things move, without ever interrupting your workflow.

- **Reacts to what you do**: Run `rsille pet` and a pixel whale chimes in as you type `git`, `cargo`, or `npm`, cheers on passing tests, chases your cursor and dried fish treats, blows bubbles, and even nibbles printed text.
- **Zero-flicker over Neovim & Vim**: Even inside fast-refreshing fullscreen editors (`rsille pet -- nvim README.md`), the whale keeps swimming right on top while clicks outside pass straight through to your editor.
- **Practical HUDs too**: Run `rsille hud` in any terminal to float a draggable workspace bar with a folder tree (one-click `cd here`), live command timer, task checklist, and quick macros. Press **Ctrl+]** anytime to exit cleanly.

## Try it in 10 seconds

You don't need to write a line of Rust. Run **`rsille`** with no arguments to open the live **30 FPS interactive showcase launcher**, or jump straight into any of the **eight built-in experiences**:

| Command | What you get in your terminal |
| --- | --- |
| **`rsille pet`** | A swimming whale pet over your live shell — or wrap any app like `rsille pet -- nvim README.md`. Reacts to commands, chases treats, blows bubbles, and nibbles text. *(Kitty / Sixel)* |
| **`rsille voxel`** | First-person 3D block sandbox: explore terrain, lakes, and cabins; mine, build, fly, and toggle day/night. *(Alias: `craft`, any True Color terminal)* |
| **`rsille desk`** | Desktop-style TUI workspace with draggable/resizable floating windows, Dock, live 3D canvas, visual effects, command palette (`Ctrl+K`), and themes. *(Alias: `lumen`, any True Color terminal)* |
| **`rsille clockwork`** | 132 mechanical parts assembling into a walker, ornithopter, and flower — scatter with magnetic pulses or drag to orbit. *(Any True Color terminal)* |
| **`rsille hud`** | Practical draggable HUD over your live shell: folder tree with one-click `cd here`, command timer & exit badge, task checklist, and quick macros. *(Any terminal)* |
| **`rsille draw`** | Inline math plotter for 2D Cartesian, polar, and parametric curves, rotating 3D surfaces, and `:grid` multi-panel layouts. *(Kitty / Sixel)* |
| **`rsille jellyfish`** | Luminous deep-sea jellyfish aquarium drifting smoothly inside any True Color terminal. |
| **`rsille doctor`** | Check your terminal's graphics support and compare Braille, Half-Block, Quadrant, and native pixel rendering live side-by-side. |

### Download a binary (no Rust required)

Grab the standalone executable from the **[rsille Download Page](https://rsille.vercel.app/download?lang=en)** (or [GitHub Releases](https://github.com/nidhoggfgg/rsille/releases?q=rsille-playground)) for Linux (`x64`/`ARM64`), macOS (`Apple Silicon`/`Intel`), or Windows (`rsille.exe`):

```sh
# Linux / macOS (example: macOS Apple Silicon)
mv rsille-macos-apple-silicon rsille && chmod +x rsille
./rsille        # Open the 8-in-1 interactive launcher
./rsille pet    # Or launch the whale pet directly
```

```powershell
# Windows (best in Windows Terminal 1.22+)
.\rsille.exe                                  # Open the 8-in-1 interactive launcher
.\rsille.exe pet -- powershell.exe -NoLogo    # Or launch the whale pet over PowerShell
```

### Or install with Cargo

```sh
cargo install rsille-playground --locked
rsille              # Live 30 FPS showcase launcher
rsille pet          # Live shell whale pet (Ctrl+] to exit)
rsille voxel        # First-person 3D voxel world
rsille desk         # Floating-window TUI workspace
rsille hud          # Floating files, tasks & timer over your shell
```

See the [Playground guide](packages/rsille-playground/README.md) and [DeepSeek Pet guide](packages/rsille-playground/deepseek-pet/README.md) for controls, custom pet dialogue, and feature toggles.

## Looks great in any terminal — shines in modern ones

`rsille` adapts automatically to the terminal you already use:

- **Works in any True Color terminal**: Pure Unicode Canvas renders crisp sprites, gradients, and 3D worlds using Braille, Half-Block, and 2×2 Quadrant graphics — like this 20-row pixel trio from [AI Babies](examples/ai-babies/README.md):

[![Pixel characters rendered in 20 terminal rows with Unicode Quadrant graphics](imgs/readme-canvas-quadrant.png)](examples/ai-babies/README.md)

- **Native pixel graphics when available**: In **Kitty**, **Ghostty**, **WezTerm**, **iTerm2**, **Foot**, or **Windows Terminal 1.22+**, `rsille` automatically negotiates Kitty or Sixel graphics for full-color pixel art, transparent live-shell pets, rotating 3D surfaces, and sharp math formulas.

## Build your own

<img align="right" src="examples/ai-babies/preview-pet.gif" width="96" alt="">

Everything above is powered by one cohesive Rust crate. Use the same declarative API to build fullscreen workspaces, inline animated CLI tools, or clickable widgets floating over a live shell.

```toml
[dependencies]
rsille = "3.4.3"
# Optional: float widgets or graphics over a live shell
# rsille = { version = "3.4.3", features = ["overlay"] }
# Lightweight build: TUI + Unicode Canvas only
# rsille = { version = "3.4.3", default-features = false }
```

### An animated inline app in 20 lines

```rust,no_run
use std::time::Duration;
use rsille::tui::prelude::*;

fn main() -> WidgetResult<()> {
    let exit = App::new(0_u32)
        .mode(Mode::Inline)
        .update(|count, (), _ctx| *count += 1)
        .view(|count| {
            visual(
                button(format!("Count: {count}"))
                    .variant(ButtonVariant::Ghost)
                    .on_click(|| ()),
            )
            .gradient(
                Color::Rgb(70, 220, 255),
                Color::Rgb(240, 110, 255),
                GradientDirection::Horizontal,
            )
            .highlight_sweep()
            .animation(looping_visual_spec(Duration::from_secs(2)))
        })
        .run()?;

    println!("Final count: {}", exit.state);
    Ok(())
}
```

<img src="imgs/readme-counter-en.gif" width="424" alt="Gradient counter button with a looping light sweep and live count">

### A clickable widget floating over your shell

With `features = ["overlay"]`, any `rsille` widget can float over your live shell and react to commands:

```rust,no_run
use rsille::overlay::{Anchor, Session, ShellEvent, WidgetOverlay};
use rsille::tui::prelude::*;

fn main() -> std::io::Result<()> {
    let app = App::new(String::new())
        .update(|last: &mut String, msg: Option<String>, _ctx| *last = msg.unwrap_or_default())
        .view(|last: &String| {
            row::<Option<String>>()
                .child(label(last.clone()).width(20))
                .child(button("×").on_click(|| None))
        })
        .build();

    let overlay = WidgetOverlay::new(app, (24, 1))
        .anchor(Anchor::TopRight)
        .on_shell(|event| match event {
            ShellEvent::Exec(line) => Some(Some(line.to_owned())),
            _ => None,
        });

    Session::new().mouse(true).run(overlay)?;
    Ok(())
}
```

### Build with an AI coding agent

Install the official [rsille skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md) so your coding agent knows the v3 widgets, layouts, graphics, and animations out of the box:

```bash
npx skills add nidhoggfgg/rsille.skills --skill rsille
```

## Ecosystem & resources

| Crate | What it brings | Guide |
| --- | --- | --- |
| `rsille` | All-in-one framework (`tui`, `render`, `canvas`, `raster`, optional `overlay`) | [src/lib.rs](src/lib.rs) |
| `rsille-tui` | Floating windows, Flex/Grid layouts, rich widgets, pointer gestures & visual effects | [packages/rsille-tui](packages/rsille-tui/README.md) |
| `rsille-canvas` | Braille, Half-Block, and Quadrant color canvases for 2D/3D graphics in any terminal | [packages/rsille-canvas](packages/rsille-canvas/README.md) |
| `rsille-overlay` | Interactive widgets & transparent graphics floating over your live shell | [packages/rsille-overlay](packages/rsille-overlay/README.md) |
| `rsille-render` | Terminal renderer with native Kitty & Sixel pixel graphics | [packages/rsille-render](packages/rsille-render/README.md) |
| `rsille-typst` | Render crisp Typst math formulas directly inside your terminal | [packages/rsille-typst](packages/rsille-typst/README.md) |
| `rsille-syntect` | Multi-language syntax highlighting for `CodeViewer` | [packages/rsille-syntect](packages/rsille-syntect/README.md) |
| `rsille-playground` | Standalone `rsille` CLI bundling all eight interactive terminal experiences | [packages/rsille-playground](packages/rsille-playground/README.md) |

- **[Project Homepage & Live Video](https://rsille.vercel.app/?lang=en)** · **[Direct Downloads](https://rsille.vercel.app/download?lang=en)**
- **[Example Gallery](examples/README.md)** — full apps, games, and 3D demos
- **[TUI Widget Examples](packages/rsille-tui/examples/README.md)** — focused demos of widgets and visual effects
- **[MIT License](LICENCE)**
