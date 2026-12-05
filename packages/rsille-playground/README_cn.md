# rsille Playground

[English](README.md) · 中文

[![rsille 主页](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=zh)
[![直接下载](https://img.shields.io/badge/download-Linux%20%7C%20macOS%20%7C%20Windows-blue.svg)](https://rsille.vercel.app/download?lang=zh)

**一个可执行文件里的终端图形实验场。**

直接运行 **`rsille`** 即可打开 **30 FPS 互动展台**，实时预览并用一键进入展台里的玩法；也可以直接通过子命令直达对应体验。

[![在 Neovim 中编辑 rsille 的 Rust 源码，编辑区的鲸鱼旁展开了喂食菜单](../../imgs/deepseek-pet-neovim.png)](https://rsille.vercel.app/?lang=zh#overlay)

> ▶ **[点击前往 rsille.vercel.app 观看 72 秒完整实机演示视频](https://rsille.vercel.app/?lang=zh#overlay)**

## 内置体验

| 命令 | 运行后能玩到什么 | 终端要求 |
| --- | --- | --- |
| [`rsille pet`](deepseek-pet/README_cn.md) | 鲸鱼在 shell 里游动，会回应命令，也可以右键喂食。 | kitty、Ghostty、iTerm2、Rio、WezTerm、foot、Windows Terminal 1.22+ |
| [`rsille watch <来源>`](watch/README_cn.md) | 在 shell 或 Neovim 的右上角看本地视频或 YouTube。 | kitty、Ghostty、iTerm2、Rio、WezTerm（macOS 或 Linux） |
| `rsille voxel` *（别名 `craft`）* | 第一人称 3D 方块沙盒：漫步山丘、湖泊与木屋，挖掘搭建、自由飞行、切换昼夜。 | 任意真彩色终端 |
| `rsille desk` *（别名 `lumen`）* | 桌面式 TUI 工作台：可拖拽缩放浮窗、Dock、实时 3D 画布、流光特效、命令面板（`Ctrl+K`）与多主题。 | 任意真彩色终端 |
| `rsille clockwork` | 132 个黄铜、钢与陶瓷零件实时拆解重组为步行机、扑翼机与机械花，支持磁力脉冲震散与拖拽旋转视角。 | 任意真彩色终端 |
| [`rsille spark`](spark/README_cn.md) | 为 shell 编辑操作加上动画。用 `rsille spark config` 预览并选择特效。 | 任意终端 |
| `rsille hud` | 浮在真实 shell 角落的实用工具栏：可拖拽目录树（一键 `cd here`）、命令耗时徽章、待办清单与快捷宏（按 `Ctrl+]` 退出）。 | 任意终端 |
| [`rsille draw`](function-plotter/README_cn.md) | 内联 2D/3D 数学函数绘图 REPL，支持极坐标、参数方程、旋转 3D 曲面与 `:grid` 多图布局*（`function-plotter` 别名）*。 | kitty、Ghostty、iTerm2、Rio、WezTerm、foot、Windows Terminal 1.22+ |
| [`rsille jellyfish`](jellyfish/README_cn.md) | 深海发光水母水族箱，在任意真彩色终端里流畅漂浮。 | 任意真彩色终端 |
| `rsille doctor` | 一键查看当前终端的图形支持情况，并同屏对比盲文、半块、四分块与原生像素渲染（支持 `--plain` 纯文本输出）。 | 任意终端 |

在 foot 和 Windows Terminal 1.22+ 中，打开 Neovim 等全屏程序时，宠物会暂时隐藏，回到 shell 后重新出现。

**其他终端**也可以在当前会话中运行 `rsille doctor` 检查兼容性。`watch` 和 Neovim 上方的宠物需要 Kitty 图形协议。使用 WezTerm 时，请确保已启用 `enable_kitty_graphics`。在 shell 里运行 `pet` 或 `draw` 也可以使用 Sixel。

## 安装

### 直接下载可执行文件（无需安装 Rust 或 Cargo）

前往 **[rsille 下载页](https://rsille.vercel.app/download?lang=zh)** 选择对应系统一键下载（经 SHA-256 校验镜像），或前往 [GitHub 发布列表](https://github.com/nidhoggfgg/rsille/releases?q=rsille-playground) 下载对应文件：

| 系统 | 处理器 | 下载文件 |
| --- | --- | --- |
| Linux（含 WSL） | Intel / AMD 64 位 | `rsille-linux-x64` |
| Linux（含 WSL） | ARM64 | `rsille-linux-arm64` |
| macOS | Apple 芯片 | `rsille-macos-apple-silicon` |
| macOS | Intel | `rsille-macos-intel` |
| Windows | Intel / AMD 64 位 | `rsille.exe` |

**Linux / macOS**：可用 `uname -m` 查看处理器架构，在下载目录运行（以 macOS Apple 芯片为例）：

```sh
mv rsille-macos-apple-silicon rsille
chmod +x rsille
./rsille        # 打开 8 合 1 互动展台
./rsille pet    # 或直接召唤终端小鲸鱼
```

*（macOS 首次运行如遇未签名拦截，先执行 `xattr -d com.apple.quarantine ./rsille`。）*

要在任意目录直接运行 `rsille`，可安装到用户命令目录：

```sh
mkdir -p "$HOME/.local/bin"
install -m 755 rsille "$HOME/.local/bin/rsille"
```

如果 `~/.local/bin` 还未加入 `PATH`，在 shell 配置文件中加入 `export PATH="$HOME/.local/bin:$PATH"` 并重新打开终端即可。

**Windows**：推荐在 **Windows Terminal 1.22+**（原生支持 Sixel）的 PowerShell 中运行：

```powershell
.\rsille.exe                                  # 打开 8 合 1 互动展台
.\rsille.exe pet -- powershell.exe -NoLogo    # 在 PowerShell 上方启动小鲸鱼
```

### 通过 Cargo 安装

```sh
cargo install rsille-playground --locked
rsille
```

### 从源码运行

在仓库根目录执行：

```sh
cargo run -p rsille-playground
cargo run -p rsille-playground -- pet
cargo run -p rsille-playground -- draw
```

从当前工作区直接安装可使用 `cargo install --path packages/rsille-playground`。

[← 返回 rsille 项目首页](../../README_cn.md)
