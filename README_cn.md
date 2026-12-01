# rsille

[English](README.md) · 中文

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=zh)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)
[![platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-informational.svg)](#10-秒体验)

<img align="right" src="examples/ai-babies/preview-deepseek.gif" width="108" alt="DeepSeek 终端宠物">

**让你的终端，真正活起来。**

在正在用的 shell 里直接养一只会互动的终端宠物——连打开 `Neovim` 也能**零闪烁浮在最上层**；在命令行里畅玩第一人称 3D 方块世界、画出旋转的三维函数曲面，或打开带可拖拽浮窗的现代终端工作台——跨 **Linux、macOS 与 Windows**，全部开箱即用。

## 一个终端，可以有多少种模样？

| 像素级图形 · Kitty 与 Sixel | 桌面式工作台 · TUI |
| --- | --- |
| [![函数绘图预览：三维曲面、螺旋线与三叶结](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README_cn.md) | [![Lumen 工作台：三维画布、实时曲线与可拖拽浮窗](examples/lumen/preview-desk.png)](examples/lumen/README_cn.md) |
| **打破字符格的像素级画面。** 在终端里直接画出丝滑的 2D 曲线、实时旋转的 3D 曲面、高清图像与 Typst 数学公式，自然融入界面与滚动。 | **像桌面软件一样自由。** 告别呆板的固定分栏：可拖拽缩放的浮窗、Dock、实时 3D 画布、流光动效与命令面板，让终端也拥有丝滑键鼠手感。 |

| 连续 3D 动画 · Unicode 画布 | 画面与交互 · 浑然一体 |
| --- | --- |
| [![132 个机械零件实时拆解、组装并变形成机械生物](examples/clockwork/preview.gif)](examples/clockwork/README_cn.md) | [![三维对战舞台中的皮卡丘、水箭龟与招式按钮](examples/pokemon-battle/preview.png)](examples/pokemon-battle/README_cn.md) |
| **普通终端也能演活 3D 动画。** 无需特殊图形协议，仅凭彩色 Unicode 字符就能让 132 个机械零件流畅拆解重组，支持磁力震散与拖拽旋转视角。 | **图形、特效与按钮融为一体。** 3D 舞台、招式按钮、渐变扫光与毛玻璃背景无缝结合，既能做出精致互动游戏，也能打造惊艳的终端应用。 |

*Function Plotter 为离线 RGB 预览；其余预览均直接导出自真实渲染画面（Clockwork GIF 做了加速）。*

浏览完整的 **[示例画廊](examples/README_cn.md)**——还有[第一人称 3D 方块沙盒](examples/minecraft/README_cn.md)、[支持鼠标拖放的文件管理器](examples/orbit-files/README_cn.md)、[视错觉解谜游戏](examples/folded-harbor/README_cn.md)和[七页组件展厅](examples/tui-showcase/README_cn.md)。

## 直接浮在你正在用的 shell 上

[![rsille pet 直接浮在终端与 Neovim 上方的实机演示封面](web/media/promo-cover-zh.jpg)](https://rsille.vercel.app/?lang=zh#overlay)

> ▶ **[点击前往 rsille.vercel.app 观看 72 秒完整实机演示视频](https://rsille.vercel.app/?lang=zh#overlay)**

大多数终端程序只能接管整个屏幕。**`rsille`** 可以直接画在你正在使用的 shell 上方——不是系统桌宠悬浮窗，而是真正活在终端里的互动层；游过的地方文字自动无损还原，毫不打断敲命令和写代码。

- **看懂你正在敲的命令**：运行 `rsille pet`，像素小鲸鱼会在你输入 `git`、`cargo`、`npm` 时即时搭话，测试通过为你欢呼，还能追着鼠标与小鱼干游动、吹泡泡，甚至把屏幕上的输出字符一口吃掉。
- **打开 Neovim 照样零闪烁**：就算进入 `vim` / `nvim` 全屏写代码（`rsille pet -- nvim README.md`），小鲸鱼依然稳稳浮在最上层互动，点击正文区域照常操作编辑器。
- **不止萌宠，也有实用工具栏**：运行 `rsille hud`，在任意终端角落浮出一个可拖拽工具栏——目录树一键 `cd here`、命令耗时与退出状态徽章、待办清单与快捷宏，随时按 **Ctrl+]** 无痕退出。

## 10 秒体验

不用写一行 Rust 代码。下载后直接运行 **`rsille`** 即可打开 **30 FPS 互动展台**，或通过子命令直达**八种内置终端玩法**：

| 命令 | 运行后能体验到什么 |
| --- | --- |
| **`rsille pet`** | 在你的 shell 或 `nvim` 上方养一只会游动、接话、追鼠标、吹泡泡、吃小鱼干的小鲸鱼。*（Kitty / Sixel）* |
| **`rsille voxel`** | 第一人称 3D 方块沙盒：漫步草地、湖泊与木屋，挖掘搭建、自由飞行、切换昼夜。*（别名 `craft`，任意真彩色终端）* |
| **`rsille desk`** | 桌面式 TUI 工作台：可拖拽缩放的浮窗、Dock、实时 3D 画布、流光特效、命令面板（`Ctrl+K`）与多主题。*（别名 `lumen`，任意真彩色终端）* |
| **`rsille clockwork`** | 132 个黄铜与陶瓷机械零件实时拆解重组为步行机、扑翼机与机械花，支持磁力脉冲震散与拖拽视角。*（任意真彩色终端）* |
| **`rsille hud`** | 浮在真实 shell 角落的实用工具栏：可拖拽目录树（一键 `cd here`）、命令耗时徽章、待办清单与快捷宏。*（任意终端）* |
| **`rsille draw`** | 内联数学绘图 REPL：绘制 2D 曲线、极坐标、参数方程、实时旋转的 3D 曲面，内置 `:grid` 多图排版。*（Kitty / Sixel）* |
| **`rsille jellyfish`** | 深海发光水母水族箱，直接在任意真彩色终端里流畅漂浮。 |
| **`rsille doctor`** | 一键查看当前终端的图形支持情况，并同屏对比盲文、半块、四分块与原生像素四种渲染效果。 |

### 直接下载可执行文件（无需安装 Rust）

前往 **[rsille 下载页](https://rsille.vercel.app/download?lang=zh)**（或 [GitHub 发布列表](https://github.com/nidhoggfgg/rsille/releases?q=rsille-playground)）下载对应平台文件（支持 Linux `x64`/`ARM64`、macOS `Apple 芯片`/`Intel`、Windows `rsille.exe`）：

```sh
# Linux / macOS（以 macOS Apple 芯片为例）
mv rsille-macos-apple-silicon rsille && chmod +x rsille
./rsille        # 打开 8 合 1 互动展台
./rsille pet    # 或直接召唤终端小鲸鱼
```

```powershell
# Windows（推荐 Windows Terminal 1.22+）
.\rsille.exe                                  # 打开 8 合 1 互动展台
.\rsille.exe pet -- powershell.exe -NoLogo    # 或在 PowerShell 上方启动小鲸鱼
```

### 或通过 Cargo 安装

```sh
cargo install rsille-playground --locked
rsille              # 打开 30 FPS 互动展台
rsille pet          # 启动 shell 宠物（随时按 Ctrl+] 退出）
rsille voxel        # 第一人称 3D 方块沙盒
rsille desk         # 可拖拽浮窗 TUI 工作台
rsille hud          # 真实 shell 悬浮工具栏
```

更多玩法、自定义宠物台词与按键说明详见 [Playground 使用指南](packages/rsille-playground/README_cn.md) 和 [DeepSeek 终端宠物说明](packages/rsille-playground/deepseek-pet/README_cn.md)。

## 任意终端都能玩，现代图形终端更出彩

`rsille` 会自动适配你正在使用的终端：

- **任意真彩色终端即可呈现细腻画面**：纯 Unicode 彩色画布用盲文、半块与 2×2 四分块呈现清晰轮廓与 3D 场景——下面这段像素三人组仅占 **20 行终端高度**（来自 [AI Babies](examples/ai-babies/README_cn.md)）：

[![仅占 20 行终端高度的 Unicode 四分块像素角色渲染效果](imgs/readme-canvas-quadrant.png)](examples/ai-babies/README_cn.md)

- **现代终端自动开启原生像素图形**：在 **Kitty**、**Ghostty**、**WezTerm**、**iTerm2**、**Foot** 或 **Windows Terminal 1.22+** 中，自动启用 Kitty 或 Sixel 原生像素输出，畅享透明悬浮宠物、高清 3D 曲面与数学公式。

## 想自己做一个？

<img align="right" src="examples/ai-babies/preview-pet.gif" width="96" alt="">

上面这些效果全部由同一套 Rust 框架驱动。用简洁的声明式写法，就能做出全屏工作台、内联动画小工具，或浮在真实 shell 上方的互动挂件。

```toml
[dependencies]
rsille = "3.4.3"
# 可选：在真实 shell 上方浮出组件或像素图形
# rsille = { version = "3.4.3", features = ["overlay"] }
# 轻量模式：仅使用 TUI 组件与 Unicode 字符画布
# rsille = { version = "3.4.3", default-features = false }
```

### 20 行写出带扫光动画的内联应用

```rust,no_run
use std::time::Duration;
use rsille::tui::prelude::*;

fn main() -> WidgetResult<()> {
    let exit = App::new(0_u32)
        .mode(Mode::Inline)
        .update(|count, (), _ctx| *count += 1)
        .view(|count| {
            visual(
                button(format!("计数：{count}"))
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

    println!("最终计数：{}", exit.state);
    Ok(())
}
```

<img src="imgs/readme-counter-cn.gif" width="424" alt="渐变计数按钮的循环扫光与实时计数变化">

### 在 shell 右上角浮一个可交互挂件

开启 `features = ["overlay"]` 后，任意 `rsille` 组件都能直接浮在 shell 上并响应命令：

```rust,no_run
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

### 配合 AI 编程助手开发

安装官方 [rsille skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md)，让 AI 助手直接掌握 v3 组件、布局、画布图形与动画写法：

```bash
npx skills add nidhoggfgg/rsille.skills --skill rsille
```

## 生态与更多资料

| Crate | 能力定位 | 文档 |
| --- | --- | --- |
| `rsille` | 完整框架入口（集成 `tui`、`render`、`canvas`、`raster` 与可选 `overlay`） | [src/lib.rs](src/lib.rs) |
| `rsille-tui` | 桌面式浮窗、Flex/Grid 布局、丰富组件、键鼠手势与视觉动效 | [packages/rsille-tui](packages/rsille-tui/README_cn.md) |
| `rsille-canvas` | 盲文、半块与四分块彩色画布，让任意终端呈现 2D/3D 图形 | [packages/rsille-canvas](packages/rsille-canvas/README_cn.md) |
| `rsille-overlay` | 直接浮在真实 shell 与全屏程序上方的交互组件与透明图像层 | [packages/rsille-overlay](packages/rsille-overlay/README_cn.md) |
| `rsille-render` | 高性能终端渲染引擎，内置 Kitty 与 Sixel 原生像素图形 | [packages/rsille-render](packages/rsille-render/README_cn.md) |
| `rsille-typst` | 把 Typst 数学公式直接高清渲染进终端界面 | [packages/rsille-typst](packages/rsille-typst/README_cn.md) |
| `rsille-syntect` | 为终端代码查看器提供多语言语法高亮 | [packages/rsille-syntect](packages/rsille-syntect/README.md) |
| `rsille-playground` | 开箱即玩的独立 `rsille` 命令行体验包（内置全部八种终端玩法） | [packages/rsille-playground](packages/rsille-playground/README_cn.md) |

- **[项目主页与实机演示视频](https://rsille.vercel.app/?lang=zh)** · **[直达下载页](https://rsille.vercel.app/download?lang=zh)**
- **[示例画廊](examples/README_cn.md)** — 完整应用、游戏与 3D 演示
- **[TUI 组件小示例](packages/rsille-tui/examples/README_cn.md)** — 单个组件与视觉特效精简示例
- **[MIT 许可](LICENCE)**
