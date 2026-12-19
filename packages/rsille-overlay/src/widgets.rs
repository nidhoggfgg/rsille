//! Float a regular rsille-tui application over the child's output.
use crate::{
    Context, InputChunk, InputContext, MouseKind, Overlay, Pointer, ScreenSupport, ShellEvent,
};
use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rsille_render::{
    area::{Area, Size},
    style::Style,
};
use rsille_tui::runtime::Runtime;
use std::{io, time::Instant};

/// Where a [`WidgetOverlay`] sits in the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    /// A zero-based cell for the top-left corner, clamped to the viewport.
    At(u16, u16),
}

/// Controls which screen support levels a [`WidgetOverlay`] may draw on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WidgetScreenPolicy {
    /// Show only on the primary screen (equivalent to
    /// [`WidgetOverlay::primary_screen_only`]).
    PrimaryOnly,
    /// Show on any screen where the session allows drawing
    /// ([`ScreenSupport::Primary`], [`ScreenSupport::Full`], and
    /// [`ScreenSupport::Partial`]; default).
    #[default]
    AnySupported,
    /// Require lossless shadow-screen restoration even on the primary
    /// screen and when using Kitty graphics.
    ///
    /// A hidden hardware cursor alone stays [`ScreenSupport::Full`] and does
    /// not suspend the widget under this policy.
    LosslessOnly,
}

impl WidgetScreenPolicy {
    fn allows(self, alternate: bool, support: ScreenSupport) -> bool {
        match self {
            Self::PrimaryOnly => !alternate && matches!(support, ScreenSupport::Primary),
            Self::AnySupported => support.is_supported(),
            Self::LosslessOnly => {
                matches!(support, ScreenSupport::Primary | ScreenSupport::Full)
            }
        }
    }
}

type ShellMapper<M> = Box<dyn FnMut(ShellEvent<'_>) -> Option<M>>;

/// A headless rsille-tui [`Runtime`] painted into a floating box.
///
/// Mouse events inside the box reach the application's widgets, so buttons,
/// checkboxes and lists work as usual. Call [`Self::set_focused`] to also route
/// decoded keyboard input and bracketed pastes to the widgets, and map
/// [`ShellEvent`]s to application messages with [`Self::on_shell`].
///
/// The opaque box is hidden before potentially overlapping output and
/// repainted afterwards. Simple writes elsewhere leave it in place.
pub struct WidgetOverlay<S, M: Send + 'static> {
    runtime: Runtime<S, M>,
    size: Size,
    viewport: Option<(u16, u16)>,
    anchor: Anchor,
    margin: (u16, u16),
    on_shell: Option<ShellMapper<M>>,
    events: Vec<Event>,
    painted: Option<Area>,
    /// The cells last painted, to skip repaints when a step changed nothing.
    shown: Vec<rsille_render::buffer::Cell>,
    stale: bool,
    poke: bool,
    visible: bool,
    focused: bool,
    hovered: bool,
    drag_title: bool,
    drag_column: Option<u16>,
    screen_policy: WidgetScreenPolicy,
    suspended: bool,
}

impl<S, M: Send + 'static> WidgetOverlay<S, M> {
    /// Host `runtime` (from `App::...build()`) in a box of `(width, height)` cells,
    /// anchored at the bottom right by default.
    pub fn new(mut runtime: Runtime<S, M>, (width, height): (u16, u16)) -> Self {
        let size = Size { width, height };
        runtime.resize(size);
        Self {
            runtime,
            size,
            viewport: None,
            anchor: Anchor::BottomRight,
            margin: (1, 0),
            on_shell: None,
            events: Vec::new(),
            painted: None,
            shown: Vec::new(),
            stale: true,
            poke: true,
            visible: true,
            focused: false,
            hovered: false,
            drag_title: false,
            drag_column: None,
            screen_policy: WidgetScreenPolicy::AnySupported,
            suspended: false,
        }
    }

    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Reserve the top row as a handle for moving the box with the left mouse button.
    pub fn draggable_title(mut self) -> Self {
        self.drag_title = true;
        self
    }

    /// Control which screen support levels this widget may draw on (default
    /// [`WidgetScreenPolicy::AnySupported`]).
    pub fn screen_policy(mut self, policy: WidgetScreenPolicy) -> Self {
        self.screen_policy = policy;
        self
    }

    /// Hide this widget and suspend its interactions while the child uses the
    /// alternate screen, including in Kitty graphics sessions.
    ///
    /// Shorthand for `.screen_policy(WidgetScreenPolicy::PrimaryOnly)`.
    pub fn primary_screen_only(self) -> Self {
        self.screen_policy(WidgetScreenPolicy::PrimaryOnly)
    }

    /// Resize the hosted widget box. The old rectangle is erased on the next
    /// draw before painting at the new size.
    pub fn set_size(&mut self, (width, height): (u16, u16)) {
        let size = Size { width, height };
        if self.size == size {
            return;
        }
        self.size = size;
        self.runtime.resize(size);
        // Drop queued mouse coordinates computed for the old dimensions.
        self.events
            .retain(|event| !matches!(event, Event::Mouse(_)));
        self.drag_column = None;
        self.hovered = false;
        self.stale = true;
        self.poke = true;
    }

    /// Current `(width, height)` of the hosted widget box in cells.
    pub fn size(&self) -> (u16, u16) {
        (self.size.width, self.size.height)
    }

    /// Change how the box is anchored within the viewport.
    pub fn set_anchor(&mut self, anchor: Anchor) {
        if self.anchor == anchor {
            return;
        }
        self.anchor = anchor;
        self.drag_column = None;
        self.stale = true;
        self.poke = true;
    }

    /// Change the margins kept free between the box and the anchored edges.
    pub fn set_margin(&mut self, horizontal: u16, vertical: u16) {
        let margin = (horizontal, vertical);
        if self.margin == margin {
            return;
        }
        self.margin = margin;
        self.stale = true;
        self.poke = true;
    }

    /// Show or hide the widget overlay. Hiding erases any painted cells on the
    /// next draw and stops pointer/scroll/keyboard capture and wakeups.
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.stale = true;
            self.poke = true;
        } else {
            self.pointer_reset();
            self.events.clear();
            self.stale = true;
            self.poke = self.painted.is_some();
        }
    }

    /// Whether the widget overlay is currently visible (ignoring temporary
    /// screen-policy suspension).
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Enqueue a crossterm [`Event`] directly for the next widget step.
    pub fn push_event(&mut self, event: Event) {
        self.events.push(event);
        self.poke = true;
    }

    /// Control whether this widget consumes keyboard input and bracketed
    /// pastes via [`Overlay::intercept_input`] while visible and active.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Whether this widget currently holds keyboard focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    fn select_screen(&mut self, cx: &Context<'_>) {
        self.viewport = Some((cx.cols, cx.rows));
        let suspend = !self.screen_policy.allows(cx.alternate, cx.support)
            || (self.screen_policy == WidgetScreenPolicy::LosslessOnly && !cx.lossless_restore);
        if suspend && !self.suspended {
            // Keep `self.painted` intact if it was not already cleared by
            // `hide()` so an in-place transition (such as `Full -> Partial`)
            // erases its cells on the next `draw()`.
            self.pointer_reset();
            self.events.clear();
            self.stale = true;
            self.poke = self.painted.is_some();
        } else if !suspend && self.suspended {
            self.stale = true;
            self.poke = true;
        }
        self.suspended = suspend;
    }

    // Use the current layout, not the last paint. A hotkey can open the
    // widget and deliver more keys in the same read, before the first draw.
    fn active(&self) -> bool {
        self.visible
            && !self.suspended
            && self
                .viewport
                .is_none_or(|(cols, rows)| self.place(cols, rows).is_some())
    }

    /// Cells kept free between the box and the anchored edges (default `(1, 0)`).
    /// The right margin also keeps the box out of the last column, where
    /// writing would make some terminals wrap.
    pub fn margin(mut self, horizontal: u16, vertical: u16) -> Self {
        self.margin = (horizontal, vertical);
        self
    }

    /// Turn shell activity into application messages.
    pub fn on_shell(mut self, map: impl FnMut(ShellEvent<'_>) -> Option<M> + 'static) -> Self {
        self.on_shell = Some(Box::new(map));
        self
    }

    pub fn state(&self) -> &S {
        self.runtime.state()
    }

    pub fn runtime(&self) -> &Runtime<S, M> {
        &self.runtime
    }

    pub fn runtime_mut(&mut self) -> &mut Runtime<S, M> {
        self.poke = true;
        &mut self.runtime
    }

    /// The box in zero-based cells for a viewport, or `None` if it does not fit.
    pub fn place(&self, cols: u16, rows: u16) -> Option<Area> {
        let Size { width, height } = self.size;
        let (mx, my) = self.margin;
        if width == 0 || height == 0 {
            return None;
        }
        let right = cols.checked_sub(width.checked_add(mx)?)?;
        let bottom = rows.checked_sub(height.checked_add(my)?)?;
        let (x, y) = match self.anchor {
            Anchor::TopLeft => (mx.min(right), my.min(bottom)),
            Anchor::TopRight => (right, my.min(bottom)),
            Anchor::BottomLeft => (mx.min(right), bottom),
            Anchor::BottomRight => (right, bottom),
            Anchor::Center => (
                ((cols - width) / 2).clamp(mx.min(right), right),
                ((rows - height) / 2).clamp(my.min(bottom), bottom),
            ),
            Anchor::At(x, y) => (x.min(right), y.min(bottom)),
        };
        Some(Area::new((x, y).into(), self.size))
    }

    fn paint(&self, area: Area, out: &mut Vec<u8>) -> io::Result<()> {
        use std::io::Write;
        let frame = self.runtime.frame();
        let width = usize::from(frame.size().width);
        for (y, row) in frame.content().chunks(width.max(1)).enumerate() {
            write!(
                out,
                "\x1b[{};{}H\x1b[0m",
                area.y() + y as u16 + 1,
                area.x() + 1
            )?;
            let mut pen = Style::default();
            for cell in row {
                if cell.is_occupied {
                    continue; // Covered by the wide grapheme before it.
                }
                let content = &cell.content;
                // Queue attributes only on transitions. Still use Stylized
                // for the symbol so tabs and grapheme clusters keep the
                // same rendering rules as the underlying frame.
                let style = if content.style == pen {
                    Style::default()
                } else {
                    if pen != Style::default() {
                        out.extend_from_slice(b"\x1b[0m");
                    }
                    pen = content.style;
                    pen
                };
                let symbol = if content.is_empty() || content.width() == 0 {
                    rsille_render::style::Stylized::space()
                } else {
                    content.clone()
                };
                symbol.with_style(style).queue(out)?;
            }
            out.extend_from_slice(b"\x1b[0m");
        }
        Ok(())
    }

    fn local(&self, pointer: &Pointer) -> Option<(u16, u16)> {
        let area = self.painted?;
        let x = pointer.col.checked_sub(1)?.checked_sub(area.x())?;
        let y = pointer.row.checked_sub(1)?.checked_sub(area.y())?;
        area.is_inside(x, y).then_some((x, y))
    }
}

// CUP/HVP parameters are one-based and an omitted component means 1.
fn absolute_position(params: &[u8]) -> Option<(u16, u16)> {
    fn coordinate(digits: &[u8]) -> Option<u16> {
        let mut value = 0u16;
        for &digit in digits {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value
                .checked_mul(10)?
                .checked_add(u16::from(digit - b'0'))?;
        }
        Some(value.saturating_sub(1))
    }

    let mut parts = params.split(|&b| b == b';');
    let y = coordinate(parts.next()?)?;
    let x = coordinate(parts.next().unwrap_or_default())?;
    parts.next().is_none().then_some((x, y))
}

// Prove disjointness only for absolute, single-width writes. Never guess
// the starting cursor, a glyph width, a pending wrap or a scrolling effect.
fn misses_widget(mut bytes: &[u8], area: Area, cols: u16, rows: u16) -> bool {
    let mut cursor = None;
    while !bytes.is_empty() {
        if let Some(csi) = bytes.strip_prefix(b"\x1b[") {
            let Some(end) = csi.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                return false;
            };
            let params = &csi[..end];
            match csi[end] {
                b'h' | b'l' if matches!(params, b"?2026" | b"?25") => {}
                b'm' if params
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(b, b';' | b':')) => {}
                b'H' | b'f' => {
                    let Some((x, y)) = absolute_position(params) else {
                        return false;
                    };
                    if x >= cols || y >= rows {
                        return false;
                    }
                    cursor = Some((x, y));
                }
                _ => return false,
            }
            bytes = &csi[end + 1..];
        } else {
            let Some((x, y)) = cursor else { return false };
            let n = bytes
                .iter()
                .take_while(|&&b| matches!(b, b' '..=b'~'))
                .count();
            // Leave one cell on either side for a straddling wide glyph.
            if n == 0 || n >= usize::from(cols - x) {
                return false;
            }
            let after = x + n as u16;
            if y >= area.y()
                && y < area.y() + area.height()
                && x <= area.x() + area.width()
                && after >= area.x()
            {
                return false;
            }
            cursor = Some((after, y));
            bytes = &bytes[n..];
        }
    }
    true
}

fn modifiers(button: u16) -> KeyModifiers {
    let mut modifiers = KeyModifiers::empty();
    for (bit, modifier) in [
        (4, KeyModifiers::SHIFT),
        (8, KeyModifiers::ALT),
        (16, KeyModifiers::CONTROL),
    ] {
        if button & bit != 0 {
            modifiers |= modifier;
        }
    }
    modifiers
}

impl<S, M: Send + 'static> Overlay for WidgetOverlay<S, M> {
    fn attach(&mut self, attach: &crate::Attach) -> io::Result<()> {
        self.viewport = Some((attach.cols, attach.rows));
        Ok(())
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        self.select_screen(cx);
        if !self.active() {
            if let Some(old) = self.painted.take() {
                cx.erase(old, out);
            }
            self.poke = false;
            return Ok(());
        }
        let events = std::mem::take(&mut self.events);
        let step = self.runtime.step(&events).map_err(io::Error::other)?;
        self.poke = false;
        let area = self.place(cx.cols, cx.rows);
        if area != self.painted {
            if let Some(old) = self.painted.take() {
                cx.erase(old, out);
            }
            self.stale = true;
        }
        if let Some(area) = area {
            let changed = step.rendered && self.runtime.frame().content() != self.shown;
            if self.stale || changed {
                self.shown.clear();
                self.shown.extend_from_slice(self.runtime.frame().content());
                self.paint(area, out)?;
                self.painted = Some(area);
                self.stale = false;
            }
        }
        Ok(())
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        if let (Some(bytes), Some(area)) = (cx.pending_output, self.painted) {
            if misses_widget(bytes, area, cx.cols, cx.rows) {
                return;
            }
        }
        if let Some(area) = self.painted.take() {
            cx.erase(area, out);
        }
        self.stale = true;
    }

    fn invalidate(&mut self) {
        self.stale = true;
    }

    fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        if !self.active() {
            return self.painted.is_some().then_some(now);
        }
        if self.poke || !self.events.is_empty() {
            return Some(now);
        }
        self.runtime.next_update_at()
    }

    fn hit(&self, pointer: &Pointer) -> bool {
        self.active() && self.local(pointer).is_some()
    }

    fn captures_scroll(&self, pointer: &Pointer) -> bool {
        self.hit(pointer)
    }

    fn bounds(&self) -> Option<Area> {
        self.painted
    }

    fn pointer(&mut self, pointer: Pointer) {
        if !self.active() {
            return;
        }
        let inside = self.local(&pointer);
        if self.drag_title && pointer.kind == MouseKind::LeftPress {
            self.drag_column = inside.and_then(|(x, y)| (y == 0).then_some(x));
            if self.drag_column.is_some() {
                return;
            }
        }
        if let Some(x) = self.drag_column {
            if matches!(pointer.kind, MouseKind::LeftDrag | MouseKind::LeftRelease) {
                self.anchor = Anchor::At(
                    pointer.col.saturating_sub(1).saturating_sub(x),
                    pointer.row.saturating_sub(1),
                );
                self.poke = true;
                if pointer.kind == MouseKind::LeftRelease {
                    self.drag_column = None;
                }
                return;
            }
        }
        let Some(area) = self.painted else { return };
        let kind = match pointer.kind {
            MouseKind::LeftPress => MouseEventKind::Down(MouseButton::Left),
            MouseKind::LeftDrag => MouseEventKind::Drag(MouseButton::Left),
            MouseKind::LeftRelease => MouseEventKind::Up(MouseButton::Left),
            MouseKind::RightPress => MouseEventKind::Down(MouseButton::Right),
            MouseKind::Motion => MouseEventKind::Moved,
            MouseKind::Other => match pointer.scroll() {
                Some(-1) => MouseEventKind::ScrollUp,
                Some(_) => MouseEventKind::ScrollDown,
                None => match pointer.horizontal_scroll() {
                    Some(-1) => MouseEventKind::ScrollLeft,
                    Some(_) => MouseEventKind::ScrollRight,
                    None => return,
                },
            },
        };
        let hover = matches!(kind, MouseEventKind::Moved);
        let (column, row) = match inside {
            Some(cell) => cell,
            // Tell the widgets the pointer left; keep a drag pinned to the edge.
            None if hover && self.hovered => (area.width(), area.height()),
            None if !hover && !matches!(kind, MouseEventKind::Down(_)) => {
                let x =
                    (pointer.col.saturating_sub(1)).clamp(area.x(), area.x() + area.width() - 1);
                let y =
                    (pointer.row.saturating_sub(1)).clamp(area.y(), area.y() + area.height() - 1);
                (x - area.x(), y - area.y())
            }
            None => return,
        };
        if hover {
            self.hovered = inside.is_some();
        }
        self.events.push(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: modifiers(pointer.button),
        }));
    }

    fn pointer_reset(&mut self) {
        self.drag_column = None;
        if self.hovered {
            self.hovered = false;
            self.events.push(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: self.size.width,
                row: self.size.height,
                modifiers: KeyModifiers::empty(),
            }));
        }
    }

    fn intercept_input(
        &mut self,
        input: InputChunk<'_>,
        cx: &InputContext<'_>,
        forward: &mut Vec<u8>,
    ) {
        if !self.focused || !self.active() || !self.screen_policy.allows(cx.alternate, cx.support) {
            forward.extend_from_slice(input.raw);
            return;
        }
        if cx.in_paste {
            if !input.raw.is_empty() {
                let text = String::from_utf8_lossy(input.raw).into_owned();
                self.events.push(Event::Paste(text));
                self.poke = true;
            }
            return;
        }
        if let Some(key) = input.key {
            self.events.push(Event::Key(key));
            self.poke = true;
        }
    }

    fn focus_reset(&mut self) {
        self.focused = false;
    }

    fn output(&mut self, _bytes: &[u8], cx: &mut Context<'_>) {
        // Mouse or keyboard input can arrive between a screen/support change and the next draw.
        self.select_screen(cx);
        // Text sessions have already called hide() for possible damage.
        // Kitty keeps placements live on the alternate screen instead.
        if cx.graphics == crate::Graphics::Kitty && cx.alternate && self.visible && !self.suspended
        {
            self.stale = true;
        }
    }

    fn shell(&mut self, event: ShellEvent<'_>) {
        if let Some(message) = self.on_shell.as_mut().and_then(|map| map(event)) {
            // The receiver lives in the runtime, so sending cannot fail while it exists.
            let _ = self.runtime.handle().send(message);
            self.poke = true;
        }
    }

    fn resized(&mut self, cols: u16, rows: u16) {
        self.viewport = Some((cols, rows));
        self.pointer_reset();
        self.stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_tui::prelude::{button, label, App};

    fn counter() -> WidgetOverlay<u32, ()> {
        let app = App::new(0u32)
            .update(|count: &mut u32, (): (), _ctx| *count += 1)
            .view(|count: &u32| button(format!("n={count}")).on_click(|| ()))
            .build();
        WidgetOverlay::new(app, (8, 1))
    }

    fn draw(overlay: &mut impl Overlay, screen: &mut Option<crate::Screen>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cx = Context::new(Instant::now(), 20, 5, screen);
        overlay.draw(&mut cx, &mut out).unwrap();
        out
    }

    fn click(col: u16, row: u16) -> Pointer {
        Pointer {
            kind: MouseKind::LeftPress,
            col,
            row,
            pixel: None,
            button: 0,
        }
    }

    #[test]
    fn only_proven_disjoint_writes_skip_widget_repair() {
        let area = Area::new((5, 2).into(), (6, 2).into());
        let misses = |b: &[u8]| misses_widget(b, area, 20, 5);
        assert!(misses(b"\x1b[?2026h\x1b[1;1H42\x1b[?2026l"));
        assert!(misses(b"\x1b[3;1H123\x1b[31m4\x1b[0m\x1b[4;13f123"));
        for seq in [
            b"unknown cursor".as_slice(),
            b"\x1b[3;6Hx",
            b"\x1b[4;11Hx",
            b"\x1b[3;1H12345",
            b"\x1b[3;12Hx",
            b"\x1b[1;18Hwrap",
            b"\x1b[1;1H42\x1b[3;9Hx",
            b"\x1b[1;1H42\n",
            b"\x1b[2J",
            b"\x1b[?1049h",
            b"\x1b[?6h",
            b"\x1b[5;1H\x1b[S",
            b"\x1b[2;",
            b"\x1b[99999;999H",
            "\x1b[1;1H中".as_bytes(),
        ] {
            assert!(!misses(seq), "{seq:?}");
        }
    }

    #[test]
    fn painted_style_runs_do_not_repeat_sgr_for_each_cell() {
        use rsille_tui::prelude::Color;
        let app = App::new(())
            .update(|_, (), _| {})
            .view(|_| label("xy中文abcdef").fg(Color::Cyan).bold())
            .build();
        let mut overlay = WidgetOverlay::new(app, (12, 1)).margin(0, 0);
        let bytes = draw(&mut overlay, &mut None);
        let wire = String::from_utf8(bytes.clone()).unwrap();
        assert!(wire.contains("xy中文abcdef"), "{wire:?}");
        let mut screen = crate::Screen::new(5, 20, (1, 1)).unwrap();
        screen.feed(&bytes);
        for col in [8, 9, 10, 12, 14, 19] {
            assert!(screen.grid().cell(4, col).unwrap().bold());
        }
    }

    #[test]
    fn places_the_box_inside_the_margins_or_not_at_all() {
        let overlay = counter();
        assert_eq!(
            overlay.place(20, 5),
            Some(Area::new((11, 4).into(), (8, 1).into()))
        );
        let top = counter().anchor(Anchor::TopLeft).margin(2, 1);
        assert_eq!(
            top.place(20, 5),
            Some(Area::new((2, 1).into(), (8, 1).into()))
        );
        let at = counter().anchor(Anchor::At(100, 100));
        assert_eq!(at.place(20, 5).unwrap().pos(), (11, 4).into());
        assert_eq!(counter().place(8, 5), None);
    }

    #[test]
    fn clicks_inside_the_box_reach_the_widget_and_repaint_it() {
        let mut overlay = counter();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let mut grid = crate::Screen::new(5, 20, (1, 1)).unwrap();
        grid.feed(&draw(&mut overlay, &mut screen));
        assert!(grid.grid().contents().contains("n=0"));
        assert!(!overlay.hit(&click(1, 1)));
        let inside = click(13, 5);
        assert!(overlay.hit(&inside));
        overlay.pointer(inside);
        assert!(overlay.wake_at(Instant::now()).is_some());
        grid.feed(&draw(&mut overlay, &mut screen));
        assert_eq!(*overlay.state(), 1);
        assert!(grid.grid().contents().contains("n=1"));
        // Nothing changed: no bytes.
        assert!(draw(&mut overlay, &mut screen).is_empty());
    }

    #[test]
    fn dragging_the_title_restores_the_old_area_and_moves_the_hit_target() {
        let mut overlay = counter().draggable_title();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let mut grid = crate::Screen::new(5, 20, (1, 1)).unwrap();
        let background = b"\x1b[5;12Horiginal";
        screen.as_mut().unwrap().feed(background);
        grid.feed(background);
        grid.feed(&draw(&mut overlay, &mut screen));
        overlay.pointer(click(14, 5));
        overlay.pointer(Pointer {
            kind: MouseKind::LeftDrag,
            ..click(4, 2)
        });
        overlay.pointer(Pointer {
            kind: MouseKind::LeftRelease,
            ..click(4, 2)
        });
        grid.feed(&draw(&mut overlay, &mut screen));
        assert_eq!(grid.grid().contents_between(4, 11, 4, 19), "original");
        assert!(grid.grid().contents_between(1, 1, 1, 9).contains("n=0"));
        assert!(overlay.hit(&click(4, 2)));
        assert!(!overlay.hit(&click(14, 5)));
    }

    #[test]
    fn hiding_restores_the_child_text_under_the_box() {
        let mut overlay = counter();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let shell = b"\x1b[5;1Hthe quick brown fox!";
        screen.as_mut().unwrap().feed(shell);
        let mut grid = crate::Screen::new(5, 20, (1, 1)).unwrap();
        grid.feed(shell);
        let before = grid.grid().contents();
        grid.feed(&draw(&mut overlay, &mut screen));
        assert_ne!(grid.grid().contents(), before);
        let mut out = Vec::new();
        overlay.hide(
            &mut Context::new(Instant::now(), 20, 5, &mut screen),
            &mut out,
        );
        grid.feed(&out);
        assert_eq!(grid.grid().contents(), before);
        // A hidden box repaints fully on the next draw.
        assert!(!draw(&mut overlay, &mut screen).is_empty());
    }

    #[test]
    fn shell_events_become_messages() {
        let app = App::new(Vec::<String>::new())
            .update(|log: &mut Vec<String>, line: String, _ctx| log.push(line))
            .view(|log: &Vec<String>| label(log.join(",")))
            .build();
        let mut overlay = WidgetOverlay::new(app, (10, 1)).on_shell(|event| match event {
            ShellEvent::Exec(line) => Some(line.to_owned()),
            _ => None,
        });
        overlay.shell(ShellEvent::Prompt);
        overlay.shell(ShellEvent::Exec("ls"));
        draw(&mut overlay, &mut None);
        assert_eq!(overlay.state(), &["ls"]);
    }

    #[test]
    fn widget_captures_scroll_when_active_and_forwards_horizontal_scroll() {
        let mut overlay = counter().primary_screen_only();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let wheel = |col, row, button| Pointer {
            kind: MouseKind::Other,
            col,
            row,
            pixel: None,
            button,
        };
        // Not painted yet.
        assert!(!overlay.captures_scroll(&wheel(13, 5, 64)));
        draw(&mut overlay, &mut screen);
        assert!(overlay.captures_scroll(&wheel(13, 5, 64)));
        assert!(overlay.captures_scroll(&wheel(13, 5, 66)));
        assert!(!overlay.captures_scroll(&wheel(1, 1, 64)));

        overlay.pointer(wheel(13, 5, 66));
        overlay.pointer(wheel(13, 5, 67));
        assert!(matches!(
            overlay.events.as_slice(),
            [
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollLeft,
                    ..
                }),
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollRight,
                    ..
                })
            ]
        ));

        // Suspended on alternate screen: captures_scroll returns false.
        let mut alt_cx = Context::new(Instant::now(), 20, 5, &mut screen);
        alt_cx.alternate = true;
        alt_cx.support = ScreenSupport::Full;
        overlay.output(b"\x1b[?1049h", &mut alt_cx);
        assert!(!overlay.captures_scroll(&wheel(13, 5, 64)));
    }

    #[test]
    fn center_anchor_places_and_clamps_within_margins() {
        let centered = counter().anchor(Anchor::Center);
        // cols=20, width=8, mx=1 => right=11, (20-8)/2 = 6; rows=5, height=1, my=0 => (5-1)/2 = 2
        assert_eq!(
            centered.place(20, 5),
            Some(Area::new((6, 2).into(), (8, 1).into()))
        );
        // Tight viewport: cols=9, width=8, mx=1 => right=0, clamped to 0 so last column stays free.
        assert_eq!(
            centered.place(9, 3),
            Some(Area::new((0, 1).into(), (8, 1).into()))
        );
        // Large margin clamps to `right`.
        let wide_margin = counter().anchor(Anchor::Center).margin(10, 2);
        // cols=20, width=8, mx=10 => right=2; rows=5, height=1, my=2 => bottom=2
        assert_eq!(
            wide_margin.place(20, 5),
            Some(Area::new((2, 2).into(), (8, 1).into()))
        );
        assert_eq!(centered.place(8, 5), None);
    }

    #[test]
    fn dynamic_size_anchor_and_margin_erase_old_area_and_update_bounds() {
        let mut overlay = counter();
        let mut screen = crate::Screen::new(6, 24, (1, 1));
        let mut grid = crate::Screen::new(6, 24, (1, 1)).unwrap();
        let background = b"\x1b[6;1H0123456789abcdefghijklmn\x1b[3;1HABCDEFGHIJKLMNOPQRSTUVWX";
        screen.as_mut().unwrap().feed(background);
        grid.feed(background);

        assert_eq!(overlay.bounds(), None);
        let mut out = Vec::new();
        {
            let mut cx = Context::new(Instant::now(), 24, 6, &mut screen);
            overlay.draw(&mut cx, &mut out).unwrap();
        }
        grid.feed(&out);
        // Default BottomRight with margin (1, 0) on 24x6 for 8x1 => x=15, y=5
        assert_eq!(
            overlay.bounds(),
            Some(Area::new((15, 5).into(), (8, 1).into()))
        );
        assert_eq!(overlay.size(), (8, 1));

        // Verify `&mut O` forwards `bounds()`.
        let overlay_ref: &mut dyn Overlay = &mut overlay;
        assert_eq!(
            overlay_ref.bounds(),
            Some(Area::new((15, 5).into(), (8, 1).into()))
        );

        // Queue a stale mouse event before resizing to ensure `set_size` drops it.
        overlay.pointer(click(17, 6));
        assert!(!overlay.events.is_empty());

        // Shrink and move to Center with updated margin.
        overlay.set_size((6, 1));
        assert_eq!(overlay.size(), (6, 1));
        assert!(overlay.events.is_empty());
        overlay.set_anchor(Anchor::Center);
        overlay.set_margin(2, 1);
        assert!(overlay.wake_at(Instant::now()).is_some());

        out.clear();
        {
            let mut cx = Context::new(Instant::now(), 24, 6, &mut screen);
            overlay.draw(&mut cx, &mut out).unwrap();
        }
        grid.feed(&out);

        // Old BottomRight cells are losslessly restored.
        assert_eq!(grid.grid().contents_between(5, 15, 5, 23), "fghijklm");
        // New Center box is painted and tracked in `bounds()`.
        let new_area = overlay.bounds().unwrap();
        assert_eq!(new_area, Area::new((9, 2).into(), (6, 1).into()));
        assert!(grid.grid().contents_between(2, 9, 2, 15).contains("n=0"));
        assert_eq!(*overlay.state(), 0); // Dropped mouse click did not trigger button.
    }

    #[test]
    fn set_visible_false_erases_without_spinning_and_disables_hits() {
        let mut overlay = counter();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let mut grid = crate::Screen::new(5, 20, (1, 1)).unwrap();
        let shell = b"\x1b[5;1Hthe quick brown fox!";
        screen.as_mut().unwrap().feed(shell);
        grid.feed(shell);
        let before = grid.grid().contents();

        assert!(overlay.is_visible());
        grid.feed(&draw(&mut overlay, &mut screen));
        assert!(overlay.bounds().is_some());
        assert_ne!(grid.grid().contents(), before);

        // Hover the widget so `pointer_reset()` will synthesize a `Moved` event.
        overlay.pointer(Pointer {
            kind: MouseKind::Motion,
            col: 13,
            row: 5,
            pixel: None,
            button: 35,
        });
        assert!(overlay.hovered);

        overlay.set_visible(false);
        assert!(!overlay.is_visible());
        assert!(!overlay.hit(&click(13, 5)));
        assert!(!overlay.captures_scroll(&Pointer {
            kind: MouseKind::Other,
            col: 13,
            row: 5,
            pixel: None,
            button: 64,
        }));
        // Must wake once to erase the still-painted rectangle.
        assert!(overlay.wake_at(Instant::now()).is_some());

        grid.feed(&draw(&mut overlay, &mut screen));
        assert_eq!(grid.grid().contents(), before);
        assert_eq!(overlay.bounds(), None);
        // Once erased, no synthetic event or poke remains; wake_at stops completely.
        assert_eq!(overlay.wake_at(Instant::now()), None);
        assert!(draw(&mut overlay, &mut screen).is_empty());

        // Showing again wakes and repaints.
        overlay.set_visible(true);
        assert!(overlay.is_visible());
        assert!(overlay.wake_at(Instant::now()).is_some());
        grid.feed(&draw(&mut overlay, &mut screen));
        assert!(overlay.bounds().is_some());
        assert!(grid.grid().contents().contains("n=0"));
    }

    #[test]
    fn unfittable_widget_yields_keys_paste_and_pointer_until_it_fits() {
        use crossterm::event::{KeyCode, KeyEvent};
        let mut overlay = counter();
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        overlay.set_focused(true);
        draw(&mut overlay, &mut screen);
        let pointer = click(13, 5);
        assert!(overlay.hit(&pointer));
        let key = InputChunk {
            key: Some(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            raw: b"x",
        };
        let mut cx = InputContext::new();
        let mut forwarded = Vec::new();
        overlay.resized(8, 5); // Width 8 plus the right margin no longer fits.
        assert!(!overlay.hit(&pointer));
        overlay.intercept_input(key, &cx, &mut forwarded);
        let mut out = Vec::new();
        overlay
            .draw(
                &mut Context::new(Instant::now(), 8, 5, &mut screen),
                &mut out,
            )
            .unwrap();
        assert_eq!(overlay.bounds(), None);
        cx.in_paste = true;
        overlay.intercept_input(
            InputChunk {
                raw: b"paste",
                key: None,
            },
            &cx,
            &mut forwarded,
        );
        assert_eq!(forwarded, b"xpaste");
        assert_eq!(overlay.wake_at(Instant::now()), None);
        // Re-opening and typing in one read must work even before a paint.
        overlay.resized(20, 5);
        overlay.set_visible(false);
        overlay.set_visible(true);
        cx.in_paste = false;
        forwarded.clear();
        overlay.intercept_input(key, &cx, &mut forwarded);
        assert!(forwarded.is_empty());
        overlay.set_size((21, 2));
        overlay.intercept_input(key, &cx, &mut forwarded);
        assert_eq!(forwarded, b"x");
    }

    #[test]
    fn lossless_only_requires_restoration_even_on_primary_or_kitty_screens() {
        for support in [ScreenSupport::Primary, ScreenSupport::Full] {
            let mut overlay = counter().screen_policy(WidgetScreenPolicy::LosslessOnly);
            overlay.set_focused(true);
            let mut screen = None;
            let mut cx = Context::new(Instant::now(), 20, 5, &mut screen);
            cx.alternate = support == ScreenSupport::Full;
            cx.support = support;
            let mut input = InputContext::new();
            input.alternate = cx.alternate;
            input.support = support;
            overlay.output(b"child", &mut cx);
            let mut out = Vec::new();
            overlay.draw(&mut cx, &mut out).unwrap();
            assert!(out.is_empty());
            assert_eq!(overlay.bounds(), None);
            assert!(!overlay.hit(&click(13, 5)));
            overlay.intercept_input(
                InputChunk {
                    raw: b"x",
                    key: None,
                },
                &input,
                &mut out,
            );
            assert_eq!(out, b"x");
            assert_eq!(overlay.wake_at(Instant::now()), None);
        }
    }

    #[test]
    fn lossless_only_policy_erases_in_place_on_full_to_partial_without_hide() {
        let mut overlay = counter().screen_policy(WidgetScreenPolicy::LosslessOnly);
        let mut screen = crate::Screen::new(5, 20, (1, 1));
        let mut grid = crate::Screen::new(5, 20, (1, 1)).unwrap();
        let alt_text = b"\x1b[5;1Hpi-agent status line";
        screen.as_mut().unwrap().feed(alt_text);
        grid.feed(alt_text);
        let before = grid.grid().contents();

        // Alternate screen with `Full` support and hidden hardware cursor (Pi/Claude normal state):
        // must draw normally under `LosslessOnly`.
        let mut out = Vec::new();
        {
            let mut cx = Context::new(Instant::now(), 20, 5, &mut screen);
            cx.alternate = true;
            cx.support = ScreenSupport::Full;
            cx.cursor_visible = false;
            cx.lossless_restore = true;
            overlay.draw(&mut cx, &mut out).unwrap();
        }
        grid.feed(&out);
        assert!(overlay.bounds().is_some());
        assert!(grid.grid().contents().contains("n=0"));

        // In-place `Full -> Partial` transition (no prior `hide()`):
        // output() suspends, hit/captures_scroll immediately turn false, wake_at wakes to erase.
        {
            let mut cx = Context::new(Instant::now(), 20, 5, &mut screen);
            cx.alternate = true;
            cx.support = ScreenSupport::Partial;
            cx.lossless_restore = false;
            overlay.output(b"\x1b[4:3m", &mut cx);
        }
        assert!(!overlay.hit(&click(13, 5)));
        assert!(overlay.wake_at(Instant::now()).is_some());

        // Next `draw()` explicitly erases the painted rectangle with zero ghosting.
        out.clear();
        {
            let mut cx = Context::new(Instant::now(), 20, 5, &mut screen);
            cx.alternate = true;
            cx.support = ScreenSupport::Partial;
            cx.lossless_restore = false;
            overlay.draw(&mut cx, &mut out).unwrap();
        }
        grid.feed(&out);
        assert_eq!(grid.grid().contents(), before);
        assert_eq!(overlay.bounds(), None);
        assert_eq!(overlay.wake_at(Instant::now()), None);

        // Returning to `Full` resumes drawing cleanly.
        out.clear();
        {
            let mut cx = Context::new(Instant::now(), 20, 5, &mut screen);
            cx.alternate = true;
            cx.support = ScreenSupport::Full;
            cx.lossless_restore = true;
            overlay.draw(&mut cx, &mut out).unwrap();
        }
        grid.feed(&out);
        assert!(overlay.bounds().is_some());
        assert!(grid.grid().contents().contains("n=0"));
    }

    #[test]
    fn focused_widget_consumes_decoded_keys_paste_and_releases_on_focus_reset() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
        use rsille_tui::prelude::text_input;

        let app = App::new(String::new())
            .update(|value: &mut String, next: String, _ctx| *value = next)
            .view(|value: &String| text_input().value(value.as_str()).on_change(|v| v))
            .build();
        let mut overlay = WidgetOverlay::new(app, (14, 3));
        let mut screen = crate::Screen::new(6, 20, (1, 1));
        // Initial draw renders the text_input and lets us focus it via click.
        draw(&mut overlay, &mut screen);
        let bounds = overlay.bounds().unwrap();
        overlay.pointer(click(bounds.x() + 2, bounds.y() + 2));
        draw(&mut overlay, &mut screen);

        let cx = InputContext::new();

        // Unfocused: input passes through to child untouched.
        assert!(!overlay.is_focused());
        let mut forward = Vec::new();
        overlay.intercept_input(
            InputChunk {
                raw: b"a",
                key: Some(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            },
            &cx,
            &mut forward,
        );
        assert_eq!(forward, b"a");
        draw(&mut overlay, &mut screen);
        assert_eq!(overlay.state(), "");

        // Focused: Press, Release, and Paste are all consumed (not forwarded) and drive the widget.
        overlay.set_focused(true);
        assert!(overlay.is_focused());

        forward.clear();
        overlay.intercept_input(
            InputChunk {
                raw: b"h",
                key: Some(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());

        // Kitty/Win32 key release is also consumed so it never leaks to the child.
        let mut release = KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        overlay.intercept_input(
            InputChunk {
                raw: b"\x1b[104;1:3u",
                key: Some(release),
            },
            &cx,
            &mut forward,
        );
        assert!(forward.is_empty());

        // Bracketed paste converts to Event::Paste and is consumed.
        let mut paste_cx = InputContext::new();
        paste_cx.in_paste = true;
        overlay.intercept_input(
            InputChunk {
                raw: b"ello",
                key: None,
            },
            &paste_cx,
            &mut forward,
        );
        assert!(forward.is_empty());

        draw(&mut overlay, &mut screen);
        assert_eq!(overlay.state(), "hello");

        // `push_event` wakes and delivers events directly.
        overlay.push_event(Event::Key(KeyEvent::new(
            KeyCode::Char('!'),
            KeyModifiers::NONE,
        )));
        assert!(overlay.wake_at(Instant::now()).is_some());
        draw(&mut overlay, &mut screen);
        assert_eq!(overlay.state(), "hello!");

        // Hidden widget does not intercept keys even while `is_focused()` is true.
        overlay.set_visible(false);
        forward.clear();
        overlay.intercept_input(
            InputChunk {
                raw: b"z",
                key: Some(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)),
            },
            &cx,
            &mut forward,
        );
        assert_eq!(forward, b"z");
        overlay.set_visible(true);

        // `focus_reset()` clears focus so subsequent keys forward to child again.
        overlay.focus_reset();
        assert!(!overlay.is_focused());
        forward.clear();
        overlay.intercept_input(
            InputChunk {
                raw: b"q",
                key: Some(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            },
            &cx,
            &mut forward,
        );
        assert_eq!(forward, b"q");
    }
}
