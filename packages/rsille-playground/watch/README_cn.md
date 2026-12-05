# 在 shell 上看视频

[English](README.md) · 中文

在 macOS 或 Linux 上使用支持 Kitty 图形协议的终端，如 kitty、Ghostty、iTerm2、Rio 或 WezTerm。WezTerm 需要启用 `enable_kitty_graphics`。

请安装带 Lua 支持的 `mpv` 并确保它在 PATH 中。播放 YouTube 还需要 `yt-dlp`。在 macOS 上可运行 `brew install mpv yt-dlp`。

```sh
rsille watch "./我的教程.mp4"
rsille watch 'https://www.youtube.com/watch?v=jNQXAC9IVRw'
```

命令在当前目录启动交互式 shell。视频显示在右上角，键盘仍可用来敲命令和操作编辑器。左键点击画面可暂停或继续，右键点击回退 10 秒。播完后小窗自动收起，shell 继续运行。输入 `exit` 或按 `Ctrl+]` 结束会话。

点击进度条可以跳到对应位置，也可以按住拖动，预览目标时间后松手定位。暂停时拖动会保持暂停。进度条适用于有已知时长、可跳转的视频。

点击画面下方的 `+` 或 `−` 可切换五档大小，从 160×90 到 960×540。默认是 320×180。暂停时也可以放大看细节。点击 **▴** 折叠成一行，声音继续播放；点击 **▸ Watch** 恢复之前的大小。

[← 返回 Playground 总览](../README_cn.md)
