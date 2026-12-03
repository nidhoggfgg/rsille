# DeepSeek Terminal Pet

English · [中文](README_cn.md)

In an interactive terminal with Kitty or Sixel graphics support, run:

```sh
rsille pet
```

By default, the session clears the visible primary screen, moves the cursor to the top-left corner, and launches an interactive shell — `$SHELL -i` on Unix (falling back to `/bin/sh`) or `%COMSPEC%` on Windows (typically `cmd.exe`). The little whale swims across the entire window, overlaid directly on top of your shell output. When you exit, the session output remains on the primary screen. Command echo, tab completion, and prompt redraws do not pause animation: shell output and pet redraws are committed together, and when the terminal supports synchronized updates, intermediate erasures are never shown on their own. If an incomplete escape sequence arrives, the pet waits for a safe boundary before redrawing. Press **Ctrl+]** at any time to close the entire pet session and return to your original terminal, even while a foreground program is running; `Ctrl+C` still goes to the foreground program. You can also type `exit` in the shell. No background daemon is installed, and nothing injects input into your parent shell.

In Windows Terminal 1.22 and later, graphics negotiation detects Sixel automatically. To run PowerShell beneath the pet, execute `rsille pet -- powershell.exe -NoLogo`.

You can also pass a program and its arguments directly after `--`. For example, editing a file with the Kitty backend:

```sh
rsille pet -- vim README.md
```

Kitty is negotiated automatically by default, or can be requested explicitly with `--backend kitty`. When launching a command directly, arguments are forwarded verbatim and the child's exit code is returned to the caller. Launching Vim directly and opening Vim from inside the pet shell share the same `--features` configuration. With `mouse` enabled, left-clicking the whale makes it wave a fin and holding drags it around; right-clicking opens an interaction menu to feed dried fish, blow bubbles, or let it take a nap. Clicking document text outside the menu closes the menu and forwards the click to Vim. Drag-selection that starts on text continues even if the pointer crosses the whale, and scroll-wheel events follow Vim's mouse settings. Omitting `mouse` hands all mouse events to the foreground application.

The Kitty backend renders the whale, dried fish, menu, and speech bubble as independent images. When a plugin uploads images in chunks, the pet waits for the upload to finish before redrawing. Sixel sessions hide the pet while a child program uses the alternate screen and restore it upon returning to the primary screen.

In **bash, fish, or zsh**, the whale recognizes simple commands as you type them. Built-in dialogue, hints, and menus automatically follow your terminal or OS locale (English or Chinese, falling back to English; override with `--lang en` or `--lang zh`). Try typing `git`: as soon as you finish `t`, the whale may ask about checking your repository (e.g. *"Checking on the repo?"* in English or *"要看看仓库吗？"* in Chinese). Keep typing ` push`, and it switches to a remote-related remark; adding ` origin main` won't interrupt you again. `cargo`, `go`, `npm`, `pnpm`, `yarn`, and `pip` have similar opening remarks. For example, typing `cargo test` prompts a remark about your project followed by cheering on your tests; pressing Enter makes it wait with you, waving a fin if tests pass or getting startled if they fail. bash and fish preview commands as you type at a fresh prompt; navigating history with arrow keys, tab-completing, or pasting text containing terminal control sequences confirms the command upon execution. zsh can also preview those edits whenever its line editor redraws. Continuing to add arguments to the same command category only triggers one prompt. The speech bubble moves along with the whale. Each line stays up for at least 1.5 seconds — if you finish typing a subcommand, press Enter, and it completes within that window, the next bubble jumps straight to the execution result. When no new message arrives, the bubble disappears after about three seconds. If the terminal is too narrow, the pet performs gestures without speech bubbles.

Try `ls -la`, `pwd`, `cd`, `rg`, `find`, `cat`, `mkdir`, `cp`, or `mv`. The whale also recognizes common Git operations (`git diff`, `git commit`, `git pull`), build and test commands (`cargo build`, `make`, `go test`, `pytest`), and dependency installers such as `npm install`. Each command group has three candidate lines apiece for editing, running, and completion, plus responses for failure and interruption. Lines are chosen at random while avoiding repeating the previous line from the same pool.

In bash, fish, or zsh, if `l` is undefined and you press Enter, the whale pauses in place with a question mark floating overhead and a puzzled bubble. This reacts to exit code `127` from simple commands, so it works regardless of your shell's locale — and also triggers if a program exits with status `127` itself.

Command lines and exit results are delivered to the pet over a local channel by [rsille-overlay](../../rsille-overlay/README.md)'s shell hooks. bash reads command lines from history, so commands skipped by settings such as `HISTCONTROL=ignorespace` do not trigger command replies. Pipelines, compound commands, and other shells fall back to ordinary typing reactions. If your login shell is fish, run `rsille pet` directly. To specify fish explicitly for a session, run:

```fish
env SHELL=(command -s fish) rsille pet
```

## Combining pet features

Use `--features` with a comma-separated list (in any order) to choose which behaviors are enabled for a session:

```sh
rsille pet --features speech,mouse
```

This combination starts the whale in the bottom-right corner and leaves it wherever you drag it. In bash, fish, or zsh it responds to commands with speech bubbles, and clicking its body makes it wave a fin. To let it chase the cursor as well, add `roam` to the list.

| Feature | Behavior |
| --- | --- |
| `roam` | Swims autonomously and moves to chase the pointer or forage. When omitted, the whale stays in place, starting in the bottom-right corner. |
| `mouse` | Left-click to pet or drag the whale; right-click to open the interaction menu and feed treats. Alone, the whale stays where dropped; combined with `roam`, it keeps swimming and chasing treats and the pointer. |
| `speech` | Replies to command editing, execution, and results with speech bubbles in bash, fish, or zsh. |
| `command-reactions` | Reacts to shell commands with gestures (such as waving a fin on success) in bash, fish, or zsh. Can be combined with `speech`. |
| `typing` | Occasionally glances up while you type. |
| `bell` | Startles when the terminal bell rings. |
| `forage` | Bites reachable command output or nibbles the end of the input line. With `roam`, the whale can swim to its food. |

For just the idle animation in the bottom-right corner, pass an empty list: `rsille pet --features`. To let it swim around and react with gestures while staying quiet, use `rsille pet --features roam,command-reactions`.

Omitting `--features` enables all behaviors by default. To enable only mouse interaction over Vim, run `rsille pet --features mouse -- vim`. `--alt-screen` independently selects which screen buffer the session uses. Shell text covered by the whale and bubbles is restored by default across all feature combinations.

## Custom command replies

Kitty menus and speech bubbles use a built-in bitmap font (Unifont). Characters missing from the font or unsupported combining marks render as replacement glyphs.

Built-in rules are bundled with the binary in [assets/commands_en.yaml](assets/commands_en.yaml) (English) and [assets/commands.yaml](assets/commands.yaml) (Chinese), selected automatically from your locale (or `--lang en|zh`). To add your own replies on top of the active language's built-in rules, save a file such as `my-commands.yaml`:

```yaml
version: 1
groups:
  - commands: ["git status --short", "git status -s"]
    editing: ["Just a quick change list?"]
    running: ["Counting what changed..."]
    done: ["Here is the short list!", "All checked!"]
```

```sh
rsille pet --commands ./my-commands.yaml
```

When running from the repository root with Cargo, pass the subcommand and flags after `--`:

```sh
cargo run -p rsille-playground -- pet --commands ./my-commands.yaml
```

Omitting `--commands` uses the built-in rules. Custom files are loaded once at startup; if a file is invalid, the program reports the file path and reason.

- `commands` lists command patterns that share one set of replies. Matching proceeds word-by-word from the start of the command, preferring the longest complete prefix. For example, `git status -s src` uses the short-list replies above while `git status src` still uses the built-in repository replies. Arguments match in written order, so equivalent spellings can be listed separately.
- Patterns are split on single spaces; each token may contain ASCII letters, digits, and `-_./+=:@`. A matching pattern in your custom file overrides the built-in entry, while other aliases in the same built-in group keep their original replies. Within a single file, each pattern may appear at most once across `groups` and once across `families`.
- Each entry in `groups` requires three reply lists: `editing`, `running`, and `done`. Each list needs at least one non-empty line without control characters; when multiple lines are given, the pet avoids repeating the last selected line.
- Optional `families` entries provide opening lines as soon as a single-word tool name is typed, specifying `commands` (single-word names) and `editing`. Top-level `command_not_found`, `failed`, and `interrupted` lists can replace the default lines for missing commands, ordinary failures, and interruptions respectively.

## Display and interaction

To run on the alternate screen instead of the primary screen, use `rsille pet --alt-screen` (or `cargo run -p rsille-playground -- pet --alt-screen` from source). Leaving the alternate screen restores what was visible before launch.

Animation frames are compiled into the `rsille` binary. The whale normally spans about one-third of the window's pixel height, up to **192×192 pixels**, shrinking automatically in narrow windows. At startup, `rsille` probes the graphics protocol and character-cell pixel size, preferring **Kitty** and automatically using **Sixel** when the terminal advertises only Sixel. You can also select a backend explicitly with `--backend kitty` or `--backend sixel`. Probe failures report an error before launching the shell. Under Kitty, the whale and dried fish use separate transparent image layers so underlying shell text reappears as they move; transparent pixels outside the silhouette are not filled with a background color. During swimming, chasing, and hopping, positions interpolate pixel-by-pixel across cell boundaries at a 30 FPS motion target. Slow swimming completes a gentle bobbing cycle every 1.2 seconds, and dives and hops compute pixel height per frame (tightening arcs in shorter windows). Kitty updates only the image placement when the pose is unchanged; Sixel pads transparent pixels to the left and above the whale to match the current sub-cell offset. Animation redraws are skipped when neither pose nor position changes.

With `forage` enabled, the whale goes for the closest reachable text. It turns into a little blue whale and swims sideways with its mouth open. Columns disappear as the open mouth passes them, leaving a widening bite in the text. A feeding pass lasts about 2.8 seconds. One gulp can take seven rows of command output, spanning 33 terminal cells across the middle. It can eat test results while `cargo test` is still running. Each bite includes whole wide characters. Later output can paint over the bite.

At an interactive zsh, fish, or Bash prompt with shell hooks, the whale can also nibble one to three recently typed, echoed characters immediately left of the cursor on the same row. These are real backspaces, so Enter runs the shortened command. The wide bite stays within the command output. Programs launched directly with `--` can also have their primary-screen output bitten.

At startup, the whale rests quietly in the bottom-right corner. Left undisturbed, each idle period lasts roughly 7–15 seconds — mostly still, with an occasional blink or gentle fin twitch — before going for a slow swim, blowing bubbles, or arcing into a dive and resting again.

Mouse interaction is enabled by default. Moving the pointer near the whale lets you click or drag it comfortably. Moving the pointer farther away occasionally causes it to curl up in place and, half a second later, morph into a plump blue whale that swishes its tail and steers after the pointer. Even if the pointer stops, it keeps swimming until it catches up, morphs back into the whale girl, and hugs the pointer for about a second. Left-clicking its body makes it wave a fin with a pink heart floating overhead. In terminals that support it, hold Shift while dragging to select text.

The first time you pet it, a brief hint appears (*"Right-click me to play"* in English, or *"右键点我，一起玩"* in Chinese). Right-clicking the whale's body while empty-handed opens its interaction menu beside it, and the whale pauses while you choose:

- **Feed dried fish** (*喂小鱼干*): attaches a dried fish treat to your pointer; click anywhere to drop it, or drag and release.
- **Blow bubbles** (*吹泡泡*): puffs its cheeks, raises a bubble wand, and blows a bubble that swells and floats upward.
- **Take a nap** (*让它打个盹*): curls up and naps in place.

Clicking outside the menu simply dismisses it. While holding a treat, right-clicking anywhere puts the treat away first.

Moving the dried fish around makes the whale chase after it; once caught, it lifts the fish to its mouth, gulps it down, holds its breath for a beat, pops upright, and burps (*"嗝"*). With only `mouse` enabled (no `roam`), you can drag the fish directly onto the whale to feed it. Manual feeding requires only `mouse`, and eating a treat also satisfies a pet with `forage` enabled for a while.

To keep every non-mouse behavior while leaving mouse selection entirely to your terminal, run `rsille pet --features roam,speech,command-reactions,typing,bell,forage`. Any foreground program that enables mouse tracking receives mouse events untouched.

Running `printf '\a'` inside a pet session makes the whale jump in surprise at the terminal bell with an exclamation mark flashing beside it. Consecutive bells have a short cooldown before startling it again. This triggers even when your terminal audio is muted.

The pet tracks visible characters and common ANSI styles for the session. When the whale swims away, a speech bubble disappears, or the session exits, covered text is restored row by row. With `mouse` enabled, scroll up to read earlier shell output from this session. Scroll back to the bottom or type to return to the live prompt and the whale. On window resize, the session clears the visible area and homes the cursor so restoration resumes cleanly from fresh output while preserving scrollback history. Images drawn by other programs and terminal-specific styles may not restore completely.

During heavy log output, pass `rsille pet --no-restore` to skip repainting covered text (the whale's path may leave blank cells). With `forage` enabled the pet still tracks the text grid to locate bites. Restoration is also skipped automatically if the window exceeds 262,144 character cells.

## Adding or replacing animations

When creating new actions, use the [DeepSeek whale-girl character reference](assets/reference/deepseek-whale-girl.png) to keep hairstyle, colors, and outfit details consistent — especially the looped hair curl on top and the blue whale motif on the white apron. That full-body image is cropped from the left side of the `ai-babies` trio artwork at original pixels. Compare against an [existing idle frame](assets/animations/idle/01.png) to match character scale and foot placement on the transparent canvas.

[assets/animations/](assets/animations/) stores the pet's PNG frames. Each image uses a **320×320 transparent canvas in 8-bit RGBA**. Align the whale's body consistently across frames of the same clip, facing right for horizontal movement. Visual effects such as hearts when waving or rising bubbles are drawn directly in the frames; the program controls trigger timing, screen position, jump height, and horizontal flipping.

For example, to replace the wave animation with three new frames, place the PNGs in `assets/animations/wave/`, update the `wave` entry in [clips.yaml](assets/animations/clips.yaml), and rebuild:

```yaml
wave:
  - [wave/01.png, 2]
  - [wave/02.png, 1]
  - [wave/03.png, 3]
```

Each entry specifies a path relative to `assets/animations/` and a display duration in 100 ms ticks (so the three frames above display for 200 ms, 100 ms, and 300 ms, ending after 600 ms). Images can be repeated within a clip or reused across clips; `idle` and `swim` loop for the duration of their state.

Updating an existing animation only requires editing the PNGs and manifest. To add a new interaction, give it a lowercase clip name in `clips.yaml` (e.g. `nod`), then wire `animation::NOD` into the trigger logic and `Life::clip` in [behavior.rs](../src/deepseek_pet/pet/behavior.rs). The build script validates every referenced image and duration at compile time.

Feature names are defined in [features.rs](../src/deepseek_pet/features.rs). [session.rs](../src/deepseek_pet/session.rs) wires mouse input, shell command hooks, and output character tracking according to the active feature set. [pet.rs](../src/deepseek_pet/pet.rs) dispatches the same command event to both enabled [behaviors](../src/deepseek_pet/pet/behavior.rs) and [speech bubbles](../src/deepseek_pet/pet/speech.rs), so new command feedback can reuse the existing shell hooks directly.

[Playground](../README.md)
