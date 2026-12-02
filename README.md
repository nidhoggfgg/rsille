# rsille

English · [中文](README_cn.md)

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=en)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)
[![platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-informational.svg)](#try-the-pet)

rsille is a Rust library for building terminal interfaces and drawing graphics. Its widgets can float over a running shell. DeepSeek Pet uses this to let a little whale swim across the screen while you type commands and read their output.

[![Neovim editing rsille’s Rust source with the whale and its feeding menu over the editor](imgs/deepseek-pet-neovim.png)](https://rsille.vercel.app/?lang=en#overlay)

[Watch the 72-second terminal recording](https://rsille.vercel.app/?lang=en#overlay)

## Try the pet

```sh
cargo install rsille-playground --locked
rsille pet
```

You can also [download a binary for Linux, macOS, or Windows](https://rsille.vercel.app/download?lang=en). Once the pet is running, right-click the whale to feed it a dried fish. Press **Ctrl+]** to leave the session.

- **In Neovim**, try `rsille pet -- nvim README.md` in kitty or Ghostty to keep the pet visible while you edit.
- **At a shell prompt**, you can also use WezTerm, iTerm2, foot, or Windows Terminal 1.22 or later. In Windows Terminal the pet hides while a fullscreen program such as Neovim is open and reappears when you return to the shell.

Run `rsille doctor` to check graphics support in your terminal. See [terminal compatibility](packages/rsille-overlay/README.md#graphics-and-the-mouse) for backend differences and the [DeepSeek Pet guide](packages/rsille-playground/deepseek-pet/README.md) for controls and settings.

## Build a widget over your shell

This widget shows the last command you ran in bash, fish, or zsh. It sits in the top-right corner of your shell. Click × to clear it. Enable the `overlay` feature in your `Cargo.toml`.

```toml
[dependencies]
rsille = { version = "3.4.3", features = ["overlay"] }
```

```rust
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

<details>
<summary>Another Rust example: an animated inline counter</summary>

```rust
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

</details>

## More examples

Run `rsille` to open the demo menu, `rsille desk` to try the Lumen workspace, or `rsille voxel` to explore a block world.

| Function Plotter · 2D curves and 3D surfaces | Lumen · draggable windows |
| --- | --- |
| [![3D mathematical surfaces, helix and trefoil knot rendered by rsille draw](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README.md) | [![Lumen workspace with a 3D canvas, live curves, and draggable floating windows](examples/lumen/preview-desk.png)](examples/lumen/README.md) |

| Clockwork · 132 animated parts | Pokémon battle · 3D scene with move buttons |
| --- | --- |
| [![132 mechanical parts disassembling and assembling into animated 3D creatures](examples/clockwork/preview.gif)](examples/clockwork/README.md) | [![Pikachu and Blastoise in a 3D terminal arena with interactive move buttons](examples/pokemon-battle/preview.png)](examples/pokemon-battle/README.md) |

The plotter preview is an offline RGB render. The other three previews use rendered terminal frames. The Clockwork GIF is sped up.

## Documentation

- [Example gallery](examples/README.md) · [Playground installation and commands](packages/rsille-playground/README.md)
- [Rust API reference](https://docs.rs/rsille) · [TUI widget examples](packages/rsille-tui/examples/README.md)
- [Widgets and layouts](packages/rsille-tui/README.md) · [Shell overlays and terminal compatibility](packages/rsille-overlay/README.md#graphics-and-the-mouse)
- [Unicode canvas](packages/rsille-canvas/README.md) · [Pixel rendering](packages/rsille-render/README.md) · [Typst math](packages/rsille-typst/README.md) · [Syntax highlighting](packages/rsille-syntect/README.md)
- [rsille coding agent skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md) · [MIT license](LICENCE)
