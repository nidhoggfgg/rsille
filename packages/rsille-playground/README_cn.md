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
| `rsille watch <来源>` | 在 shell 或 Neovim 的右上角看本地视频或 YouTube。 | kitty、Ghostty、iTerm2、Rio、WezTerm（macOS 或 Linux） |
| `rsille voxel` *（别名 `craft`）* | 第一人称 3D 方块沙盒：漫步山丘、湖泊与木屋，挖掘搭建、自由飞行、切换昼夜。 | 任意真彩色终端 |
| `rsille desk` *（别名 `lumen`）* | 桌面式 TUI 工作台：可拖拽缩放浮窗、Dock、实时 3D 画布、流光特效、命令面板（`Ctrl+K`）与多主题。 | 任意真彩色终端 |
| `rsille clockwork` | 132 个黄铜、钢与陶瓷零件实时拆解重组为步行机、扑翼机与机械花，支持磁力脉冲震散与拖拽旋转视角。 | 任意真彩色终端 |
| `rsille spark` | 打字时，刚敲下的字符从暖白渐变至金黄、暗红。退格会卷起琥珀色旋涡，向前删除甩出玫红碎片。长跳时光点可以穿过双端传送门。Tab 补入的字符可以逐字翻牌，也可以用青色和洋红色套印。在 `rsille spark config` 中可以开启经典打字火花（`fountain`）、连击电弧（`relay`）和补全拉链（`zipper`）。按 `Ctrl+]` 退出。 | macOS 或 Linux，bash、fish 或 zsh，支持盲文字符的终端 |
| `rsille hud` | 浮在真实 shell 角落的实用工具栏：可拖拽目录树（一键 `cd here`）、命令耗时徽章、待办清单与快捷宏（按 `Ctrl+]` 退出）。 | 任意终端 |
| [`rsille draw`](function-plotter/README_cn.md) | 内联 2D/3D 数学函数绘图 REPL，支持极坐标、参数方程、旋转 3D 曲面与 `:grid` 多图布局*（`function-plotter` 别名）*。 | kitty、Ghostty、iTerm2、Rio、WezTerm、foot、Windows Terminal 1.22+ |
| [`rsille jellyfish`](jellyfish/README_cn.md) | 深海发光水母水族箱，在任意真彩色终端里流畅漂浮。 | 任意真彩色终端 |
| `rsille doctor` | 一键查看当前终端的图形支持情况，并同屏对比盲文、半块、四分块与原生像素渲染（支持 `--plain` 纯文本输出）。 | 任意终端 |

用 `rsille spark config` 按操作浏览和预览特效。按 ↑ / ↓ 选择，PgUp / PgDn 翻页，空格开关当前特效，`r` 让当前项恢复默认设置，Enter 保存，Esc 放弃。下次启动 Spark 时，只有已开启且适用的特效会播放。跨行长跳支持 `portals`、`lightcycle` 和 `comic-panels`。

以下四种特效默认关闭，可在选择器中逐项预览和开启。同一行内长跳可用 `grapple` 甩出钩索，Tab 补全可用 `inkbrush` 以飞白笔触扫出新增字符。切换历史记录时，`etching` 保留相同前缀，让变化部分以黑白网点显影。将剪词组的 `gravity-well` 与取回组的 `gravity-return` 一起开启，可用 Ctrl+W 和 Ctrl+Y 看到字符旋入和飞回。

以下特效也可在选择器中预览和开启，默认关闭。

| 特效 | 操作与画面 |
| --- | --- |
| `rollup` / `unroll` | Ctrl+W 时小球从右往左卷起词里的字母。一起开启 Ctrl+Y 的 `unroll`，即可反向滚动，逐字铺回。 |
| `terrain-scan` | Tab 补全时，青色扫描线扫过新增文字，在每个新出现的 `/` 处竖起琥珀色短标。 |
| `hard-cut` | ↑ / ↓ 切换历史时，钴蓝色旧字和相向运动的橙黄条带切出新命令。反向翻找时条带换向。 |
| `lightcycle` | Home / End 或按词长跳时，光点沿直角路线抵达新光标，青色光墙随后从起点收回。支持跨行。 |
| `scope` | 连打两个以上字符，绿色波形按实际击键间隔出峰。停手后波形变平并淡出。 |
| `hard-drop` | Tab 补全时，错落的彩色方块砸进空心落点，露出新增文字。 |
| `chomp` | 退格时，黄色小嘴咬合一次。连续退格会让同一张嘴沿文字向左移动。 |
| `seismic` | 在至少四个连续非空白字符后输入空格，亮点收拢、停顿，再向两侧迸出冰蓝色细线。 |
| `cube-turn` | Ctrl+T 将交换的两个字符翻转过一道亮棱，露出换位后的文字。 |
| `dither-drift` | ↑ / ↓ 切换历史时，使用终端前景色的网点向左或向右扫过变化的命令。 |
| `comic-panels` | 跨行长跳时，起点的速度线与落点的斜分镜、四角星同时入画。 |

空格涟漪默认关闭，可在选择器的 Space 分组勾选 `ripples`。选择器只保存改过的项，文件位于 `$XDG_CONFIG_HOME/rsille/spark.toml`（默认 `~/.config/rsille/spark.toml`），也可手动编辑：

```toml
[effects]
shadow = false
ripples = true
```

升级后，新特效会使用各自的默认值。旧版本会跳过不认识的特效名，并在保存时保留这些设置。如果读取或解析配置出错，Spark 会提示原因并按默认设置启动。此时运行 `rsille spark config` 可查看出错的文件路径，修正后即可继续编辑。

在 `rsille spark` 的提示符下试试这些编辑动作（按键取决于 shell 绑定）：

| 操作 | 特效 |
| --- | --- |
| 快速连续打字 | 最新的字符亮起暖白色，词尾留着几格金黄到暗红的余烬，停手后恢复原来的文字颜色。 |
| 按 ← / → 或 `Ctrl+B` / `Ctrl+F` 逐字移动 | 冰蓝色小箭头朝移动方向一闪 |
| 按 ↑ / ↓ 或 `Ctrl+P` / `Ctrl+N` 切换历史命令 | 磁带扫描线随按键向上或向下扫过命令，连续翻找时保持滚动（`tape-seek`）；也可随机出现翻页光纹（`pages`） |
| 按 `Ctrl+A` / `Ctrl+E`、Home / End 或按词跳转 | 跨行长跳时，白色光点钻进起点行内的紫门，从落点行内的薄荷绿门弹出。门环以文字行为中心，上下各伸出一格。同一行内长跳也可能出现彗星或方块拖影。 |
| 用 `Ctrl+W` 剪掉一个词，再按 `Ctrl+Y` 取回 | 白色斜光切开红色字影（`slash`），取回时红色半块重新合拢（`rejoin`）。同组还可选鳄鱼吞字和吐字。 |
| 用 Tab 补全路径或参数 | 补入的文字以洋红错版、青色印迹和亮白合版依次显形（`overprint`），也可逐字翻牌（`flipboard`）。 |
| 在两个不同字符后按 `Ctrl+T` 交换字符 | 玫红与琥珀色的两点光沿弧线交换位置 |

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

## 在 shell 上看视频

请安装带 Lua 支持的 `mpv` 并确保它在 PATH 中。播放 YouTube 还需要 `yt-dlp`。在 macOS 上可运行 `brew install mpv yt-dlp`。

```sh
rsille watch "./我的教程.mp4"
rsille watch 'https://www.youtube.com/watch?v=jNQXAC9IVRw'
```

命令在当前目录启动交互式 shell。视频显示在右上角，键盘仍可用来敲命令和操作编辑器。左键点击画面可暂停或继续，右键点击回退 10 秒。播完后小窗自动收起，shell 继续运行。输入 `exit` 或按 `Ctrl+]` 结束会话。

点击进度条可以跳到对应位置，也可以按住拖动，预览目标时间后松手定位。暂停时拖动会保持暂停。进度条适用于有已知时长、可跳转的视频。

点击画面下方的 `+` 或 `−` 可切换五档大小，从 160×90 到 960×540。默认是 320×180。暂停时也可以放大看细节。点击 **▴** 折叠成一行，声音继续播放；点击 **▸ Watch** 恢复之前的大小。

[← 返回 rsille 项目首页](../../README_cn.md)
