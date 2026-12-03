# rsille

English · [中文](README_cn.md)

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=en)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)

rsille is a Rust framework for building terminal interfaces with widgets and graphics. You can put buttons, text editors, and a drawing canvas in the same layout, then run it inline at the prompt or as a fullscreen application.

## Examples

| TUI · Build draggable windows from widgets | Canvas · Draw color graphics with Unicode characters |
| --- | --- |
| [![Draggable, resizable windows over Lumen’s 3D workspace](examples/lumen/preview-desk.png)](examples/lumen/README.md) | [![A ringed planet drawn with colored Braille characters in Neon Observatory](imgs/readme-neon-orbit.png)](examples/neon-observatory/README.md)<br>[![A first-person voxel world drawn with half-block characters, with a cabin beside a lake](examples/minecraft/preview.png)](examples/minecraft/README.md) |

| Math rendering · Typeset with Typst and plot with `rsille draw` | overlay · Draw over other TUIs and shells |
| --- | --- |
| [![A Bash prompt running the Typst formula example, with the Gaussian integral rendered below the command](imgs/readme-gaussian-integral.png)](packages/rsille-typst/README.md)<br>[![Rotating surfaces, a helix, and a trefoil knot rendered by the function plotter](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README.md) | [![DeepSeek Pet’s feeding menu open over a Neovim editing session](imgs/deepseek-pet-neovim.png)](packages/rsille-playground/deepseek-pet/README.md) |

[More runnable examples](examples/README.md)

## Quick start

### Build a searchable theme picker

Type `li` to find Light and press Enter to switch the whole palette to light colors. You can also choose a theme with ↑ / ↓. Press Esc to exit.

![Searching for themes and switching between Tokyo Night, Dracula, and Light](imgs/readme-theme-picker.gif)

Add rsille to your Rust project's `Cargo.toml`.

```toml
[dependencies]
rsille = "3"
```

Put this in `src/main.rs` and run `cargo run`.

```rust
use rsille::tui::prelude::*;

fn main() -> WidgetResult<()> {
    App::new(String::from("Tokyo Night"))
        .mode(Mode::Inline)
        .with_theme_from(|name| match name.as_str() {
            "Light" => Theme::light(),
            "Dracula" => Theme::dracula(),
            _ => Theme::tokyo_night(),
        })
        .update(|name, choice, ctx| match choice {
            Some(next) => *name = next,
            None => ctx.exit(),
        })
        .view(|name| {
            command_palette()
                .border(BorderStyle::Rounded)
                .title(format!("Theme · {name}"))
                .placeholder("Search themes")
                .items(["Tokyo Night", "Dracula", "Light"].map(|s| CommandItem::new(s, s)))
                .on_submit(Some)
                .on_close(|| None)
        })
        .run()?;
    Ok(())
}
```

### Try the Playground

Install the separate `rsille-playground` package and run `rsille` to open the interactive demo menu.

```sh
cargo install rsille-playground --locked
rsille
```

You can also open the function plotter with `rsille draw` or launch the terminal pet with `rsille pet`. See the [Playground guide](packages/rsille-playground/README.md) for all commands and supported terminals.

## Cargo features

| Feature | Enabled by default | What it adds |
| --- | --- | --- |
| [`raster`](examples/canvas/README.md) | Yes | An RGB canvas for displaying pixels in terminals that support the Kitty graphics protocol or Sixel. |
| [`overlay`](packages/rsille-overlay/README.md) | No | Interactive widgets over a running shell and events for tracking shell commands. Also enables `raster`. |

To build a shell overlay, enable `overlay` in `Cargo.toml`.

```toml
[dependencies]
rsille = { version = "3", features = ["overlay"] }
```

If you only need the core widgets and Unicode canvas, you can set `default-features = false` on the `rsille` dependency.

## Other resources

- [Rust API reference](https://docs.rs/rsille) · [Widgets and layout](packages/rsille-tui/README.md) · [Unicode canvas](packages/rsille-canvas/README.md) · [Terminal buffers and rendering](packages/rsille-render/README.md)
- Extension crates for [Typst math](packages/rsille-typst/README.md) and [syntax highlighting](packages/rsille-syntect/README.md)
- [rsille coding agent skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md) · [MIT license](LICENCE)
