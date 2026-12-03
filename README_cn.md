# rsille

[English](README.md) · 中文

[![crates.io](https://img.shields.io/crates/v/rsille.svg)](https://crates.io/crates/rsille)
[![docs.rs](https://docs.rs/rsille/badge.svg)](https://docs.rs/rsille)
[![homepage](https://img.shields.io/badge/homepage-rsille.vercel.app-6be8c4.svg)](https://rsille.vercel.app/?lang=zh)
[![license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENCE)

rsille 是用 Rust 构建终端界面和绘制图形的框架。你可以把按钮、文本编辑器和画布放进同一个布局，让应用直接显示在命令行中，也可以让它占满整个终端。

## 示例

| TUI · 用组件搭建可拖动的窗口 | Canvas · 用 Unicode 字符绘制彩色图形 |
| --- | --- |
| [![Lumen 的三维工作台上叠放着可拖动、可缩放的窗口](examples/lumen/preview-desk.png)](examples/lumen/README_cn.md) | [![霓虹观测站用彩色盲文点阵绘制的带环行星](imgs/readme-neon-orbit.png)](examples/neon-observatory/README_cn.md)<br>[![Canvas 用半块字符绘制的第一人称方块世界，湖边有一座木屋](examples/minecraft/preview.png)](examples/minecraft/README_cn.md) |

| 数学渲染 · 用 Typst 排版公式，用 `rsille draw` 绘图 | overlay · 叠加在其他 TUI 和 shell 之上 |
| --- | --- |
| [![在 Bash 提示符下运行 Typst 公式示例，命令下方显示排版后的高斯积分](imgs/readme-gaussian-integral.png)](packages/rsille-typst/README_cn.md)<br>[![函数绘图器渲染的旋转曲面、螺旋线和三叶结](packages/rsille-playground/function-plotter/preview.gif)](packages/rsille-playground/function-plotter/README_cn.md) | [![在 Neovim 上方打开 DeepSeek Pet 的喂食菜单](imgs/deepseek-pet-neovim.png)](packages/rsille-playground/deepseek-pet/README_cn.md) |

[更多可运行的示例](examples/README_cn.md)

## 快速开始

### 做一个可搜索的主题切换器

输入 `li` 筛出 Light，按 Enter，整个面板就会切换到浅色。也可以用 ↑ / ↓ 选择主题，按 Esc 退出。

![在命令面板里搜索并切换 Tokyo Night、Dracula 和 Light 主题](imgs/readme-theme-picker.gif)

在 Rust 项目的 `Cargo.toml` 中添加依赖。

```toml
[dependencies]
rsille = "3"
```

把下面的代码放进 `src/main.rs`，运行 `cargo run`。

```rust
use rsille::tui::prelude::*;

fn main() -> WidgetResult<()> {
    App::new(String::from("Tokyo Night"))
        .mode(Mode::Inline)
        .with_theme_from(|name| match name.as_str() {
            "Light" => Theme::light(),
            "Dracula" => Theme::dracula(),
            _ => Theme::tokyo_night(),
        })
        .update(|name, choice, ctx| match choice {
            Some(next) => *name = next,
            None => ctx.exit(),
        })
        .view(|name| {
            command_palette()
                .border(BorderStyle::Rounded)
                .title(format!("Theme · {name}"))
                .placeholder("Search themes")
                .items(["Tokyo Night", "Dracula", "Light"].map(|s| CommandItem::new(s, s)))
                .on_submit(Some)
                .on_close(|| None)
        })
        .run()?;
    Ok(())
}
```

### 体验 Playground

安装独立的 `rsille-playground` 包，运行 `rsille` 打开交互式演示菜单。

```sh
cargo install rsille-playground --locked
rsille
```

也可以用 `rsille draw` 打开函数绘图器，或用 `rsille pet` 启动终端宠物。完整命令与终端兼容性见 [Playground 指南](packages/rsille-playground/README_cn.md)。

## Cargo 特性

| 特性 | 默认启用 | 用途 |
| --- | --- | --- |
| [`raster`](examples/canvas/README_cn.md) | 是 | 使用 RGB 画布，在支持 Kitty 图形协议或 Sixel 的终端中显示像素图像。 |
| [`overlay`](packages/rsille-overlay/README_cn.md) | 否 | 在运行中的 shell 上方显示交互组件，响应命令执行等事件。启用时也会启用 `raster`。 |

要构建 shell 浮层，在 `Cargo.toml` 中启用 `overlay`。

```toml
[dependencies]
rsille = { version = "3", features = ["overlay"] }
```

如果只用基础组件和 Unicode 画布，可以在 `rsille` 依赖上设置 `default-features = false`。

## 其他资源

- [Rust API 文档](https://docs.rs/rsille) · [组件与布局](packages/rsille-tui/README_cn.md) · [Unicode 画布](packages/rsille-canvas/README_cn.md) · [终端缓冲区与渲染](packages/rsille-render/README_cn.md)
- 扩展包：[Typst 公式渲染](packages/rsille-typst/README_cn.md) · [语法高亮](packages/rsille-syntect/README.md)
- [rsille 编程助手 skill](https://github.com/nidhoggfgg/rsille.skills/blob/main/rsille/SKILL.md) · [MIT 许可](LICENCE)
