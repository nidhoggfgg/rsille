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
| [`rsille pet`](deepseek-pet/README.md) | A whale that swims over your shell, reacts to commands, and lets you feed it. | Try kitty or Ghostty for Neovim. In Windows Terminal 1.22+, the pet reappears when you return to the shell. |
| `rsille watch <source>` | Play a local video or YouTube link over your shell or Neovim. | macOS / Linux, a Kitty graphics terminal, and external mpv |
| `rsille voxel` *(alias `craft`)* | First-person 3D voxel sandbox: explore hills, lakes, and cabins; mine, build, fly, and toggle day/night. | Any True Color terminal |
| `rsille desk` *(alias `lumen`)* | Desktop-style TUI workspace with draggable/resizable floating windows, Dock, live 3D canvas, visual effects, command palette (`Ctrl+K`), and themes. | Any True Color terminal |
| `rsille clockwork` | Watch 132 brass, steel, and porcelain parts assemble into a walker, ornithopter, and mechanical flower; trigger magnetic scatter or drag to orbit. | Any True Color terminal |
| `rsille hud` | Practical draggable HUD over your live shell: folder tree with one-click `cd here`, live command timer & exit badge, task checklist, and quick macros (`Ctrl+]` to exit). | Any terminal |
| [`rsille draw`](function-plotter/README.md) | Inline 2D/3D math plotter REPL for Cartesian, polar, and parametric curves, rotating 3D surfaces, and `:grid` multi-panel layouts *(alias for `function-plotter`)*. | kitty, Ghostty, WezTerm, iTerm2, foot, or Windows Terminal 1.22+ |
| [`rsille jellyfish`](jellyfish/README.md) | Bioluminescent deep-sea jellyfish aquarium drifting smoothly inside your terminal. | Any True Color terminal |
| `rsille doctor` | Inspect your terminal's graphics support and compare Braille, Half-Block, Quadrant, and native pixel rendering live side-by-side (`--plain` for text output). | Any terminal |

## Watch a video over your shell

`rsille watch` requires the Kitty graphics protocol. Use a terminal such as kitty or Ghostty. Terminals that support only Sixel cannot run `watch`.

Install a Lua-enabled `mpv` on PATH. YouTube also needs `yt-dlp`. On macOS, use `brew install mpv yt-dlp`.

```sh
rsille watch "./my tutorial.mp4"
rsille watch 'https://www.youtube.com/watch?v=jNQXAC9IVRw'
```

Watch opens an interactive shell in the current directory. The video sits in the upper right while you type commands or edit in Neovim. Left-click the picture to pause or resume, and right-click to rewind ten seconds. When playback ends, the picture disappears and your shell stays open. Type `exit` or press `Ctrl+]` to leave the session.

Click the timeline to seek, or drag to preview a time and release to jump there. Scrubbing a paused video keeps it paused. The timeline supports seekable videos with a known duration.

Click `+` or `−` below the picture to switch between five sizes from 160×90 to 960×540. Playback starts at 320×180. You can zoom in while paused to read a frame. Click **▴** to fold the picture into one row while audio continues, then click **▸ Watch** to restore the previous size.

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

*(On macOS, if Gatekeeper blocks the unsigned binary, run `xattr -d com.apple.quarantine ./rsille` first. For `rsille pet` and `rsille draw`, Kitty, Ghostty, WezTerm, or iTerm2 are recommended.)*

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

<details>
<summary>Maintainer notes: Releasing &amp; Vercel site deployment</summary>

`rsille-playground` is released independently. First verify that the `rsille` version it depends on is already published to crates.io, merge the package version bump and `releases/rsille-playground/<version>.md` into `main`, then tag that commit as `rsille-playground-v<version>` and push the tag. The release workflow builds executables for all platforms from the published crate, verifies `rsille --help` and `rsille draw --headless`, and attaches the binaries, license file, and `SHA256SUMS-rsille-playground` checksum manifest to the GitHub Release for that tag.

**Vercel homepage & download page**: Import this repository into Vercel with the repository root as the project root directory and `main` as the production branch (`vercel.json` configures the zero-framework static build). Once deployed, `/` serves the bilingual homepage and `/download` serves the direct Playground download page.

Create a deploy hook for `main` under **Settings → Git → Deploy Hooks** in Vercel and store it in GitHub Actions secret `PLAYGROUND_VERCEL_DEPLOY_HOOK`. Enabling **Git LFS** in Vercel project settings (and configuring a read-only `GITHUB_TOKEN`) is recommended; `web/build.mjs` also verifies and resolves any Git LFS media pointers automatically during non-offline builds.

To preview locally from the repository root, run `node web/build.mjs --offline` (Node.js 22+), then `python3 -m http.server --directory target/site` and open `http://localhost:8000/` and `http://localhost:8000/download/`.

</details>

[← Back to rsille Project README](../../README.md)
