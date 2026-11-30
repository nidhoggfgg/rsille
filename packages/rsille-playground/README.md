# rsille Playground

English · [中文](README_cn.md)

Run `rsille` directly in an interactive terminal to open the inline showcase launcher (live 30 FPS previews, automatic terminal graphics protocol probing, and one-key launch into any experience). In a non-TTY or piped environment, it prints `--help`. You can also jump straight into any mode via its subcommand.

| Command | Experience | Terminal requirement |
| --- | --- | --- |
| `rsille voxel` (alias `craft`) | First-person 3D voxel sandbox: explore terrain, cabins, and lakes; mine, build, fly, and toggle day/night. | Any True Color terminal |
| `rsille clockwork` | 132 mechanical parts disassemble and reassemble into a walker, ornithopter, and mechanical flower, with magnetic scatter, exploded view, and drag-to-orbit camera. | Any True Color terminal |
| `rsille desk` (alias `lumen`) | Desktop-style TUI workspace with draggable/resizable floating windows, Dock, live curves, visual effects, command palette, and multiple themes. | Any True Color terminal |
| `rsille hud` | Practical HUD floating over your live shell: draggable directory tree (with one-click `cd here`), command duration/status badge, task checklist, and quick macros. | Any terminal (PTY / ConPTY) |
| [`rsille pet`](deepseek-pet/README.md) | DeepSeek whale pet floating over your live shell (or programs such as `vim`), reacting to commands and mouse interaction. | Kitty / Sixel |
| [`rsille draw`](function-plotter/README.md) | Inline 2D/3D function plotting REPL supporting polar curves, parametric curves, rotating 3D surfaces, and `:grid` multi-panel layouts. `draw` is an alias for `function-plotter`. | Kitty / Sixel |
| [`rsille jellyfish`](jellyfish/README.md) | Bioluminescent deep-sea jellyfish aquarium rendered smoothly inline with Unicode half-block characters. | Any True Color terminal |
| `rsille doctor` | Probes terminal Kitty / Sixel / cell pixel capabilities and compares Braille, HalfBlock, Quadrant, and native pixel rendering side-by-side (`--plain` for plain-text output). | Any terminal |

*The former `ai-babies` demo has moved to the standalone repository example [`examples/ai-babies`](../../examples/ai-babies/README.md) to keep the Playground distribution lightweight.*

## Installation

### Download a binary (no Rust or Cargo required)

Download the prebuilt executable for your platform directly from the **[rsille Download Page](https://rsille.vercel.app/download)** (all files are mirrored with SHA-256 verification), or open the latest `rsille-playground-v…` release on the [Playground Releases page](https://github.com/nidhoggfgg/rsille/releases?q=rsille-playground-v) and download the matching file under **Assets**. Prebuilt executables are provided for versions after `0.1.2`.

| OS | Architecture | Download file |
| --- | --- | --- |
| Linux (including WSL) | Intel / AMD 64-bit | `rsille-linux-x64` |
| Linux (including WSL) | ARM64 | `rsille-linux-arm64` |
| macOS | Apple Silicon | `rsille-macos-apple-silicon` |
| macOS | Intel | `rsille-macos-intel` |
| Windows | Intel / AMD 64-bit | `rsille.exe` |

**Linux / macOS**: run `uname -m` to check your CPU architecture, then run the following commands in your download directory. The first line uses Linux x64 as an example; substitute the filename from the table above for other platforms.

```sh
mv rsille-linux-x64 rsille
chmod +x rsille
./rsille --help
```

To run `rsille` from any directory, install it into your local binary directory:

```sh
mkdir -p "$HOME/.local/bin"
install -m 755 rsille "$HOME/.local/bin/rsille"
```

If that directory is not yet in `PATH`, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile and open a new terminal.

**Windows**: open PowerShell in the download directory and run `.\rsille.exe --help`. To run it from any directory, add the folder containing `rsille.exe` to your user `Path` and reopen the terminal. In Windows Terminal 1.22 or later, run `.\rsille.exe pet` to start the terminal pet.

### Install with Cargo

```sh
cargo install rsille-playground --locked
rsille --help
```

## Run from source

Run the following commands from the repository root:

```sh
cargo run -p rsille-playground
cargo run -p rsille-playground -- draw
cargo run -p rsille-playground -- pet --help
```

To install directly from the current workspace, run `cargo install --path packages/rsille-playground`.

## Releasing

`rsille-playground` is released independently. First verify that the `rsille` version it depends on is already published to crates.io, merge the package version bump and `releases/rsille-playground/<version>.md` into `main`, then tag that commit as `rsille-playground-v<version>` and push the tag. The release workflow builds executables for all platforms from the published crate, verifies `rsille --help` and `rsille draw --headless`, and attaches the binaries, license file, and `SHA256SUMS-rsille-playground` checksum manifest to the GitHub Release for that tag.

### Vercel homepage and download page

Import this repository into Vercel with the repository root as the project root directory and `main` as the production branch. `vercel.json` is configured for a zero-framework static build. Once deployed, `/` serves the bilingual `rsille` project homepage (with download links) and `/download` serves the direct Playground download page. Either URL can be placed in the repository's Website field or shared with users.

Create a deploy hook for `main` under **Settings → Git → Deploy Hooks** in the Vercel project, and store the full URL in the GitHub repository's Actions secret `PLAYGROUND_VERCEL_DEPLOY_HOOK`. After each stable Playground release completes, GitHub Actions triggers a rebuild. Configuring a read-only `GITHUB_TOKEN` environment variable in Vercel is also recommended to avoid anonymous GitHub API rate limits.

During the build, Vercel fetches the five executables and license from the latest stable Playground GitHub Release, verifies them against that release's SHA-256 manifest, and writes them into the static site so users download directly from Vercel. Before the first binary-bearing release exists, the page shows release status; any download or checksum failure aborts the build.

To preview locally from the repository root, run `node web/build.mjs` (Node.js 22 or newer; pass `--offline` for offline style debugging), then run `python3 -m http.server --directory target/site` and open `http://localhost:8000/` and `http://localhost:8000/download/`.

[Project README](../../README.md)
