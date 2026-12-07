# rsille spark

Spark adds animations to typing, cursor movement, and completion in your shell.

[Installation guide](../README.md#installation) · [Configure](#configure-effects) · [Troubleshooting](#upgrades-and-troubleshooting) · [中文](README_cn.md)

## Try Spark with one command

Paste this into a bash, fish, or zsh terminal on macOS or Linux.

```sh
curl -fsSL https://rsille.vercel.app/spark.sh | sh
```

The launcher downloads and verifies the executable for your machine. Type a few letters, then press Backspace to see the effects. Press `Ctrl+]` to return to your shell and let the launcher remove the temporary download.

## Animated previews by shell action

### Type

| Effect | Preview |
| --- | --- |
| `scope` · On by default<br>Green peaks follow the timing of consecutive keystrokes and settle when you pause. | ![scope animation](previews/scope.gif) |
| `ember`<br>Each new letter glows amber as it cools. | ![ember animation](previews/ember.gif) |
| `fountain`<br>Colored jets fan out from the caret as you type. | ![fountain animation](previews/fountain.gif) |
| `relay`<br>A blue pulse connects three or more rapid keystrokes. | ![relay animation](previews/relay.gif) |

### Move one character with ← / →

| Effect | Preview |
| --- | --- |
| `chevron` · On by default<br>A small arrow follows the caret one step at a time. | ![chevron animation](previews/chevron.gif) |

### Jump with Home / End or by word

| Effect | Preview |
| --- | --- |
| `comet` · On by default<br>A bright comet arcs between two positions on the same row. | ![comet animation](previews/comet.gif) |
| `shadow` · On by default<br>A dark trail follows a same-row jump and dissolves over the text. | ![shadow animation](previews/shadow.gif) |
| `grapple` · On by default<br>A hook shoots across the row to the new caret position. | ![grapple animation](previews/grapple.gif) |
| `portals`<br>A violet portal opens at departure and a green one at arrival. Works across wrapped lines. | ![portals animation](previews/portals.gif) |
| `lightcycle`<br>A bright dot turns two right angles and leaves a receding cyan wall. Works across wrapped lines. | ![lightcycle animation](previews/lightcycle.gif) |
| `comic-panels`<br>On a wrapped-line jump, speed lines mark departure and a diagonal gutter and star mark arrival. | ![comic-panels animation](previews/comic-panels.gif) |

### Complete with Tab

| Effect | Preview |
| --- | --- |
| `overprint` · On by default<br>Magenta and cyan impressions line up over the added letters. | ![overprint animation](previews/overprint.gif) |
| `hard-drop` · On by default<br>Staggered blocks drop into outlined slots to reveal the completion. | ![hard-drop animation](previews/hard-drop.gif) |
| `flipboard`<br>Split flaps flip in sequence to reveal the completed text. | ![flipboard animation](previews/flipboard.gif) |
| `zipper`<br>Two rows of zipper teeth close along the completed text. | ![zipper animation](previews/zipper.gif) |
| `inkbrush`<br>A brushstroke sweeps across the new letters. | ![inkbrush animation](previews/inkbrush.gif) |
| `terrain-scan`<br>A cyan scanner marks each new path separator with an amber post. | ![terrain-scan animation](previews/terrain-scan.gif) |

### Backspace

| Effect | Preview |
| --- | --- |
| `vortex` · On by default<br>Backspace curls an amber vortex around the caret. | ![vortex animation](previews/vortex.gif) |
| `chomp`<br>A yellow mouth bites once, then follows the text left on repeated backspaces. | ![chomp animation](previews/chomp.gif) |

### Forward Delete

| Effect | Preview |
| --- | --- |
| `shatter` · On by default<br>Rose-colored shards scatter from the deleted character. | ![shatter animation](previews/shatter.gif) |

### Cut a word with Ctrl+W

| Effect | Preview |
| --- | --- |
| `slash` · On by default<br>A diagonal blade shears the cut letters into red halves. Pair with rejoin to reverse it. | ![slash animation](previews/slash.gif) |
| `swallow`<br>A crocodile swallows the cut word. Pair with release to bring it back. | ![swallow animation](previews/swallow.gif) |
| `gravity-well`<br>The cut letters spiral inward. Pair with gravity-return to send them back. | ![gravity-well animation](previews/gravity-well.gif) |
| `rollup`<br>A ball rolls backward from the end of the word, picking up letters. Pair with unroll to roll them back. | ![rollup animation](previews/rollup.gif) |

### Yank with Ctrl+Y or paste from the clipboard

These effects also play when the shell inserts text for Ctrl+V or the terminal sends a bracketed paste, for example with Cmd+V or Ctrl+Shift+V.

| Effect | Preview |
| --- | --- |
| `rejoin` · On by default<br>The red halves of each letter slide back together. | ![rejoin animation](previews/rejoin.gif) |
| `release`<br>The crocodile releases the letters back onto the line. | ![release animation](previews/release.gif) |
| `gravity-return`<br>Letters spiral outward and land in their original positions. | ![gravity-return animation](previews/gravity-return.gif) |
| `unroll`<br>A ball rolls the other way, laying letters back down. | ![unroll animation](previews/unroll.gif) |

### Type a space

| Effect | Preview |
| --- | --- |
| `ripples` · On by default<br>Two rings ripple outward from the space. | ![ripples animation](previews/ripples.gif) |
| `seismic`<br>Type a space after at least four non-whitespace characters. Points gather, pause, then burst into an icy shockwave. | ![seismic animation](previews/seismic.gif) |

### Recall history with ↑ / ↓

| Effect | Preview |
| --- | --- |
| `tape-seek` · On by default<br>A tracking band sweeps across the command as if seeking through a videotape. | ![tape-seek animation](previews/tape-seek.gif) |
| `etching` · On by default<br>The common prefix stays still while monochrome dots reveal the changed text. | ![etching animation](previews/etching.gif) |
| `hard-cut` · On by default<br>Cobalt letters and opposing bands cut to the next command. The cut reverses with the history direction. | ![hard-cut animation](previews/hard-cut.gif) |
| `pages`<br>Three colored page edges curl upward in succession. | ![pages animation](previews/pages.gif) |
| `dither-drift`<br>A foreground-colored dither sweeps across the changed text in the direction of history travel. | ![dither-drift animation](previews/dither-drift.gif) |

### Transpose characters with Ctrl+T

| Effect | Preview |
| --- | --- |
| `cube-turn` · On by default<br>The two letters rotate past a bright edge and land in swapped positions. | ![cube-turn animation](previews/cube-turn.gif) |
| `crossing`<br>Two sparks trade places along opposite arcs. | ![crossing animation](previews/crossing.gif) |

## Run Spark

Spark runs with bash, fish, or zsh on macOS and Linux.

Once installed, start Spark in your terminal:

```sh
rsille spark
```

Type `echo spark` to see the green waveform, then press Backspace for an amber vortex. Press `Ctrl+]` to exit the Spark session.

## Configure effects

Open the effect picker in your terminal:

```sh
rsille spark config
```

Use ↑ / ↓ to select an effect and see its animation. PgUp / PgDn move through the list a page at a time. Space toggles the selected effect and `r` restores its default. Enter saves your changes for the next Spark session. Esc discards them.

Press `+` or `-` to adjust the number of rows below the shell input (default 0). For example, 3 rows give `fountain` room to spray downward at the bottom of the screen. Commands and fullscreen programs still use the full terminal height.

Press `c` to toggle whether animations may temporarily cover existing terminal output and restore it afterward (on by default). Turn it off if you prefer effects to skip or tint existing output so reading stays uninterrupted.

The picker saves your overrides to `$XDG_CONFIG_HOME/rsille/spark.toml` (default `~/.config/rsille/spark.toml`). You can also edit the file directly:

```toml
bottom_margin = 3
cover_output = false

[effects]
shadow = false
ripples = false
```

The exact keys depend on your shell bindings.

## Upgrades and troubleshooting

New effects use their defaults when you upgrade. Older versions ignore unknown effect names and preserve their entries when saving. If Spark cannot read or parse the config, it reports the error and starts with defaults. Run `rsille spark config` to see the file path and correct the error before editing your settings.

[← Back to the playground](../README.md)
