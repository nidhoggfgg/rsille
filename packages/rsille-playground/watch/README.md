# Watch a video over your shell

English · [中文](README_cn.md)

On macOS or Linux, use a terminal with Kitty graphics support such as kitty, Ghostty, iTerm2, Rio, or WezTerm. In WezTerm, enable `enable_kitty_graphics`.

Install a Lua-enabled `mpv` on PATH. YouTube also needs `yt-dlp`. On macOS, use `brew install mpv yt-dlp`.

```sh
rsille watch "./my tutorial.mp4"
rsille watch 'https://www.youtube.com/watch?v=jNQXAC9IVRw'
```

Watch opens an interactive shell in the current directory. The video sits in the upper right while you type commands or edit in Neovim. Left-click the picture to pause or resume, and right-click to rewind ten seconds. When playback ends, the picture disappears and your shell stays open. Type `exit` or press `Ctrl+]` to leave the session.

Click the timeline to seek, or drag to preview a time and release to jump there. Scrubbing a paused video keeps it paused. The timeline supports seekable videos with a known duration.

Click `+` or `−` below the picture to switch between five sizes from 160×90 to 960×540. Playback starts at 320×180. You can zoom in while paused to read a frame. Click **▴** to fold the picture into one row while audio continues, then click **▸ Watch** to restore the previous size.

[← Back to the playground](../README.md)
