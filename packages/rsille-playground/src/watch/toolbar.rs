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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct View {
    size: Size,
    mode: Mode,
    time: PlaybackTime,
    spinner: usize,
    zoom: usize,
}

impl View {
    fn button_width(self) -> u16 {
        match self.size.width {
            28.. => 3,
            12.. => 2,
            _ => 1,
        }
    }

    fn clock_width(self) -> u16 {
        let digits = timestamp(self.time.duration_ms).len() as u16;
        // Keep the rail stationary as the elapsed time gains digits.
        match self.size.width {
            32.. => 2 * digits + 3,
            19.. => digits + 2,
            _ => 0,
        }
    }

    fn rail_width(self) -> u16 {
        self.size
            .width
            .saturating_sub(self.clock_width() + 3 * self.button_width())
    }

    fn target(self, col: i32) -> u32 {
        let last = u32::from(self.rail_width().saturating_sub(1)).max(1);
        let col = (col - i32::from(self.clock_width())).clamp(0, last as i32) as u64;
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

fn action_button(text: &str, action: Action) -> Button<Msg> {
    button(text)
        .variant(ButtonVariant::Secondary)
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
                Action::Fold,
            ))
        }
        Mode::Expanded => {}
    }

    if v.size.width < 3 {
        return surface.child(action_button("▴", Action::Fold));
    }

    let position = state.preview_ms.unwrap_or(v.time.position_ms);
    let mut row = grid().rows("1");
    let mut columns = Vec::new();
    let clock = v.clock_width();
    if clock > 0 {
        columns.push(clock.to_string());
        let elapsed = timestamp(position);
        let text = if v.time.duration_ms == 0 {
            " –:––".to_owned()
        } else if v.size.width >= 32 {
            format!(" {elapsed}/{}", timestamp(v.time.duration_ms))
        } else {
            format!(" {elapsed}")
        };
        row = row.child(label(text));
    }

    let rail = v.rail_width();
    if rail >= 3 {
        columns.push(rail.to_string());
        let mut bar = progress_bar(f64::from(position) / f64::from(v.time.duration_ms.max(1)))
            .width(rail)
            .variant(ProgressBarVariant::Line);
        if clock == 0 && state.preview_ms.is_some() {
            bar = bar.label(timestamp(position));
        }
        row = row.child(
            drag_region(bar)
                .key("seek")
                .axis(DragAxis::Horizontal)
                .disabled(v.time.duration_ms == 0)
                .threshold_cells(0)
                .on_drag(Msg::Drag),
        );
    }

    for (text, action, disabled) in [
        ("−", Action::Smaller, v.zoom == 0),
        ("+", Action::Larger, v.zoom + 1 >= WATCH_WIDTHS.len()),
        ("▴", Action::Fold, false),
    ] {
        columns.push(v.button_width().to_string());
        row = row.child(grid().child(action_button(text, action).disabled(disabled)));
    }
    surface.child(row.columns(&columns.join(" ")))
}

fn player_theme() -> Theme {
    let mut theme = Theme::one_dark();
    let base = Style::default().bg(Color::Rgb(24, 29, 36));
    let muted = base.fg(Color::Rgb(179, 191, 201));
    let accent = base.fg(Color::Rgb(115, 190, 188));
    theme.styles.surface_elevated = base;
    theme.styles.text = muted;
    theme.styles.secondary_action = muted;
    theme.styles.secondary_action_hover = accent.bg(Color::Rgb(39, 49, 58));
    theme.styles.disabled = base.fg(Color::Rgb(84, 95, 106));
    theme.styles.scrollbar_track = base.fg(Color::Rgb(73, 86, 99));
    theme.styles.scrollbar_thumb = accent;
    theme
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
            .with_theme(player_theme())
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

    pub fn area(viewport: Size, picture: Option<Area>, mode: Mode) -> Area {
        let width = viewport.width.min(match mode {
            Mode::Opening => 20,
            Mode::Failed => 26,
            Mode::Folded => 11,
            Mode::Expanded => picture.map_or(24, |area| area.width()),
        });
        let y = if mode == Mode::Expanded {
            picture.map_or(0, |area| area.y() + area.height())
        } else {
            0
        };
        Area::new((viewport.width - width, y).into(), (width, 1).into())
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
        let area = Toolbar::area(
            (100, 36).into(),
            Some(Area::new((68, 0).into(), (32, 9).into())),
            Mode::Expanded,
        );
        let time = PlaybackTime {
            position_ms: 5000,
            duration_ms: 60000,
        };
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert!(bar.pointer(mouse(MouseKind::LeftPress, 84, 10), Some(area)));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, Some(60000 * 4 / 11));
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
        let area = Toolbar::area(screen, None, Mode::Expanded);
        assert_eq!(area.height(), 1);
        let time = PlaybackTime::default();
        bar.render(area.size(), Mode::Expanded, time, 0, 0).unwrap();
        for (col, expected) in [
            (10, None),
            (12, Some(Action::Larger)),
            (14, Some(Action::Fold)),
        ] {
            bar.pointer(mouse(MouseKind::LeftPress, col, 1), Some(area));
            bar.pointer(mouse(MouseKind::LeftRelease, col, 1), None);
            bar.render(area.size(), Mode::Expanded, time, 0, 0).unwrap();
            assert_eq!(bar.actions.try_recv().ok(), expected);
        }
        let tab = Toolbar::area(screen, None, Mode::Folded);
        assert_eq!(tab.height(), 1);
        bar.render(tab.size(), Mode::Folded, time, 0, 0).unwrap();
        bar.pointer(mouse(MouseKind::LeftPress, 10, 1), Some(tab));
        bar.render(tab.size(), Mode::Folded, time, 0, 0).unwrap();
        assert_eq!(bar.actions.try_recv().ok(), Some(Action::Fold));
    }

    #[test]
    fn buttons_cancel_and_unseekable_sources() {
        let mut bar = Toolbar::new();
        let area = Toolbar::area(
            (100, 36).into(),
            Some(Area::new((68, 0).into(), (32, 9).into())),
            Mode::Expanded,
        );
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
            text.contains("▴") && text.contains("─") && text.contains("−"),
            "{text:?}"
        );
        for (col, expected) in [
            (84, None),
            (93, Some(Action::Smaller)),
            (96, Some(Action::Larger)),
            (99, Some(Action::Fold)),
        ] {
            bar.pointer(mouse(MouseKind::LeftPress, col, 10), Some(area));
            bar.pointer(mouse(MouseKind::LeftRelease, col, 10), None);
            bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
            assert_eq!(bar.actions.try_recv().ok(), expected);
        }
        let time = PlaybackTime {
            duration_ms: 60000,
            ..time
        };
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        bar.pointer(mouse(MouseKind::LeftPress, 84, 10), Some(area));
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        bar.cancel();
        bar.render(area.size(), Mode::Expanded, time, 0, 1).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, None);
        assert!(!bar.pointer(mouse(MouseKind::LeftRelease, 80, 1), None));
        assert!(bar.actions.try_recv().is_err());
    }
}
