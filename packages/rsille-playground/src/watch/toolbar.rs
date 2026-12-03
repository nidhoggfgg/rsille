use super::player::{PlaybackTime, WATCH_WIDTHS};
use rsille::render::{
    area::{Area, Size},
    buffer::{Buffer, Cell},
};
use rsille::tui::prelude::*;
use rsille_overlay::{MouseKind, Pointer};
use std::{io, sync::mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Smaller,
    Larger,
    Fold,
    Seek(u32),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Opening,
    Expanded,
    Folded,
    Failed,
}

impl Mode {
    pub fn height(self, viewport: Size) -> u16 {
        if self != Self::Expanded {
            return 1;
        }
        match (viewport.width, viewport.height) {
            (28.., 14..) => 4,
            (_, 3..) => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct View {
    size: Size,
    mode: Mode,
    time: PlaybackTime,
    spinner: usize,
    zoom: usize,
}

impl View {
    fn inset(self) -> u16 {
        u16::from(self.size.height == 4)
    }

    fn inner_width(self) -> u16 {
        self.size.width.saturating_sub(2 * self.inset())
    }

    fn target(self, col: i32) -> u32 {
        let last = u32::from(self.inner_width().saturating_sub(1)).max(1);
        let col = (col - i32::from(self.inset())).clamp(0, last as i32) as u64;
        // The last cell seeks inside the file so a paused scrub doesn't trigger EOF.
        ((col * u64::from(self.time.duration_ms) / u64::from(last)) as u32)
            .min(self.time.duration_ms.saturating_sub(1))
    }
}

#[derive(Default)]
struct State {
    view: View,
    preview_ms: Option<u32>,
}

enum Msg {
    Show(View),
    Button(Action),
    Drag(DragEvent),
}

fn timestamp(ms: u32) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn action_button(text: &str, variant: ButtonVariant, action: Action) -> Button<Msg> {
    button(text)
        .variant(variant)
        .focusable(false)
        .on_click(move || Msg::Button(action))
}

fn view(state: &State) -> Panel<Msg> {
    let v = state.view;
    let surface = panel().borderless().padding(Padding::uniform(0));
    match v.mode {
        Mode::Opening => {
            return surface.child(loading_indicator().frame(v.spinner).label("Opening video"))
        }
        Mode::Failed => return surface.child(label("Video failed · check mpv")),
        Mode::Folded => {
            return surface.child(action_button(
                if v.size.width >= 9 {
                    "▸ Watch"
                } else {
                    "▸"
                },
                ButtonVariant::Primary,
                Action::Fold,
            ))
        }
        Mode::Expanded => {}
    }

    let width = v.inner_width();
    let position = state.preview_ms.unwrap_or(v.time.position_ms);
    let mut actions = grid().rows("1");
    let roomy = width >= 28;
    if width < 3 {
        actions = actions.child(action_button("▴", ButtonVariant::Primary, Action::Fold));
    } else {
        if roomy {
            let clock = if v.time.duration_ms == 0 {
                "–:––".to_owned()
            } else {
                let elapsed = timestamp(position);
                let total = timestamp(v.time.duration_ms);
                let separator = if width >= 34 { " / " } else { "/" };
                let both = format!("{elapsed}{separator}{total}");
                // Three native buttons and the gaps use 21 columns.
                if both.len() + 21 <= usize::from(width) {
                    both
                } else {
                    elapsed
                }
            };
            actions = actions
                .columns("1fr auto auto auto")
                .gap_column(1)
                .child(label(clock));
        } else {
            actions = actions.columns("1fr 1fr 1fr");
        }
        for (text, variant, action, disabled) in [
            ("−", ButtonVariant::Secondary, Action::Smaller, v.zoom == 0),
            (
                "+",
                ButtonVariant::Secondary,
                Action::Larger,
                v.zoom + 1 >= WATCH_WIDTHS.len(),
            ),
            (
                if roomy { "Fold" } else { "▴" },
                ButtonVariant::Primary,
                Action::Fold,
                false,
            ),
        ] {
            let control = action_button(text, variant, action).disabled(disabled);
            actions = if roomy {
                actions.child(control)
            } else {
                actions.child(grid().child(control))
            };
        }
    }
    let surface = if v.inset() > 0 {
        surface.border(BorderStyle::Rounded)
    } else {
        surface
    };
    let surface = surface.child(actions);
    if v.size.height < 2 {
        return surface;
    }
    let bar = progress_bar(f64::from(position) / f64::from(v.time.duration_ms.max(1)))
        .width(width)
        .variant(ProgressBarVariant::Block);
    surface.child(
        drag_region(bar)
            .key("seek")
            .axis(DragAxis::Horizontal)
            .disabled(v.time.duration_ms == 0)
            .threshold_cells(0)
            .on_drag(Msg::Drag),
    )
}

pub(super) struct Toolbar {
    runtime: Runtime<State, Msg>,
    pub actions: mpsc::Receiver<Action>,
    events: Vec<Event>,
    grab: Option<Area>,
    cells: Vec<Cell>,
    hovered: bool,
}

impl Toolbar {
    pub fn new() -> Self {
        let (tx, actions) = mpsc::channel();
        let runtime = App::new(State::default())
            .with_theme(Theme::tokyo_night())
            .update(move |state: &mut State, msg, _| match msg {
                Msg::Show(v) => state.view = v,
                Msg::Button(action) => {
                    let _ = tx.send(action);
                }
                Msg::Drag(DragEvent::Begin(d) | DragEvent::Update(d)) => {
                    state.preview_ms = Some(state.view.target(d.position.x));
                }
                Msg::Drag(DragEvent::End(d)) => {
                    if state.preview_ms.take().is_some() && state.view.time.duration_ms > 0 {
                        let _ = tx.send(Action::Seek(state.view.target(d.position.x)));
                    }
                }
                Msg::Drag(DragEvent::Cancel(_)) => state.preview_ms = None,
            })
            .view(view)
            .build();
        Self {
            runtime,
            actions,
            events: vec![],
            grab: None,
            cells: vec![],
            hovered: false,
        }
    }

    pub fn area(viewport: Size, picture_cols: u16, mode: Mode) -> Area {
        let width = viewport.width.min(match mode {
            Mode::Opening => 20,
            Mode::Failed => 26,
            Mode::Folded => 11,
            Mode::Expanded => picture_cols.clamp(32, 120),
        });
        Area::new(
            (viewport.width - width, 0).into(),
            (width, mode.height(viewport)).into(),
        )
    }

    pub fn render(
        &mut self,
        size: Size,
        mode: Mode,
        time: PlaybackTime,
        spinner: usize,
        zoom: usize,
    ) -> io::Result<Option<&Buffer>> {
        let previous = self.runtime.state().view;
        // Keep playhead updates independent from the video frame rate.
        let time = PlaybackTime {
            position_ms: time.position_ms / 250 * 250,
            ..time
        };
        let v = View {
            zoom,
            size,
            mode,
            spinner,
            time,
        };
        if v == previous && self.events.is_empty() && self.runtime.next_update_at().is_none() {
            return Ok(None);
        }
        if v != previous {
            if size != previous.size || mode != previous.mode {
                self.cancel();
                self.runtime.resize(size);
            }
            self.runtime
                .handle()
                .send(Msg::Show(v))
                .map_err(io::Error::other)?;
        }
        let step = self.runtime.step(&self.events).map_err(io::Error::other)?;
        self.events.clear();
        let cells = self.runtime.frame().content();
        if !step.rendered || self.cells == cells {
            return Ok(None);
        }
        self.cells.clear();
        self.cells.extend_from_slice(cells);
        Ok(Some(self.runtime.frame()))
    }

    pub fn pointer(&mut self, p: Pointer, area: Option<Area>) -> bool {
        let inside = area.filter(|a| {
            p.col > a.x()
                && p.col <= a.x() + a.width()
                && p.row > a.y()
                && p.row <= a.y() + a.height()
        });
        let (kind, a) = match p.kind {
            MouseKind::LeftPress if inside.is_some() => {
                self.grab = inside;
                (MouseEventKind::Down(MouseButton::Left), inside)
            }
            MouseKind::LeftDrag => (MouseEventKind::Drag(MouseButton::Left), self.grab),
            MouseKind::LeftRelease => (MouseEventKind::Up(MouseButton::Left), self.grab),
            MouseKind::Motion if p.is_hover() && (inside.is_some() || self.hovered) => {
                self.hovered = inside.is_some();
                (MouseEventKind::Moved, area)
            }
            _ => return false,
        };
        let Some(a) = a else {
            return false;
        };
        let (column, row) = if kind == MouseEventKind::Moved && inside.is_none() {
            (a.width(), a.height())
        } else {
            (
                p.col.saturating_sub(a.x() + 1).min(a.width() - 1),
                p.row.saturating_sub(a.y() + 1).min(a.height() - 1),
            )
        };
        self.events.push(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        if p.kind == MouseKind::LeftRelease {
            self.grab = None;
        }
        true
    }

    pub fn cancel(&mut self) {
        self.hovered = false;
        self.grab = None;
        self.events.clear();
        self.events.push(Event::FocusLost);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse(kind: MouseKind, col: u16, row: u16) -> Pointer {
        Pointer {
            kind,
            col,
            row,
            button: 0,
            pixel: None,
        }
    }

    #[test]
    fn scrub_previews_then_seeks_once_on_release_outside_the_toolbar() {
        let mut bar = Toolbar::new();
        let area = Toolbar::area((100, 36).into(), 32, Mode::Expanded);
        let time = PlaybackTime {
            position_ms: 5000,
            duration_ms: 60000,
        };
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert!(bar.pointer(mouse(MouseKind::LeftPress, 80, 3), Some(area)));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, Some(60000 * 10 / 29));
        assert!(bar.pointer(mouse(MouseKind::LeftDrag, 61, 7), None));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, Some(0));
        assert!(bar.actions.try_recv().is_err());
        assert!(bar.pointer(mouse(MouseKind::LeftRelease, 61, 7), None));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.actions.try_recv().unwrap(), Action::Seek(0));
        assert!(bar.actions.try_recv().is_err());
        assert_eq!(bar.runtime.state().preview_ms, None);
    }

    #[test]
    fn compact_panel_keeps_zoom_limits_and_the_restore_button_clickable() {
        let mut bar = Toolbar::new();
        let screen = (15, 6).into();
        let area = Toolbar::area(screen, 32, Mode::Expanded);
        assert_eq!(area.height(), 2);
        let time = PlaybackTime::default();
        bar.render(area.size(), Mode::Expanded, time, 0, 0).unwrap();
        for (col, expected) in [
            (3, None),
            (8, Some(Action::Larger)),
            (13, Some(Action::Fold)),
        ] {
            bar.pointer(mouse(MouseKind::LeftPress, col, 1), Some(area));
            bar.pointer(mouse(MouseKind::LeftRelease, col, 1), None);
            bar.render(area.size(), Mode::Expanded, time, 0, 0).unwrap();
            assert_eq!(bar.actions.try_recv().ok(), expected);
        }
        let tab = Toolbar::area(screen, 32, Mode::Folded);
        assert_eq!(tab.height(), 1);
        bar.render(tab.size(), Mode::Folded, time, 0, 0).unwrap();
        bar.pointer(mouse(MouseKind::LeftPress, 10, 1), Some(tab));
        bar.render(tab.size(), Mode::Folded, time, 0, 0).unwrap();
        assert_eq!(bar.actions.try_recv().ok(), Some(Action::Fold));
    }

    #[test]
    fn buttons_cancel_and_unseekable_sources() {
        let mut bar = Toolbar::new();
        let area = Toolbar::area((100, 36).into(), 32, Mode::Expanded);
        let time = PlaybackTime::default();
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        let text: String = bar
            .runtime
            .frame()
            .content()
            .iter()
            .map(|c| c.content.as_char().unwrap_or(' '))
            .collect();
        assert!(
            text.contains("Fold") && text.contains("╭") && text.contains("−"),
            "{text:?}"
        );
        for (col, expected) in [
            (75, None),
            (82, Some(Action::Smaller)),
            (88, Some(Action::Larger)),
            (96, Some(Action::Fold)),
        ] {
            bar.pointer(mouse(MouseKind::LeftPress, col, 2), Some(area));
            bar.pointer(mouse(MouseKind::LeftRelease, col, 2), None);
            bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
            assert_eq!(bar.actions.try_recv().ok(), expected);
        }
        let time = PlaybackTime {
            duration_ms: 60000,
            ..time
        };
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        bar.pointer(mouse(MouseKind::LeftPress, 80, 3), Some(area));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        bar.cancel();
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, None);
        assert!(!bar.pointer(mouse(MouseKind::LeftRelease, 80, 1), None));
        assert!(bar.actions.try_recv().is_err());
    }
}
