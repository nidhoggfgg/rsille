use super::player::{Frame, PlaybackTime};
use crossterm::style::Color as TermColor;
use rsille::render::{area::Area, buffer::Cell};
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
struct View {
    width: u16,
    folded: bool,
    time: PlaybackTime,
}

impl View {
    fn button_width(self) -> u16 {
        if self.width < 9 {
            1
        } else {
            3
        }
    }

    fn track(self) -> u16 {
        let remaining = self.width.saturating_sub(3 * self.button_width());
        if self.folded || remaining < 4 {
            0
        } else {
            remaining
        }
    }

    fn target(self, col: i32) -> u32 {
        let last = u32::from(self.track().saturating_sub(1)).max(1);
        let col = col.clamp(0, last as i32) as u64;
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

fn view(state: &State) -> Grid<Msg> {
    let v = state.view;
    let root = grid().rows("1");
    if v.folded || v.width < 3 {
        let text = match (v.folded, v.width) {
            (true, 9..) => "[Watch v]",
            (true, _) => "v",
            _ => "^",
        };
        return root.child(
            button(text)
                .focusable(false)
                .on_click(|| Msg::Button(Action::Fold)),
        );
    }
    let buttons = v.button_width();
    let track = v.track();
    let mut layout = root.columns(&format!("{buttons} {buttons} {buttons}"));
    if track > 0 {
        layout = layout.columns(&format!("{track} {buttons} {buttons} {buttons}"));
        if v.time.duration_ms == 0 {
            layout = layout.child(label("--:--"));
        } else {
            let pos = state.preview_ms.unwrap_or(v.time.position_ms);
            let mut bar = progress_bar(f64::from(pos) / f64::from(v.time.duration_ms)).width(track);
            if track >= 16 {
                bar = bar.label(format!(
                    "{} / {}",
                    timestamp(pos),
                    timestamp(v.time.duration_ms)
                ));
            }
            layout = layout.child(
                drag_region(bar)
                    .key("seek")
                    .axis(DragAxis::Horizontal)
                    .threshold_cells(0)
                    .on_drag(Msg::Drag),
            );
        }
    }
    for (compact, full, action) in [
        ("-", "[-]", Action::Smaller),
        ("+", "[+]", Action::Larger),
        ("^", "[^]", Action::Fold),
    ] {
        // Clip each padded TUI button to its compact toolbar slot.
        let control = button(if buttons == 1 { compact } else { full })
            .focusable(false)
            .on_click(move || Msg::Button(action));
        layout = layout.child(grid().child(control));
    }
    layout
}

pub(super) struct Toolbar {
    runtime: Runtime<State, Msg>,
    pub actions: mpsc::Receiver<Action>,
    events: Vec<Event>,
    grab: Option<Area>,
    cells: Vec<Cell>,
}

impl Toolbar {
    pub fn new() -> Self {
        let (tx, actions) = mpsc::channel();
        let runtime = App::new(State::default())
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
        }
    }

    pub fn area(cols: u16, picture_cols: u16, folded: bool) -> Area {
        let width = if folded {
            cols.min(if cols >= 9 { 9 } else { 1 })
        } else {
            picture_cols.clamp(32, 120).min(cols)
        };
        Area::new((cols - width, 0).into(), (width, 1).into())
    }

    pub fn render(
        &mut self,
        width: u16,
        folded: bool,
        time: PlaybackTime,
    ) -> io::Result<Option<Frame>> {
        let previous = self.runtime.state().view;
        // Keep playhead updates independent from the video frame rate.
        let time = PlaybackTime {
            position_ms: time.position_ms / 250 * 250,
            ..time
        };
        let v = View {
            width,
            folded,
            time,
        };
        if v == previous && self.events.is_empty() && self.runtime.next_update_at().is_none() {
            return Ok(None);
        }
        if v != previous {
            if width != previous.width || folded != previous.folded {
                self.cancel();
                self.runtime.resize((width, 1).into());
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
        Ok(Some(bitmap(cells)))
    }

    pub fn pointer(&mut self, p: Pointer, area: Option<Area>) -> bool {
        let kind = match p.kind {
            MouseKind::LeftPress => {
                let Some(a) = area else { return false };
                if p.row != a.y() + 1 || p.col <= a.x() || p.col > a.x() + a.width() {
                    return false;
                }
                self.grab = Some(a);
                MouseEventKind::Down(MouseButton::Left)
            }
            MouseKind::LeftDrag => MouseEventKind::Drag(MouseButton::Left),
            MouseKind::LeftRelease => MouseEventKind::Up(MouseButton::Left),
            _ => return false,
        };
        let Some(a) = self.grab else { return false };
        let col = p.col.saturating_sub(a.x() + 1).min(a.width() - 1);
        self.events.push(Event::Mouse(MouseEvent {
            kind,
            column: col,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        if p.kind == MouseKind::LeftRelease {
            self.grab = None;
        }
        true
    }

    pub fn cancel(&mut self) {
        self.grab = None;
        self.events.clear();
        self.events.push(Event::FocusLost);
    }
}

fn rgb(color: Option<TermColor>, fallback: [u8; 4]) -> [u8; 4] {
    match color {
        Some(TermColor::Rgb { r, g, b }) => [r, g, b, 255],
        _ => fallback,
    }
}

fn bitmap(cells: &[Cell]) -> Frame {
    let width = cells.len() * 8;
    let mut pixels = vec![[0; 4]; width * 16];
    for (x, cell) in cells.iter().enumerate() {
        let colors = cell.content.style.colors;
        let fg = rgb(colors.and_then(|c| c.foreground), [225, 234, 238, 255]);
        let bg = rgb(colors.and_then(|c| c.background), [24, 29, 36, 255]);
        let glyph = cell.content.as_char().and_then(unifont::get_glyph);
        for y in 0..16 {
            for dx in 0..8 {
                let ink = glyph
                    .as_ref()
                    .is_some_and(|g| g.get_pixel(dx * g.get_width() / 8, y));
                pixels[y * width + x * 8 + dx] = if ink { fg } else { bg };
            }
        }
    }
    Frame {
        width: width as u16,
        height: 16,
        pixels,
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
        let area = Toolbar::area(100, 32, false);
        let time = PlaybackTime {
            position_ms: 5000,
            duration_ms: 60000,
        };
        bar.render(32, false, time).unwrap();
        assert!(bar.pointer(mouse(MouseKind::LeftPress, 80, 1), Some(area)));
        bar.render(32, false, time).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, Some(30000));
        assert!(bar.pointer(mouse(MouseKind::LeftDrag, 61, 7), None));
        bar.render(32, false, time).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, Some(0));
        assert!(bar.actions.try_recv().is_err());
        assert!(bar.pointer(mouse(MouseKind::LeftRelease, 61, 7), None));
        bar.render(32, false, time).unwrap();
        assert_eq!(bar.actions.try_recv().unwrap(), Action::Seek(0));
        assert!(bar.actions.try_recv().is_err());
        assert_eq!(bar.runtime.state().preview_ms, None);
    }

    #[test]
    fn buttons_cancel_and_unseekable_sources() {
        let mut bar = Toolbar::new();
        let area = Toolbar::area(100, 32, false);
        let time = PlaybackTime::default();
        bar.render(32, false, time).unwrap();
        let text: String = bar
            .runtime
            .frame()
            .content()
            .iter()
            .map(|c| c.content.as_char().unwrap_or(' '))
            .collect();
        assert!(text.ends_with("[-][+][^]"), "{text:?}");
        for (col, expected) in [
            (75, None),
            (93, Some(Action::Smaller)),
            (96, Some(Action::Larger)),
            (99, Some(Action::Fold)),
        ] {
            bar.pointer(mouse(MouseKind::LeftPress, col, 1), Some(area));
            bar.pointer(mouse(MouseKind::LeftRelease, col, 1), None);
            bar.render(32, false, time).unwrap();
            assert_eq!(bar.actions.try_recv().ok(), expected);
        }
        let time = PlaybackTime {
            duration_ms: 60000,
            ..time
        };
        bar.render(32, false, time).unwrap();
        bar.pointer(mouse(MouseKind::LeftPress, 80, 1), Some(area));
        bar.render(32, false, time).unwrap();
        bar.cancel();
        bar.render(32, false, time).unwrap();
        assert_eq!(bar.runtime.state().preview_ms, None);
        assert!(!bar.pointer(mouse(MouseKind::LeftRelease, 80, 1), None));
        assert!(bar.actions.try_recv().is_err());
    }
}
