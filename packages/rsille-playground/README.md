# rsille Playground

English · [中文](README_cn.md)

[![rsille homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=en)
[![download](https://img.shields.io/badge/download-Linux%20%7C%20macOS%20%7C%20Windows-blue.svg)](https://rsille.vercel.app/download?lang=en)

**Interactive terminal graphics in one playground binary.**

Run **`rsille`** with no arguments to open the live **30 FPS interactive showcase launcher** and jump into a featured mode with a single keystroke — or launch any experience directly by name.

[![Neovim editing rsille’s Rust source with the whale and its feeding menu over the editor](../../imgs/deepseek-pet-neovim.png)](https://rsille.vercel.app/?lang=en#overlay)

> ▶ **[Watch the 72-second real-terminal demo on rsille.vercel.app](https://rsille.vercel.app/?lang=en#overlay)**

## Included experiences

| Command | What happens in your terminal | Works in |
| --- | --- | --- |
| [`rsille pet`](deepseek-pet/README.md) | A whale that swims over your shell, reacts to commands, and lets you feed it. | kitty, Ghostty, iTerm2, Rio, WezTerm, foot, Windows Terminal 1.22+ |
| `rsille watch <source>` | Play a local video or YouTube link over your shell or Neovim. | kitty, Ghostty, iTerm2, Rio, WezTerm (on macOS or Linux) |
| `rsille voxel` *(alias `craft`)* | First-person 3D voxel sandbox: explore hills, lakes, and cabins; mine, build, fly, and toggle day/night. | Any True Color terminal |
| `rsille desk` *(alias `lumen`)* | Desktop-style TUI workspace with draggable/resizable floating windows, Dock, live 3D canvas, visual effects, command palette (`Ctrl+K`), and themes. | Any True Color terminal |
| `rsille clockwork` | Watch 132 brass, steel, and porcelain parts assemble into a walker, ornithopter, and mechanical flower; trigger magnetic scatter or drag to orbit. | Any True Color terminal |
| `rsille spark` | Freshly typed letters cool from warm white through gold to red. Backspace curls into an amber vortex and forward Delete throws rose shards. Long jumps can open twin portals. Tab can flip new letters into place or print them in magenta and cyan. Enable the original typing sparks (`fountain`), rapid typing arcs (`relay`) and completion zipper (`zipper`) in `rsille spark config`. Exit with `Ctrl+]`. | macOS or Linux, bash/fish/zsh, terminal with Braille glyphs |
| `rsille hud` | Practical draggable HUD over your live shell: folder tree with one-click `cd here`, live command timer & exit badge, task checklist, and quick macros (`Ctrl+]` to exit). | Any terminal |
| [`rsille draw`](function-plotter/README.md) | Inline 2D/3D math plotter REPL for Cartesian, polar, and parametric curves, rotating 3D surfaces, and `:grid` multi-panel layouts *(alias for `function-plotter`)*. | kitty, Ghostty, iTerm2, Rio, WezTerm, foot, Windows Terminal 1.22+ |
| [`rsille jellyfish`](jellyfish/README.md) | Bioluminescent deep-sea jellyfish aquarium drifting smoothly inside your terminal. | Any True Color terminal |
| `rsille doctor` | Inspect your terminal's graphics support and compare Braille, Half-Block, Quadrant, and native pixel rendering live side-by-side (`--plain` for text output). | Any terminal |

Use `rsille spark config` to browse and preview effects by action. Move with ↑ / ↓ or page through the list with PgUp / PgDn, toggle the selected effect with Space, or press `r` to restore its default. Enter saves and Esc discards your edits. The next Spark session plays only enabled effects that fit the action. `portals`, `lightcycle`, and `comic-panels` support wrapped-line jumps.

Four optional effects are available in the picker. `grapple` casts a hook on same-row jumps, and `inkbrush` sweeps across a Tab completion. `etching` dissolves the changed part of a history entry into monochrome dots while its common prefix stays still. Enable both `gravity-well` (Cut word) and `gravity-return` (Yank) to see letters spiral inward on Ctrl+W and fly back on Ctrl+Y.

These effects also have live previews in the picker and are off by default.

| Effect | Action and animation |
| --- | --- |
| `rollup` / `unroll` | Ctrl+W rolls a ball from the end of the word, picking up its letters. Enable the matching Ctrl+Y effect to roll them back into place. |
| `terrain-scan` | Tab sweeps a cyan scanner over the completed text and plants amber markers at newly added path separators. |
| `hard-cut` | Up/Down reveals the next history entry through cobalt lettering and two opposing bands. Switching direction reverses the cut. |
| `lightcycle` | Home/End or a word jump sends a bright dot around two right angles. Its cyan wall recedes from the starting point, including on wrapped lines. |
| `scope` | Type consecutive characters to trace a green waveform. The peak spacing follows your keystroke timing and the trace settles when you pause. |
| `hard-drop` | Tab drops staggered blocks into outlined landing slots and reveals the added characters. |
| `chomp` | Backspace bites once. Holding the key walks one chomping mouth back along the text. |
| `seismic` | Space after four or more consecutive non-whitespace characters pulls points inward, pauses, then sends an icy shockwave across the line. |
| `cube-turn` | Ctrl+T rotates the transposed characters past a bright edge onto their new face. |
| `dither-drift` | Up/Down sweeps a moving dither across the changed history text in opposite directions using the terminal foreground. |
| `comic-panels` | On a wrapped-line jump, speed lines mark the departure and a diagonal gutter and star mark the landing. |

Space ripples are off by default. To enable them, select `ripples` in the Space group. The picker saves only your overrides to `$XDG_CONFIG_HOME/rsille/spark.toml` (default `~/.config/rsille/spark.toml`). You can also edit the file directly.

```toml
[effects]
shadow = false
ripples = true
```

New effects use their defaults when you upgrade. Older versions ignore unknown effect names and preserve their entries when saving. If Spark cannot read or parse the config, it reports the error and starts with defaults. Run `rsille spark config` to see the file path and correct the error before editing your settings.

Try these edits at the `rsille spark` prompt with your shell's usual key bindings.

| Action | Effect |
| --- | --- |
| Type several characters quickly | The newest letter glows warm white. A short trail of older letters cools to amber and red, then returns to its shell colors. |
| Move one character with ← / → or `Ctrl+B` / `Ctrl+F` | An ice-blue chevron points in the direction of travel. |
| Recall history with ↑ / ↓ or `Ctrl+P` / `Ctrl+N` | A tape tracking band sweeps up or down with the key and rolls through repeated recalls (`tape-seek`). Colored page edges can also appear (`pages`). |
| Jump with `Ctrl+A` / `Ctrl+E`, Home / End, or a word movement | A white spark enters a violet portal on the starting cursor row and emerges from a mint portal on the destination row. Each ring extends one row above and below its center. Portals are the default for wrapped-line jumps. Same-row jumps can also show the comet or block shadow. |
| Cut a word with `Ctrl+W`, then yank it back with `Ctrl+Y` | A white slash splits a red impression of the word (`slash`). On yank the halves join again (`rejoin`). The crocodile effects are also available for these actions. |
| Complete a path or argument with Tab | The added text snaps into register in magenta and cyan (`overprint`) or flips into place from left to right (`flipboard`). |
| Press `Ctrl+T` at the end of a line to swap two distinct characters | Rose and amber sparks trade places along opposite arcs. |

In foot and Windows Terminal 1.22+, the pet hides when you open a fullscreen app such as Neovim and reappears at the shell prompt.

**Using another terminal?** Run `rsille doctor` in your session to check graphics support. Video playback and pets over Neovim require the Kitty graphics protocol. In WezTerm, make sure `enable_kitty_graphics` is turned on. At the shell prompt, `pet` and `draw` also work with Sixel.

## Installation

### Download a binary (no Rust or Cargo required)

Download the prebuilt executable for your platform from the **[rsille Download Page](https://rsille.vercel.app/download?lang=en)** (SHA-256 verified CDN mirror), or grab it from [GitHub Releases](https://github.com/nidhoggfgg/rsille/releases?q=rsille-playground):

| OS | Architecture | Download file |
| --- | --- | --- |
| Linux (including WSL) | Intel / AMD 64-bit | `rsille-linux-x64` |
| Linux (including WSL) | ARM64 | `rsille-linux-arm64` |
| macOS | Apple Silicon | `rsille-macos-apple-silicon` |
| macOS | Intel | `rsille-macos-intel` |
| Windows | Intel / AMD 64-bit | `rsille.exe` |

**Linux / macOS**: check your architecture with `uname -m`, then run in your download directory (example uses macOS Apple Silicon):

```sh
mv rsille-macos-apple-silicon rsille
chmod +x rsille
./rsille        # Open the 8-in-1 interactive launcher
./rsille pet    # Or launch the live shell whale pet directly
```

*(On macOS, if Gatekeeper blocks the unsigned binary, run `xattr -d com.apple.quarantine ./rsille` first.)*

To run `rsille` from any directory:

```sh
mkdir -p "$HOME/.local/bin"
install -m 755 rsille "$HOME/.local/bin/rsille"
```

If `~/.local/bin` is not yet in `PATH`, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile and open a new terminal.

**Windows**: open PowerShell in **Windows Terminal 1.22+** (built-in Sixel support) and run:

```powershell
.\rsille.exe                                  # Open the 8-in-1 interactive launcher
.\rsille.exe pet -- powershell.exe -NoLogo    # Launch the whale pet over PowerShell
```

### Install with Cargo

```sh
cargo install rsille-playground --locked
rsille
```

### Run from source

From the repository root:

```sh
cargo run -p rsille-playground
cargo run -p rsille-playground -- pet
cargo run -p rsille-playground -- draw
```

To install directly from the current workspace, run `cargo install --path packages/rsille-playground`.

## Watch a video over your shell

Install a Lua-enabled `mpv` on PATH. YouTube also needs `yt-dlp`. On macOS, use `brew install mpv yt-dlp`.

```sh
rsille watch "./my tutorial.mp4"
rsille watch 'https://www.youtube.com/watch?v=jNQXAC9IVRw'
```

Watch opens an interactive shell in the current directory. The video sits in the upper right while you type commands or edit in Neovim. Left-click the picture to pause or resume, and right-click to rewind ten seconds. When playback ends, the picture disappears and your shell stays open. Type `exit` or press `Ctrl+]` to leave the session.

Click the timeline to seek, or drag to preview a time and release to jump there. Scrubbing a paused video keeps it paused. The timeline supports seekable videos with a known duration.

Click `+` or `−` below the picture to switch between five sizes from 160×90 to 960×540. Playback starts at 320×180. You can zoom in while paused to read a frame. Click **▴** to fold the picture into one row while audio continues, then click **▸ Watch** to restore the previous size.

[← Back to rsille Project README](../../README.md)
