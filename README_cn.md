# rsille

[English](README.md) · 中文

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=zh)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)
[![platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-informational.svg)](#试试终端宠物)

rsille 是一个用 Rust 编写终端界面和绘制图形的库。它可以把组件画在正在使用的 shell 上方。DeepSeek Pet 就是这样做的：小鲸鱼在屏幕上游动，你可以继续敲命令、看输出。

[![在 Neovim 中编辑 rsille 的 Rust 源码，编辑区的鲸鱼旁展开了喂食菜单](imgs/deepseek-pet-neovim.png)](https://rsille.vercel.app/?lang=zh#overlay)

[观看 72 秒终端实录](https://rsille.vercel.app/?lang=zh#overlay)

## 试试终端宠物

```sh
cargo install rsille-playground --locked
rsille pet
```

也可以[下载 Linux、macOS 或 Windows 可执行文件](https://rsille.vercel.app/download?lang=zh)。启动后，右键点小鲸鱼可以喂它小鱼干。按 **Ctrl+]** 退出。

- **在 Neovim 里**，可以用 kitty 或 Ghostty 运行 `rsille pet -- nvim README.md`，一边编辑一边和宠物互动。
- **在普通 shell 里**，还可以用 WezTerm、iTerm2、foot 或 Windows Terminal 1.22 及以上版本。在 Windows Terminal 中打开 Neovim 等全屏程序时，宠物会暂时隐藏，回到 shell 后重新出现。

运行 `rsille doctor` 可以查看当前终端的图形支持。图形后端的差异见[终端兼容性说明](packages/rsille-overlay/README_cn.md#图形与鼠标)，宠物操作见 [DeepSeek Pet 指南](packages/rsille-playground/deepseek-pet/README_cn.md)。

## 用 Rust 做一个浮层组件

下面的小组件在 shell 右上角显示最近执行的命令（支持 bash、fish 和 zsh）。点击 × 就能清空显示。在 `Cargo.toml` 里启用 `overlay` 即可使用浮层。

```toml
[dependencies]
rsille = { version = "3.4.3", features = ["overlay"] }
```

```rust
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

<details>
<summary>另一个 Rust 示例：带动画的内联计数器</summary>

```rust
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

</details>

## 更多示例

直接运行 `rsille` 可打开演示菜单，也可以用 `rsille desk` 进入 Lumen 工作台，或用 `rsille voxel` 探索方块世界。

| 函数绘图 · 二维曲线与三维曲面 | Lumen · 可拖拽的浮动窗口 |
| --- | --- |
| [![函数绘图预览：三维曲面、螺旋线与三叶结](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README_cn.md) | [![Lumen 工作台：三维画布、实时曲线与可拖拽浮窗](examples/lumen/preview-desk.png)](examples/lumen/README_cn.md) |

| Clockwork · 由 132 个零件组成的动画 | 宝可梦对战 · 三维场景与招式按钮 |
| --- | --- |
| [![132 个机械零件实时拆解、组装并变形成机械生物](examples/clockwork/preview.gif)](examples/clockwork/README_cn.md) | [![三维对战舞台中的皮卡丘、水箭龟与招式按钮](examples/pokemon-battle/preview.png)](examples/pokemon-battle/README_cn.md) |

函数绘图使用离线 RGB 预览。其余三张图取自渲染帧，Clockwork 动图做了加速。

## 文档

- [示例画廊](examples/README_cn.md) · [Playground 安装与命令指南](packages/rsille-playground/README_cn.md)
- [Rust API 文档](https://docs.rs/rsille) · [TUI 组件示例](packages/rsille-tui/examples/README_cn.md)
- [组件与布局](packages/rsille-tui/README_cn.md) · [Shell 浮层与终端兼容性](packages/rsille-overlay/README_cn.md#图形与鼠标)
- [字符画布](packages/rsille-canvas/README_cn.md) · [像素渲染](packages/rsille-render/README_cn.md) · [Typst 公式](packages/rsille-typst/README_cn.md) · [语法高亮](packages/rsille-syntect/README.md)
- [rsille 编程助手 skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md) · [MIT 许可](LICENCE)
