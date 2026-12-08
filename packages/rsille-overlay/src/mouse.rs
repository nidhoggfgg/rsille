//! Decode decimal SGR mouse reports and track button ownership.
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseModes {
    pub tracking: u16,
    pub encoding: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report<'a> {
    pub button: u16,
    pub release: bool,
    pub x: u16,
    pub y: u16,
    raw: &'a [u8],
}

/// Parse a complete decimal SGR mouse report (`\x1b[<button;x;yM` or `m`).
pub fn parse_sgr_report(raw: &[u8]) -> Option<Report<'_>> {
    let fields = raw.strip_prefix(b"\x1b[<")?;
    let (&last, body) = fields.split_last()?;
    if !matches!(last, b'M' | b'm') {
        return None;
    }
    let mut values = [0u16; 3];
    let mut field = 0;
    let mut digits = 0;
    for &c in body {
        if c == b';' && digits > 0 && field < 2 {
            field += 1;
            digits = 0;
        } else if c.is_ascii_digit() && digits < 5 {
            digits += 1;
            values[field] = values[field]
                .checked_mul(10)?
                .checked_add(u16::from(c - b'0'))?;
        } else {
            return None;
        }
    }
    if field == 2 && digits > 0 && values[1] > 0 && values[2] > 0 {
        Some(Report {
            button: values[0],
            release: last == b'm',
            x: values[1],
            y: values[2],
            raw,
        })
    } else {
        None
    }
}

impl<'a> Report<'a> {
    #[cfg(test)]
    pub fn raw_bytes(self) -> &'a [u8] {
        self.raw
    }

    pub fn is_hover(self) -> bool {
        !self.release && self.button & !(4 | 8 | 16) == 35
    }

    pub fn is_wheel(self) -> bool {
        self.button & 64 != 0
    }

    pub fn kind(self) -> MouseKind {
        match (self.release, self.button & !(4 | 8 | 16)) {
            (false, 0) => MouseKind::LeftPress,
            (false, 32) => MouseKind::LeftDrag,
            (true, 0) => MouseKind::LeftRelease,
            (false, 2) => MouseKind::RightPress,
            (false, 33..=35) => MouseKind::Motion,
            _ => MouseKind::Other,
        }
    }

    pub fn cell(self, encoding: u16, pixels: (u16, u16)) -> (u16, u16) {
        if encoding == 1016 {
            (
                (self.x - 1) / pixels.0.max(1) + 1,
                (self.y - 1) / pixels.1.max(1) + 1,
            )
        } else {
            (self.x, self.y)
        }
    }

    pub fn forward(self, modes: MouseModes, out: &mut VecDeque<u8>) {
        let motion = self.button & 32 != 0;
        let subscribed = match modes.tracking {
            9 => !self.release && self.button & !(4 | 8 | 16) <= 2,
            1000 | 1001 => !motion,
            1002 => !motion || self.button & 3 != 3,
            1003 => true,
            _ => false,
        };
        if !subscribed {
            return;
        }
        let cb = if modes.tracking == 9 {
            self.button & 3
        } else if self.release {
            self.button & (4 | 8 | 16) | 3
        } else {
            self.button
        };
        if matches!(modes.encoding, 1006 | 1016) {
            if cb != self.button && modes.tracking == 9 {
                use std::io::Write;
                write!(out, "\x1b[<{cb};{};{}M", self.x, self.y).unwrap();
            } else {
                out.extend(self.raw);
            }
        } else if modes.encoding == 1015 {
            use std::io::Write;
            write!(out, "\x1b[{};{};{}M", u32::from(cb) + 32, self.x, self.y).unwrap();
        } else {
            let fields = [cb, self.x, self.y];
            let limit = if modes.encoding == 1005 { 2015 } else { 223 };
            if fields.iter().any(|&v| v > limit) {
                return;
            }
            out.extend(b"\x1b[M");
            for v in fields {
                if modes.encoding == 1005 {
                    out.extend(
                        char::from_u32(u32::from(v) + 32)
                            .unwrap()
                            .encode_utf8(&mut [0; 4])
                            .as_bytes(),
                    );
                } else {
                    out.push_back(v as u8 + 32);
                }
            }
        }
    }
}

/// Each button keeps the recipient of its press through motion and release.
#[derive(Default)]
pub struct Buttons(u16);

impl Buttons {
    pub fn overlay_owns(&mut self, r: Report<'_>, hit: bool) -> bool {
        // The overlay handles clicks and drags. Hover reaches both sides, and
        // scroll ownership is decided separately via `Overlay::captures_scroll`.
        if r.is_wheel() || r.is_hover() {
            return false;
        }
        let index = (r.button & 3) + if r.button & 128 != 0 { 4 } else { 0 };
        let bit = 1 << index;
        if r.release {
            let owned = self.0 & bit != 0;
            self.0 &= !bit;
            owned
        } else if r.button & 32 != 0 {
            self.0 & bit != 0
        } else {
            if hit {
                self.0 |= bit;
            } else {
                self.0 &= !bit;
            }
            hit
        }
    }
}

/// The gesture a pointer report represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    LeftPress,
    /// Motion with the left button held.
    LeftDrag,
    LeftRelease,
    RightPress,
    /// Motion without the left button held (hover, or other buttons dragging).
    Motion,
    /// Wheel, middle button, right release and other reports.
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{DecodedInput, InputDecoder};

    fn feed_mouse(
        decoder: &mut InputDecoder,
        bytes: &[u8],
        out: &mut VecDeque<u8>,
        mut on_report: impl FnMut(Report<'_>, &mut VecDeque<u8>),
    ) {
        decoder.feed(bytes, true, |ev| match ev {
            DecodedInput::Mouse(r) => on_report(r, out),
            DecodedInput::Passthrough(raw)
            | DecodedInput::PasteStart(raw)
            | DecodedInput::PasteEnd(raw) => out.extend(raw),
            DecodedInput::Chunk { chunk, .. } => out.extend(chunk.raw),
        });
    }

    fn flush_mouse(decoder: &mut InputDecoder, out: &mut VecDeque<u8>) {
        decoder.flush(|ev| match ev {
            DecodedInput::Passthrough(raw)
            | DecodedInput::PasteStart(raw)
            | DecodedInput::PasteEnd(raw) => out.extend(raw),
            DecodedInput::Chunk { chunk, .. } => out.extend(chunk.raw),
            DecodedInput::Mouse(_) => {}
        });
    }

    #[test]
    fn a_split_gesture_belongs_to_its_press_and_paste_is_literal() {
        let mut decoder = InputDecoder::default();
        let mut buttons = Buttons::default();
        let mut out = VecDeque::new();
        let overlay_drag = b"\x1b[<0;10;1M\x1b[<32;2;1M\x1b[<0;2;1m";
        let app_drag = b"\x1b[<4;2;1M\x1b[<36;10;1M\x1b[<4;10;1m";
        let wheel = b"\x1b[<64;10;1M";
        let paste = b"\x1b[200~\x1b[<0;10;1M\x1b[201~";
        for &byte in overlay_drag
            .iter()
            .chain(app_drag)
            .chain(wheel)
            .chain(paste)
        {
            feed_mouse(&mut decoder, &[byte], &mut out, |r, out| {
                if !buttons.overlay_owns(r, r.x == 10) {
                    r.forward(
                        MouseModes {
                            tracking: 1002,
                            encoding: 1006,
                        },
                        out,
                    );
                }
            });
        }
        assert_eq!(
            out.make_contiguous(),
            [app_drag.as_slice(), wheel, paste].concat()
        );
    }

    #[test]
    fn forward_only_subscribed_events_in_the_child_encoding() {
        let bytes = b"\x1b[<4;4;5M\x1b[<36;7;8M\x1b[<4;7;8m";
        for (tracking, encoding, expected) in [
            (0, 1006, b"".as_slice()),
            (1000, 0, b"\x1b[M$$%\x1b[M''("),
            (1000, 1015, b"\x1b[36;4;5M\x1b[39;7;8M"),
            (1002, 1006, bytes),
        ] {
            let mut out = VecDeque::new();
            feed_mouse(&mut InputDecoder::default(), bytes, &mut out, |r, out| {
                r.forward(MouseModes { tracking, encoding }, out);
            });
            assert_eq!(out.make_contiguous(), expected);
        }
        let mut out = VecDeque::new();
        feed_mouse(
            &mut InputDecoder::default(),
            b"\x1b[<0;101;40M",
            &mut out,
            |r, out| {
                assert_eq!(r.cell(1016, (10, 20)), (11, 2));
                r.forward(
                    MouseModes {
                        tracking: 1002,
                        encoding: 1016,
                    },
                    out,
                );
            },
        );
        assert_eq!(out.make_contiguous(), b"\x1b[<0;101;40M");
    }

    #[test]
    fn distinguishes_presses_from_release_drag_and_scroll() {
        let mut decoder = InputDecoder::default();
        let mut out = VecDeque::new();
        let mut kinds = vec![];
        let bytes = b"\x1b[<4;8;9M\x1b[<0;8;9m\x1b[<32;8;9M\x1b[<35;8;9M\x1b[<64;8;9M\x1b[<2;8;9M";
        for byte in bytes.chunks(1) {
            feed_mouse(&mut decoder, byte, &mut out, |r, _| kinds.push(r.kind()));
        }
        use MouseKind::*;
        assert_eq!(
            kinds,
            [LeftPress, LeftRelease, LeftDrag, Motion, Other, RightPress]
        );
        assert!(out.is_empty());
    }

    #[test]
    fn mixed_split_input() {
        let raw = b"a\x1b[A\x1b[<1;0;3M\x1b[<0;65536;2M\x1b\x1b[<32;12;5mz\x1b";
        for split in 0..=raw.len() {
            let mut decoder = InputDecoder::default();
            let mut out = VecDeque::new();
            let mut hits = vec![];
            for part in [&raw[..split], &raw[split..]] {
                feed_mouse(&mut decoder, part, &mut out, |r, _| hits.push((r.x, r.y)));
            }
            flush_mouse(&mut decoder, &mut out);
            assert_eq!(hits, [(12, 5)]);
            assert_eq!(
                out.make_contiguous(),
                b"a\x1b[A\x1b[<1;0;3M\x1b[<0;65536;2M\x1bz\x1b"
            );
        }
    }

    #[test]
    fn wheel_reports_cover_vertical_and_horizontal_scroll_with_modifiers() {
        let mut decoder = InputDecoder::default();
        let mut buttons = Buttons::default();
        let mut out = VecDeque::new();
        let mut results = Vec::new();
        // Up (64), Down+Shift (69), Left (66), Right+Ctrl (83)
        let bytes = b"\x1b[<64;3;4M\x1b[<69;3;4M\x1b[<66;3;4M\x1b[<83;3;4M";
        feed_mouse(&mut decoder, bytes, &mut out, |r, _| {
            assert!(r.is_wheel());
            assert!(!buttons.overlay_owns(r, true));
            let p = crate::Pointer {
                kind: r.kind(),
                col: r.x,
                row: r.y,
                pixel: None,
                button: r.button,
            };
            assert!(p.is_scroll());
            results.push((p.scroll(), p.horizontal_scroll()));
        });
        assert_eq!(
            results,
            [
                (Some(-1), None),
                (Some(1), None),
                (None, Some(-1)),
                (None, Some(1)),
            ]
        );
    }
}
