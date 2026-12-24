# rsille-overlay

[English](README.md) · 中文

在正在使用的 shell 上作画，而不是替换它。

`rsille-overlay` 在 PTY 中运行你的 shell（或任意程序），原样转发它的输出。两批输出之间，只要没有未结束的控制序列、图像上传或同步更新，就让叠加层在上面绘制。下一批可能干扰它的输出到来之前，叠加层先隐藏，被遮住的文字随即补回。

shell 的活动会以事件形式报告，叠加层可以据此做出反应：

| 事件 | 时机 |
| --- | --- |
| `Prompt` | 显示新的提示符 |
| `Edit(line)` | 正在编辑的命令行有变化（zsh） |
| `Exec(line)` | 命令即将运行 |
| `Done(status)` | 该命令结束 |
| `Read` | 运行中的命令通过 shell 读取一行输入（fish） |

事件来自只为本次会话安装的 bash、fish 和 zsh 钩子，用户自己的启动文件仍会先运行。bash 从历史记录读取命令行，因此被历史记录略过的行（例如设置了 `HISTCONTROL=ignorespace`）会报告成上一条记录。其他 shell 也能在会话中运行，只是不报告事件。

会话启动时和每次调整窗口大小后都会清屏。会话无法读取终端上原有的内容，终端在调整大小时重排文字的方式也与会话保存的副本不同，清屏才能保证补回的文字正确。想保留回滚记录，可以使用 `alt_screen(true)`。

## 在 shell 上放一个悬浮组件

`WidgetOverlay` 把普通的 rsille-tui 应用放进一个悬浮方框。方框内的鼠标点击和滚轮事件会交给其中的组件；键盘默认留给子程序，需要时可通过 `WidgetOverlay::set_focused(true)` 临时接管。

```rust,no_run
use rsille_overlay::{Anchor, Session, ShellEvent, WidgetOverlay};
use rsille_tui::prelude::*;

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
# Ok::<(), std::io::Error>(())
```

`WidgetOverlay` 支持运行期动态调整布局、可见性与键盘焦点，适合做可展开/收起的悬浮面板：

- **动态尺寸、锚点与显隐**：`set_size`、`size`、`set_anchor`（支持 `Anchor::Center`）、`set_margin`、`set_visible` 与 `is_visible`。缩小、移动或隐藏时会自动通过影子屏擦除旧区域。
- **屏幕策略**：`.screen_policy(WidgetScreenPolicy::AnySupported)`（默认）、`PrimaryOnly`（与 `.primary_screen_only()` 等价）或 `LosslessOnly`（当备选屏恢复降级为 `ScreenSupport::Partial` 时原地挂起并完整擦除）。
- **键盘焦点与事件注入**：`set_focused`、`is_focused` 与 `push_event` 可在组件可见且激活时将跨平台解码的按键与括号粘贴送入 rsille-tui 组件，并在 `Overlay::focus_reset` 时自动释放焦点。

在 bash、fish 或 zsh 中运行示例：

```sh
cargo run -p rsille-overlay --example status_badge     # 上一条命令的结果
cargo run -p rsille-overlay --example click_counter    # shell 上的两个方框
cargo run -p rsille-overlay --example click_counter -- top
cargo run -p rsille-overlay --example yes_engineer     # 点击输入 "yes, continue" 并回车
cargo run -p rsille-overlay --example todolist
cargo run -p rsille-overlay --example folder_tree
cargo run -p rsille-overlay --example floating_panel         # 在 shell / TUI 中按 Alt+E 呼出悬浮面板
cargo run -p rsille-overlay --example floating_panel -- top  # 在允许的备选屏上直接试用悬浮面板
```

待办清单内置三条英文任务。点击任务可勾选或取消勾选，点击 **Clear done** 可清除本次会话中已完成的任务。

目录树从启动示例时的工作目录开始，点击文件夹即可展开或收起，条目较多时可用滚轮浏览。在空白 shell 提示符下，选中目录并点击 **cd here**，当前 shell 就会切换到该目录。拖动标题可以移动面板。目录树通过 `WidgetOverlay::primary_screen_only()` 只在主屏幕显示，子程序进入备用屏幕时自动隐藏并停用命中区域（Kitty 图形会话中同样生效）。

悬浮面板示例综合演示了 0.2 的核心能力：通过 `AltScreenText::allow(...)` 在允许的全屏 TUI 备选屏上启用叠加层（遇到未列白名单的 `nvim`、`less` 等程序仍自动隐藏）；按 **Alt+E** 呼出或隐藏获焦的 `WidgetOverlay`，按 **Alt+M** 或点击按钮在居中展开模式（`Anchor::Center`）与右上角紧凑模式间切换，支持方向键、回车与鼠标滚轮浏览列表，按 **Esc** 关闭面板且不向子程序泄露按键。

随时按 **Ctrl+]** 退出会话，也可以在 shell 中输入 `exit`。

## 备选屏叠加、前台进程追踪与按键拦截

文本和 Sixel 叠加层默认不在子程序的备用屏幕上绘制（`AltScreenText::Disabled`）。可以通过 `Session::alt_screen_text` 开启：

- `AltScreenText::allow(["codex", "claude", "pi", "pi-coding-agent"])`：仅当 PTY 前台逻辑命令命中白名单时允许在备选屏绘制（自动解包 `env`、`node`、`bun`、`npx`、`python`、`uv` 等运行器）；切入未列白名单的程序（如 `nvim`、`less`）时自动隐藏并交还终端控制。
- `AltScreenText::Always`：允许在所有备选屏上绘制。

同时绘制 Kitty 图片和文字时，可开启 `Session::kitty_text_overlay(true)`。这样图片和文字都会遵循备选屏策略及文字修复流程。只使用独立 Kitty 图层的程序沿用默认行为。`AltScreenText::allows_foreground` 可判断上下文中的逻辑命令名是否匹配。比较 `Screen::generation()` 可以发现终端重置或切屏，包括在同一批输出里切走又切回的情况。

`Context`（已标记 `#[non_exhaustive]`，提供 `Context::new` 供测试构造）在主屏与备选屏上统一暴露当前状态：

- `cx.foreground`：当前 PTY 前台逻辑命令名（小写 basename，无法判定时为 `None`）。
- `cx.support`：`ScreenSupport::Primary`、`Full`、`Partial` 或 `Unsupported`。仅隐藏硬件光标（`!cx.cursor_visible`，例如 Pi / Claude Code 的常态）仍保持 `Full`；`Partial` 专指影子屏恢复可能有损（`!cx.lossless_restore`，如出现 OSC 8 超链接、扩展 SGR、子进程 Kitty 图像或关闭了 `restore_text(false)`）。
- `cx.cursor_visible` 与 `cx.lossless_restore`：零开销布尔信号，便于区分硬件/软件光标与无损绘制策略。

影子屏可恢复 G0/G1 中的 DEC 线框字符，支持 SI/SO 切换以及用 `SGR 4:1` 和 `4:0` 开关单下划线。子程序用绝对坐标在浮窗之外写入简单 ASCII 文本时，`WidgetOverlay` 会保留现有画面。滚屏、清屏、可能重叠或无法判定范围的输出仍会触发擦除和重绘。

用 `screen.hyperlink_at(row, col)` 读取可见单元格的 OSC 8 链接。行列从零开始，宽字符两格返回同一个 `Hyperlink`。其中 `params` 和 `uri` 借用原有字段，保留百分号编码。使用前应验证子程序提供的目标。网格按需分配，最多保留最近 256 次打开的链接，每条的参数和 URI 共限 1 KiB。无链接、已擦除、已淘汰或坐标越界时返回 `None`。

如需全局热键或临时键盘焦点，可实现 `Overlay::intercept_input` 与 `Overlay::focus_reset`。会话会在全平台自动对输入分词并同时提供原始字节（`InputChunk::raw`）与标准化的 `crossterm::event::KeyEvent`（`InputChunk::key`，兼容 Unix VT/UTF-8、`modifyOtherKeys`、Kitty `CSI u` 的 Press/Repeat/Release 以及 Windows ConPTY 的 Win32 Input Mode），并附带 `InputContext`（`alternate`、`support`、`foreground` 以及精确的括号粘贴标记 `in_paste`）。`detach_key`（`Ctrl+]`）始终最高优先；终端查询回复（DA1/DA2、DECRPM、CPR、OSC/APC/DCS）与焦点报告会绕过拦截直达子进程；切入 `Unsupported` 屏或回看滚动历史时自动旁路拦截并调用 `focus_reset`。

如果子程序保存了光标并等待输入，框架会释放浮窗焦点，将键盘交还给子程序。短暂的同步更新和分包控制序列会保留焦点，长时间阻塞绘制时也会释放焦点。恢复绘制后，浮窗可再次请求焦点。

会话同时提供：

- **跨线程即时唤醒**：创建 `SessionWaker::new()` 并通过 `Session::waker` 绑定后，后台线程（IPC 监听、文件监听或 `Session::run_with_input` 发送端）调用 `waker.wake()` 即可立即唤醒事件循环重绘或写入 PTY，无需等待 100 ms 的定时 tick。
- **线程安全的子进程环境变量**：使用 `Session::env`、`Session::env_remove` 与 `Session::envs` 安全注入会话级环境变量（如 IPC socket 路径），避免多线程下调用 `std::env::set_var`。

```rust,no_run
use rsille_overlay::{
    crossterm::event::{KeyCode, KeyEventKind, KeyModifiers},
    AltScreenText, Context, InputChunk, InputContext, Overlay, Session, SessionWaker,
};
use std::io;

struct HotkeyOverlay {
    active: bool,
}

impl Overlay for HotkeyOverlay {
    fn draw(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) -> io::Result<()> {
        Ok(())
    }
    fn hide(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) {}
    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        if !cx.in_paste {
            if let Some(key) = input.key {
                if key.modifiers == KeyModifiers::ALT
                    && matches!(key.code, KeyCode::Char('e' | 'E'))
                {
                    if key.kind == KeyEventKind::Press {
                        self.active = !self.active;
                    }
                    return; // 已消费，不转发给子进程。
                }
            }
        }
        forward.extend_from_slice(input.raw);
    }
    fn focus_reset(&mut self) {
        self.active = false;
    }
}

let waker = SessionWaker::new();
Session::new()
    .mouse(true)
    .alt_screen_text(AltScreenText::allow(["codex", "claude", "pi", "pi-coding-agent"]))
    .env("MY_OVERLAY_ENABLED", "1")
    .waker(waker)
    .run(HotkeyOverlay { active: false })?;
# Ok::<(), std::io::Error>(())
```

## 自定义叠加层

同时绘制分散的文字区域和 Kitty 图片时，可以在 `hide` 中用 `Context::may_overwrite(area)` 判断哪些区域需要修复，用 `Context::can_retain_graphics()` 判断能否保留 Kitty 放置。仍需处理图像与位置的失效通知。若 `Overlay::discard_paste` 返回真，会话会忽略整次括号粘贴，即使中途失去焦点也不会转交剩余内容。

Unix 上可以为交互式 shell 开启 `Session::report_shell_cwd(true)`。Bash、Zsh 和 Fish 会在提示符和命令执行前通过已有的套接字向 `Overlay::shell_cwd` 报告目录。使用前需核验目录是否在应用许可范围内。直接包裹命令时没有这些钩子。

实现 `Overlay` 即可自己输出字节，包括 Kitty 或 Sixel 图像。这个 trait 只有 `draw` 和 `hide` 两个必需方法，其余（指针命中、滚轮归属 `captures_scroll`、占用区域 `bounds`、输入拦截 `intercept_input` 与 `focus_reset`、原始输入/输出、铃声、shell 事件、窗口大小变化）都可选。`Stack` 可以组合多个叠加层：按下事件交给最上层认领 `hit` 的那一层，滚轮事件交给最上层认领 `captures_scroll` 的那一层（会自动跳过上方不可滚图层），`intercept_input` 按自顶向下链式传递。

```rust,no_run
use rsille_overlay::{Context, Overlay, Session};
use rsille_render::area::Area;
use std::io::{self, Write};

struct Clock(Option<Area>);

impl Overlay for Clock {
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        let col = cx.cols.saturating_sub(10);
        write!(out, "\x1b[1;{}H\x1b[7m {:>6.1}s \x1b[0m", col + 1, cx.elapsed().as_secs_f32())?;
        self.0 = Some(Area::new((col, 0).into(), (9, 1).into()));
        Ok(())
    }
    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        if let Some(area) = self.0.take() {
            cx.erase(area, out); // 补回时钟下面的 shell 文字。
        }
    }
    fn bounds(&self) -> Option<Area> {
        self.0
    }
}

Session::new().run(Clock(None))?;
# Ok::<(), std::io::Error>(())
```

## 图形与鼠标

| | 文本（默认） | Sixel | Kitty |
| --- | --- | --- | --- |
| 启用方式 | — | `.graphics(RasterBackend::Sixel)` | `.graphics(RasterBackend::Kitty)` |
| 子程序全屏时（vim、top、codex） | 默认隐藏；可通过 `.alt_screen_text(...)` 按策略启用 | 同文本 | 保持可见 |
| `.mouse(true)` 时的鼠标 | 默认在所有受支持屏幕上共享（`MouseSharing::SupportedScreens`）；进入 `Unsupported` 备选屏时交还原生鼠标 | 同文本 | 主屏与备选屏均共享 |

开启 `.mouse(true)` 后，默认的 `MouseSharing::SupportedScreens` 会在所有允许绘制的屏幕上按 `Overlay::hit` 与 `Overlay::captures_scroll` 分流鼠标事件：命中的点击、拖拽与竖/横向滚轮归叠加层，未命中的事件按子进程请求的鼠标模式原样转译转发；切入 `Unsupported` 备选屏时会自动关闭外层捕获并交还原生鼠标（原生拖选文字以及 `nvim` 等全屏程序不受影响）。如需兼容 0.1 行为，可调用 `.mouse_sharing(MouseSharing::KittyOnly)`。

在主屏输出上且子程序未开启鼠标跟踪时，未被叠加层认领的竖向滚轮可回看本次会话的文字，每次三行，最多保留 1,000 行；输入或滚回底部即可回到实时画面。`WidgetOverlay` 会为其可见区域自动实现 `captures_scroll`，而自定义叠加层默认返回 `false`，避免非滚动装饰层阻断后方滚屏。

rsille-playground 中的 `rsille pet` 就构建在这个 crate 之上。

## Windows（ConPTY）

Windows 10 1809 及以上版本使用 ConPTY。在 Windows Terminal 中可以这样给原生 PowerShell 加上计数挂件：

```powershell
cargo run -p rsille-overlay --example click_counter -- powershell.exe -NoLogo
```

Windows 默认启动 `%COMSPEC%`（通常是 `cmd.exe`）。命令执行和退出状态等 shell 事件由 Unix 上的 bash、fish、zsh 钩子提供。在 Windows 上，可见挂件通过 `Overlay::hit` 认领按下事件、通过 `Overlay::captures_scroll` 认领滚轮事件，其余事件按字符格坐标交给 ConPTY；`Overlay::intercept_input` 会解码 ConPTY 的 Win32 Input Mode 序列（含 UTF-16 代理对与按键释放）为 `crossterm::event::KeyEvent`；`SessionWaker` 直接复用 ConPTY 唤醒句柄即时触发；`Session::env` / `envs` 会为 `CreateProcessW` 构造排序后的 Unicode 环境块。Windows Terminal 1.22 及以上版本支持 Sixel。更改字体或 DPI 后，重新启动图形会话即可重新测量字符格尺寸。
