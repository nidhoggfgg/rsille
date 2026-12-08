//! Several overlays in one session.
use crate::{Attach, Context, MouseKind, Overlay, Pointer, ShellEvent};
use std::{io, time::Instant};

/// Overlays drawn in order, later ones on top.
///
/// A press goes to the topmost layer that [`Overlay::hit`]s it, and its drag
/// and release follow. A scroll wheel event goes to the topmost layer that
/// [`Overlay::captures_scroll`]s it. Hover motion and all other notifications
/// reach every layer. Presses no layer claims are reported to all of them as
/// [`Overlay::pointer_passed`].
///
/// Text layers should not overlap: erasing one restores the child's text and
/// can wipe part of another until its next repaint.
#[derive(Default)]
pub struct Stack<'a> {
    layers: Vec<Box<dyn Overlay + 'a>>,
    owner: Option<usize>,
}

impl<'a> Stack<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a layer above the existing ones.
    pub fn push(mut self, layer: impl Overlay + 'a) -> Self {
        self.layers.push(Box::new(layer));
        self
    }

    fn top_hit(&self, pointer: &Pointer) -> Option<usize> {
        self.layers.iter().rposition(|layer| layer.hit(pointer))
    }

    fn top_scroll(&self, pointer: &Pointer) -> Option<usize> {
        self.layers
            .iter()
            .rposition(|layer| layer.captures_scroll(pointer))
    }
}

impl Overlay for Stack<'_> {
    fn attach(&mut self, attach: &Attach) -> io::Result<()> {
        self.layers.iter_mut().try_for_each(|l| l.attach(attach))
    }

    fn cleanup(&self, out: &mut Vec<u8>) {
        self.layers.iter().for_each(|l| l.cleanup(out));
    }

    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        self.layers.iter_mut().try_for_each(|l| l.draw(cx, out))
    }

    fn hide(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) {
        // Top first, so lower layers restore the child's text last.
        self.layers.iter_mut().rev().for_each(|l| l.hide(cx, out));
    }

    fn interrupt_upload(&mut self, out: &mut Vec<u8>) {
        self.layers.iter_mut().for_each(|l| l.interrupt_upload(out));
    }

    fn invalidate(&mut self) {
        self.layers.iter_mut().for_each(|l| l.invalidate());
    }

    fn invalidate_placements(&mut self) {
        self.layers
            .iter_mut()
            .for_each(|l| l.invalidate_placements());
    }

    fn restore_placements(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        self.layers
            .iter_mut()
            .try_for_each(|l| l.restore_placements(out))
    }

    fn wake_at(&mut self, now: Instant) -> Option<Instant> {
        self.layers.iter_mut().filter_map(|l| l.wake_at(now)).min()
    }

    fn hit(&self, pointer: &Pointer) -> bool {
        self.top_hit(pointer).is_some()
    }

    fn captures_scroll(&self, pointer: &Pointer) -> bool {
        self.top_scroll(pointer).is_some()
    }

    fn pointer(&mut self, pointer: Pointer) {
        if pointer.is_scroll() {
            if let Some(index) = self.top_scroll(&pointer) {
                self.layers[index].pointer(pointer);
            }
            return;
        }
        match pointer.kind {
            MouseKind::LeftPress | MouseKind::RightPress => {
                self.owner = self.top_hit(&pointer);
                match self.owner {
                    Some(i) => self.layers[i].pointer(pointer),
                    None => self.pointer_passed(pointer),
                }
            }
            MouseKind::Motion if pointer.is_hover() => {
                self.layers.iter_mut().for_each(|l| l.pointer(pointer));
            }
            _ => {
                if let Some(i) = self.owner {
                    self.layers[i].pointer(pointer);
                }
                if pointer.kind == MouseKind::LeftRelease {
                    self.owner = None;
                }
            }
        }
    }

    fn pointer_passed(&mut self, pointer: Pointer) {
        self.layers
            .iter_mut()
            .for_each(|l| l.pointer_passed(pointer));
    }

    fn pointer_reset(&mut self) {
        self.owner = None;
        self.layers.iter_mut().for_each(|l| l.pointer_reset());
    }

    fn input(&mut self, bytes: &[u8]) {
        self.layers.iter_mut().for_each(|l| l.input(bytes));
    }

    fn take_edit_keys(&mut self) -> Option<Vec<u8>> {
        let mut keys = Vec::new();
        for layer in &mut self.layers {
            if let Some(edit) = layer.take_edit_keys() {
                keys.extend(edit);
            }
        }
        (!keys.is_empty()).then_some(keys)
    }

    fn output(&mut self, bytes: &[u8], cx: &mut Context<'_>) {
        self.layers.iter_mut().for_each(|l| l.output(bytes, cx));
    }

    fn bell(&mut self) {
        self.layers.iter_mut().for_each(|l| l.bell());
    }

    fn shell(&mut self, event: ShellEvent<'_>) {
        self.layers.iter_mut().for_each(|l| l.shell(event));
    }

    fn resized(&mut self, cols: u16, rows: u16) {
        self.layers.iter_mut().for_each(|l| l.resized(cols, rows));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct RectLayer {
        x: std::ops::RangeInclusive<u16>,
        y: std::ops::RangeInclusive<u16>,
        scrollable: bool,
        press_only_hit: bool,
        events: Rc<RefCell<Vec<Pointer>>>,
    }

    impl RectLayer {
        fn contains(&self, p: &Pointer) -> bool {
            self.x.contains(&p.col) && self.y.contains(&p.row)
        }
    }

    impl Overlay for RectLayer {
        fn draw(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) -> io::Result<()> {
            Ok(())
        }
        fn hide(&mut self, _cx: &mut Context<'_>, _out: &mut Vec<u8>) {}
        fn hit(&self, p: &Pointer) -> bool {
            if self.press_only_hit
                && !matches!(p.kind, MouseKind::LeftPress | MouseKind::RightPress)
            {
                return false;
            }
            self.contains(p)
        }
        fn captures_scroll(&self, p: &Pointer) -> bool {
            self.scrollable && self.contains(p)
        }
        fn pointer(&mut self, p: Pointer) {
            self.events.borrow_mut().push(p);
        }
    }

    #[test]
    fn stack_routes_scroll_past_non_scrollable_top_layer_to_scrollable_lower_layer() {
        let bottom_events = Rc::new(RefCell::new(Vec::new()));
        let top_events = Rc::new(RefCell::new(Vec::new()));
        let mut stack = Stack::new()
            .push(RectLayer {
                x: 1..=20,
                y: 1..=10,
                scrollable: true,
                press_only_hit: true,
                events: Rc::clone(&bottom_events),
            })
            .push(RectLayer {
                x: 1..=6,
                y: 1..=4,
                scrollable: false,
                press_only_hit: false,
                events: Rc::clone(&top_events),
            });

        // Click in the overlap goes to the top layer.
        let click = Pointer {
            kind: MouseKind::LeftPress,
            col: 3,
            row: 2,
            pixel: None,
            button: 0,
        };
        assert!(stack.hit(&click));
        stack.pointer(click);
        assert_eq!(top_events.borrow().len(), 1);
        assert!(bottom_events.borrow().is_empty());

        // Vertical and horizontal scroll in the overlap skip the non-scrollable
        // top layer and reach the scrollable lower layer (even when its `hit`
        // only matches presses).
        for button in [64u16, 65, 66, 67] {
            let wheel = Pointer {
                kind: MouseKind::Other,
                col: 3,
                row: 2,
                pixel: None,
                button,
            };
            assert!(stack.captures_scroll(&wheel));
            stack.pointer(wheel);
        }
        assert_eq!(top_events.borrow().len(), 1);
        assert_eq!(bottom_events.borrow().len(), 4);

        // Outside both layers, captures_scroll is false and neither layer receives scroll.
        let outside = Pointer {
            kind: MouseKind::Other,
            col: 25,
            row: 12,
            pixel: None,
            button: 64,
        };
        assert!(!stack.captures_scroll(&outside));
        stack.pointer(outside);
        assert_eq!(bottom_events.borrow().len(), 4);
    }
}
