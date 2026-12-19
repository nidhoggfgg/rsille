//! Cross-platform terminal input tokenization, keyboard decoding, paste
//! framing, and terminal query response passthrough.
use crate::{
    mouse::{self, Report},
    ScreenSupport,
};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MediaKeyCode, ModifierKeyCode,
};
use std::time::Duration;

/// Timeout for ambiguous input prefixes (such as a lone `ESC`, incomplete CSI,
/// incomplete UTF-8 character, or leading UTF-16 surrogate) before flushing
/// them through the normal `intercept_input` pipeline.
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) const INPUT_TIMEOUT: Duration = Duration::from_millis(25);
pub(crate) const DEFAULT_DETACH_KEY: u8 = 0x1d;

/// Longer timeout for an in-progress terminal string response (`OSC`, `APC`,
/// `DCS` after its 2-byte introducer) so slow replies are not split mid-string.
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) const STRING_REPLY_TIMEOUT: Duration = Duration::from_millis(500);

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const MAX_CSI_LEN: usize = 128;
const MAX_STRING_REPLY_LEN: usize = 64 * 1024;

// Win32 `KEY_EVENT_RECORD::dwControlKeyState` flags.
const RIGHT_ALT_PRESSED: u32 = 0x0001;
const LEFT_ALT_PRESSED: u32 = 0x0002;
const RIGHT_CTRL_PRESSED: u32 = 0x0004;
const LEFT_CTRL_PRESSED: u32 = 0x0008;
const SHIFT_PRESSED: u32 = 0x0010;
const NUMLOCK_ON: u32 = 0x0020;
const CAPSLOCK_ON: u32 = 0x0080;

/// Context passed to [`crate::Overlay::intercept_input`] for each input unit.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputContext<'a> {
    /// Whether the child is showing its alternate screen.
    pub alternate: bool,
    /// How well the current screen supports overlay drawing.
    pub support: ScreenSupport,
    /// Current PTY foreground logical command name (lowercase basename with
    /// common wrappers/runtimes unwrapped), or `None` when unknown.
    pub foreground: Option<&'a str>,
    /// Whether this input unit lies inside a bracketed paste block
    /// (`\x1b[200~` .. `\x1b[201~`).
    pub in_paste: bool,
}

impl InputContext<'_> {
    /// Construct a primary-screen input context for tests or off-session checks.
    ///
    /// All fields are public and may be customized after construction.
    pub fn new() -> Self {
        Self {
            alternate: false,
            support: ScreenSupport::Primary,
            foreground: None,
            in_paste: false,
        }
    }
}

impl Default for InputContext<'_> {
    fn default() -> Self {
        Self::new()
    }
}

/// A single tokenized input unit carrying both lossless raw bytes and an
/// optional cross-platform decoded [`crossterm::event::KeyEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputChunk<'a> {
    /// Raw bytes to forward to the child if not consumed (on Windows, ConPTY
    /// Win32 Input Mode sequences `\x1b[..._`).
    pub raw: &'a [u8],
    /// Cross-platform decoded keyboard event (including Press / Repeat / Release),
    /// or `None` for paste payloads, bare modifier Win32 records, or unrecognized
    /// sequences.
    pub key: Option<KeyEvent>,
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DecodedInput<'a> {
    Mouse(Report<'a>),
    Passthrough(&'a [u8]),
    PasteStart(&'a [u8]),
    PasteEnd(&'a [u8]),
    Chunk {
        chunk: InputChunk<'a>,
        in_paste: bool,
    },
}

impl DecodedInput<'_> {
    /// Enhanced keyboard protocols may encode Ctrl+] without a literal GS.
    /// Only consider decoded keys, never look for a CSI substring in a paste
    /// or a terminal reply.
    pub(crate) fn is_detach(&self, configured: Option<u8>) -> bool {
        let Self::Chunk {
            chunk,
            in_paste: false,
        } = self
        else {
            return false;
        };
        configured == Some(DEFAULT_DETACH_KEY)
            && (chunk.raw == [DEFAULT_DETACH_KEY]
                || matches!(
                    chunk.key,
                    Some(KeyEvent {
                        code: KeyCode::Char(']'),
                        modifiers: KeyModifiers::CONTROL,
                        kind: KeyEventKind::Press | KeyEventKind::Repeat,
                        ..
                    })
                ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Ground,
    Esc,
    EscUtf8 {
        expected: usize,
    },
    Ss3,
    Csi {
        intermediates: bool,
    },
    CsiBracket,
    OscStart,
    OscString {
        esc: bool,
    },
    ApcStart,
    DcsStart,
    StString {
        esc: bool,
    },
    Utf8 {
        expected: usize,
    },
    Paste,
}

struct PendingSurrogate {
    high: u16,
    key_down: bool,
    control_state: u32,
    raw: Vec<u8>,
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
#[derive(Default)]
pub(crate) struct InputDecoder {
    state: State,
    buf: Vec<u8>,
    // At most three bytes of an incomplete UTF-8 scalar. Keep them separate
    // from a possible PASTE_END prefix in buf.
    paste_tail: Vec<u8>,
    surrogate: Option<PendingSurrogate>,
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
impl InputDecoder {
    pub(crate) fn has_pending(&self) -> bool {
        !self.buf.is_empty() || !self.paste_tail.is_empty() || self.surrogate.is_some()
    }

    pub(crate) fn in_paste(&self) -> bool {
        self.state == State::Paste
    }

    pub(crate) fn pending_timeout(&self) -> Option<Duration> {
        // Inside a paste ESC isn't a key. Both the next UTF-8 byte and the
        // rest of the end marker may arrive after the normal key timeout.
        if !self.has_pending() || self.in_paste() {
            return None;
        }
        if matches!(self.state, State::OscString { .. } | State::StString { .. }) {
            Some(STRING_REPLY_TIMEOUT)
        } else {
            Some(INPUT_TIMEOUT)
        }
    }

    /// Feed stdin bytes into the decoder.
    ///
    /// When `mouse_active` is `true`, valid decimal SGR mouse reports outside
    /// bracketed paste are emitted as [`DecodedInput::Mouse`]; otherwise they
    /// are emitted as [`DecodedInput::Passthrough`].
    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        mouse_active: bool,
        mut emit: impl FnMut(DecodedInput<'_>),
    ) {
        let mut paste_payload = std::mem::take(&mut self.paste_tail);
        for &b in bytes {
            self.feed_byte(b, mouse_active, &mut paste_payload, &mut emit);
        }
        // Flush complete characters on each read, without buffering a whole
        // paste. A real end marker already flushed any final (even invalid)
        // bytes verbatim in feed_byte.
        let end = complete_utf8_len(&paste_payload);
        if end != 0 {
            emit(DecodedInput::Chunk {
                chunk: InputChunk {
                    raw: &paste_payload[..end],
                    key: None,
                },
                in_paste: true,
            });
            paste_payload.drain(..end);
        }
        self.paste_tail = paste_payload;
    }

    /// Flush any buffered incomplete prefix after [`Self::pending_timeout`]
    /// elapses, routing lone `ESC` and `Alt+prefix` keys through the normal
    /// [`DecodedInput::Chunk`] path so `intercept_input` still sees them.
    pub(crate) fn flush(&mut self, mut emit: impl FnMut(DecodedInput<'_>)) {
        self.flush_surrogate(&mut emit);
        if self.buf.is_empty() {
            return;
        }
        match self.state {
            State::Ground => {
                self.buf.clear();
            }
            State::Esc => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: Some(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::OscStart => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: Some(alt_char(']')),
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::ApcStart => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: Some(alt_char('_')),
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::DcsStart => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: Some(alt_char('P')),
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::Ss3 => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: Some(alt_char('O')),
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::Csi { .. } => {
                let key = (self.buf == b"\x1b[").then(|| alt_char('['));
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key,
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::CsiBracket | State::Utf8 { .. } | State::EscUtf8 { .. } => {
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: None,
                    },
                    in_paste: false,
                });
                self.buf.clear();
                self.state = State::Ground;
            }
            State::OscString { .. } | State::StString { .. } => {
                emit(DecodedInput::Passthrough(&self.buf));
                self.buf.clear();
                self.state = State::Ground;
            }
            State::Paste => {} // Only a complete end marker terminates a paste.
        }
    }

    /// Drain all buffered bytes directly without decoding and reset to Ground.
    /// Used when handing raw stdin straight through on an `Unsupported` screen.
    pub(crate) fn drain_raw_reset(&mut self, mut emit: impl FnMut(&[u8], bool)) {
        if let Some(pending) = self.surrogate.take() {
            emit(&pending.raw, false);
        }
        if !self.paste_tail.is_empty() {
            emit(&self.paste_tail, true);
            self.paste_tail.clear();
        }
        if !self.buf.is_empty() {
            let in_paste = self.state == State::Paste;
            emit(&self.buf, in_paste);
            self.buf.clear();
        }
        self.state = State::Ground;
    }

    fn flush_surrogate(&mut self, emit: &mut impl FnMut(DecodedInput<'_>)) {
        if let Some(pending) = self.surrogate.take() {
            emit(DecodedInput::Chunk {
                chunk: InputChunk {
                    raw: &pending.raw,
                    key: None,
                },
                in_paste: false,
            });
        }
    }

    fn feed_byte(
        &mut self,
        b: u8,
        mouse_active: bool,
        paste_payload: &mut Vec<u8>,
        emit: &mut impl FnMut(DecodedInput<'_>),
    ) {
        loop {
            match self.state {
                State::Paste => {
                    if self.buf.is_empty() {
                        if b == 0x1b {
                            self.buf.push(b);
                        } else {
                            paste_payload.push(b);
                        }
                        return;
                    }
                    self.buf.push(b);
                    if PASTE_END.starts_with(&self.buf) {
                        if self.buf == PASTE_END {
                            if !paste_payload.is_empty() {
                                emit(DecodedInput::Chunk {
                                    chunk: InputChunk {
                                        raw: paste_payload,
                                        key: None,
                                    },
                                    in_paste: true,
                                });
                                paste_payload.clear();
                            }
                            emit(DecodedInput::PasteEnd(&self.buf));
                            self.buf.clear();
                            self.state = State::Ground;
                        }
                        return;
                    }
                    if b == 0x1b {
                        self.buf.pop();
                        paste_payload.extend_from_slice(&self.buf);
                        self.buf.clear();
                        self.buf.push(0x1b);
                    } else {
                        paste_payload.extend_from_slice(&self.buf);
                        self.buf.clear();
                    }
                    return;
                }
                State::Ground => {
                    if b == 0x1b {
                        self.buf.clear();
                        self.buf.push(0x1b);
                        self.state = State::Esc;
                        return;
                    }
                    self.flush_surrogate(emit);
                    if let Some(expected) = utf8_lead_len(b) {
                        self.buf.clear();
                        self.buf.push(b);
                        self.state = State::Utf8 { expected };
                        return;
                    }
                    let raw = [b];
                    let key = decode_single_byte(b);
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk { raw: &raw, key },
                        in_paste: false,
                    });
                    return;
                }
                State::Utf8 { expected } => {
                    if (0x80..=0xbf).contains(&b) {
                        self.buf.push(b);
                        if self.buf.len() == expected {
                            let key = decode_utf8_char(&self.buf);
                            emit(DecodedInput::Chunk {
                                chunk: InputChunk {
                                    raw: &self.buf,
                                    key,
                                },
                                in_paste: false,
                            });
                            self.buf.clear();
                            self.state = State::Ground;
                        }
                        return;
                    }
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key: None,
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    continue;
                }
                State::Esc => match b {
                    0x1b => {
                        self.flush_surrogate(emit);
                        emit(DecodedInput::Chunk {
                            chunk: InputChunk {
                                raw: &self.buf,
                                key: Some(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                            },
                            in_paste: false,
                        });
                        // Keep the new 0x1b buffered in `State::Esc`.
                        return;
                    }
                    b'[' => {
                        self.buf.push(b);
                        self.state = State::Csi {
                            intermediates: false,
                        };
                        return;
                    }
                    b'O' => {
                        self.buf.push(b);
                        self.state = State::Ss3;
                        return;
                    }
                    b']' => {
                        self.buf.push(b);
                        self.state = State::OscStart;
                        return;
                    }
                    b'_' => {
                        self.buf.push(b);
                        self.state = State::ApcStart;
                        return;
                    }
                    b'P' => {
                        self.buf.push(b);
                        self.state = State::DcsStart;
                        return;
                    }
                    _ => {
                        self.flush_surrogate(emit);
                        if let Some(len) = utf8_lead_len(b) {
                            self.buf.push(b);
                            self.state = State::EscUtf8 { expected: 1 + len };
                            return;
                        }
                        self.buf.push(b);
                        let key = decode_single_byte(b).map(|mut k| {
                            k.modifiers |= KeyModifiers::ALT;
                            k
                        });
                        emit(DecodedInput::Chunk {
                            chunk: InputChunk {
                                raw: &self.buf,
                                key,
                            },
                            in_paste: false,
                        });
                        self.buf.clear();
                        self.state = State::Ground;
                        return;
                    }
                },
                State::EscUtf8 { expected } => {
                    if (0x80..=0xbf).contains(&b) {
                        self.buf.push(b);
                        if self.buf.len() == expected {
                            let key = decode_utf8_char(&self.buf[1..]).map(|mut k| {
                                k.modifiers |= KeyModifiers::ALT;
                                k
                            });
                            emit(DecodedInput::Chunk {
                                chunk: InputChunk {
                                    raw: &self.buf,
                                    key,
                                },
                                in_paste: false,
                            });
                            self.buf.clear();
                            self.state = State::Ground;
                        }
                        return;
                    }
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key: None,
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    continue;
                }
                State::Ss3 => {
                    self.flush_surrogate(emit);
                    if b == 0x1b {
                        emit(DecodedInput::Chunk {
                            chunk: InputChunk {
                                raw: &self.buf,
                                key: Some(alt_char('O')),
                            },
                            in_paste: false,
                        });
                        self.buf.clear();
                        self.buf.push(0x1b);
                        self.state = State::Esc;
                        return;
                    }
                    self.buf.push(b);
                    let key = decode_ss3(b);
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key,
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    return;
                }
                State::OscStart => {
                    if b.is_ascii_digit() || b == b';' {
                        self.buf.push(b);
                        self.state = State::OscString { esc: false };
                        return;
                    }
                    self.flush_surrogate(emit);
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key: Some(alt_char(']')),
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    continue;
                }
                State::ApcStart | State::DcsStart => {
                    if (0x20..=0x7e).contains(&b) {
                        self.buf.push(b);
                        self.state = State::StString { esc: false };
                        return;
                    }
                    self.flush_surrogate(emit);
                    let key = if self.state == State::ApcStart {
                        alt_char('_')
                    } else {
                        alt_char('P')
                    };
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key: Some(key),
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    continue;
                }
                State::OscString { esc } => {
                    if esc {
                        if matches!(b, b'\\' | 0x07) {
                            self.buf.push(b);
                            self.flush_surrogate(emit);
                            emit(DecodedInput::Passthrough(&self.buf));
                            self.buf.clear();
                            self.state = State::Ground;
                            return;
                        }
                        self.buf.pop();
                        self.flush_surrogate(emit);
                        if !self.buf.is_empty() {
                            emit(DecodedInput::Passthrough(&self.buf));
                        }
                        self.buf.clear();
                        self.buf.push(0x1b);
                        self.state = State::Esc;
                        continue;
                    }
                    if matches!(b, 0x07 | 0x18 | 0x1a) {
                        self.buf.push(b);
                        self.flush_surrogate(emit);
                        emit(DecodedInput::Passthrough(&self.buf));
                        self.buf.clear();
                        self.state = State::Ground;
                        return;
                    }
                    if b == 0x1b {
                        self.buf.push(b);
                        self.state = State::OscString { esc: true };
                        return;
                    }
                    self.buf.push(b);
                    if self.buf.len() >= MAX_STRING_REPLY_LEN {
                        self.flush_surrogate(emit);
                        emit(DecodedInput::Passthrough(&self.buf));
                        self.buf.clear();
                        self.state = State::Ground;
                    }
                    return;
                }
                State::StString { esc } => {
                    if esc {
                        if b == b'\\' {
                            self.buf.push(b);
                            self.flush_surrogate(emit);
                            emit(DecodedInput::Passthrough(&self.buf));
                            self.buf.clear();
                            self.state = State::Ground;
                            return;
                        }
                        self.buf.pop();
                        self.flush_surrogate(emit);
                        if !self.buf.is_empty() {
                            emit(DecodedInput::Passthrough(&self.buf));
                        }
                        self.buf.clear();
                        self.buf.push(0x1b);
                        self.state = State::Esc;
                        continue;
                    }
                    if matches!(b, 0x18 | 0x1a) {
                        self.buf.push(b);
                        self.flush_surrogate(emit);
                        emit(DecodedInput::Passthrough(&self.buf));
                        self.buf.clear();
                        self.state = State::Ground;
                        return;
                    }
                    if b == 0x1b {
                        self.buf.push(b);
                        self.state = State::StString { esc: true };
                        return;
                    }
                    self.buf.push(b);
                    if self.buf.len() >= MAX_STRING_REPLY_LEN {
                        self.flush_surrogate(emit);
                        emit(DecodedInput::Passthrough(&self.buf));
                        self.buf.clear();
                        self.state = State::Ground;
                    }
                    return;
                }
                State::CsiBracket => {
                    self.flush_surrogate(emit);
                    if b == 0x1b {
                        emit(DecodedInput::Chunk {
                            chunk: InputChunk {
                                raw: &self.buf,
                                key: None,
                            },
                            in_paste: false,
                        });
                        self.buf.clear();
                        self.buf.push(0x1b);
                        self.state = State::Esc;
                        return;
                    }
                    self.buf.push(b);
                    let key = match b {
                        b'A'..=b'E' => {
                            Some(KeyEvent::new(KeyCode::F(1 + b - b'A'), KeyModifiers::NONE))
                        }
                        _ => None,
                    };
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key,
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    return;
                }
                State::Csi { intermediates } => {
                    if self.buf.len() == 2 && b == b'[' {
                        self.buf.push(b);
                        self.state = State::CsiBracket;
                        return;
                    }
                    if !intermediates && (0x30..=0x3f).contains(&b) && self.buf.len() < MAX_CSI_LEN
                    {
                        self.buf.push(b);
                        return;
                    }
                    if (0x20..=0x2f).contains(&b) && self.buf.len() < MAX_CSI_LEN {
                        self.buf.push(b);
                        self.state = State::Csi {
                            intermediates: true,
                        };
                        return;
                    }
                    if (0x40..=0x7e).contains(&b) {
                        self.buf.push(b);
                        self.state = State::Ground;
                        self.dispatch_csi(mouse_active, emit);
                        self.buf.clear();
                        return;
                    }
                    // Interrupted or oversized CSI: flush prefix losslessly and re-process `b`.
                    self.flush_surrogate(emit);
                    let key = (self.buf == b"\x1b[").then(|| alt_char('['));
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &self.buf,
                            key,
                        },
                        in_paste: false,
                    });
                    self.buf.clear();
                    self.state = State::Ground;
                    continue;
                }
            }
        }
    }

    fn dispatch_csi(&mut self, mouse_active: bool, emit: &mut impl FnMut(DecodedInput<'_>)) {
        // 1. Bracketed paste delimiters.
        if self.buf == PASTE_START {
            self.flush_surrogate(emit);
            self.state = State::Paste;
            emit(DecodedInput::PasteStart(&self.buf));
            return;
        }
        if self.buf == PASTE_END {
            self.flush_surrogate(emit);
            emit(DecodedInput::Passthrough(&self.buf));
            return;
        }

        // 2. SGR mouse reports.
        if mouse::parse_sgr_report(&self.buf).is_some() {
            self.flush_surrogate(emit);
            if mouse_active {
                let report = mouse::parse_sgr_report(&self.buf).expect("validated SGR report");
                emit(DecodedInput::Mouse(report));
            } else {
                emit(DecodedInput::Passthrough(&self.buf));
            }
            return;
        }

        // 3. Terminal query responses & focus reports (always passthrough).
        if is_csi_passthrough(&self.buf) {
            self.flush_surrogate(emit);
            emit(DecodedInput::Passthrough(&self.buf));
            return;
        }

        // 4. Windows ConPTY Win32 Input Mode (`\x1b[vk;sc;uc;kd;cs;rc_`).
        if self.buf.ends_with(b"_") {
            if let Some(win32) = parse_win32_input_mode(&self.buf) {
                self.dispatch_win32_key(win32, emit);
                return;
            }
        }

        // 5. Standard VT / xterm / modifyOtherKeys / Kitty `CSI u` keys.
        self.flush_surrogate(emit);
        let key = decode_csi_key(&self.buf);
        emit(DecodedInput::Chunk {
            chunk: InputChunk {
                raw: &self.buf,
                key,
            },
            in_paste: false,
        });
    }

    fn dispatch_win32_key(&mut self, win32: Win32Key, emit: &mut impl FnMut(DecodedInput<'_>)) {
        match decode_win32_key(win32) {
            Win32Decoded::HighSurrogate(high) => {
                self.flush_surrogate(emit);
                self.surrogate = Some(PendingSurrogate {
                    high,
                    key_down: win32.key_down,
                    control_state: win32.control_state,
                    raw: self.buf.clone(),
                });
            }
            Win32Decoded::LowSurrogate(low) => {
                if let Some(pending) = self.surrogate.take() {
                    if pending.key_down == win32.key_down {
                        if let Some(Ok(ch)) = char::decode_utf16([pending.high, low]).next() {
                            let mut combined = pending.raw;
                            combined.extend_from_slice(&self.buf);
                            let (modifiers, state) =
                                win32_modifiers_and_state(pending.control_state, win32.vk);
                            let kind = if win32.key_down {
                                KeyEventKind::Press
                            } else {
                                KeyEventKind::Release
                            };
                            emit(DecodedInput::Chunk {
                                chunk: InputChunk {
                                    raw: &combined,
                                    key: Some(KeyEvent::new_with_kind_and_state(
                                        KeyCode::Char(ch),
                                        modifiers,
                                        kind,
                                        state,
                                    )),
                                },
                                in_paste: false,
                            });
                            return;
                        }
                    }
                    emit(DecodedInput::Chunk {
                        chunk: InputChunk {
                            raw: &pending.raw,
                            key: None,
                        },
                        in_paste: false,
                    });
                }
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key: None,
                    },
                    in_paste: false,
                });
            }
            Win32Decoded::Event(key) => {
                self.flush_surrogate(emit);
                emit(DecodedInput::Chunk {
                    chunk: InputChunk {
                        raw: &self.buf,
                        key,
                    },
                    in_paste: false,
                });
            }
        }
    }
}

/// Length up to a possible incomplete scalar. Invalid input is passed
/// through verbatim. Only a trailing sequence can depend on the next read.
pub(crate) fn complete_utf8_len(bytes: &[u8]) -> usize {
    for (i, &b) in bytes.iter().enumerate().rev().take(3) {
        if !matches!(b, 0x80..=0xbf) {
            if utf8_lead_len(b).is_some_and(|len| bytes.len() - i < len) {
                return i;
            }
            break;
        }
    }
    bytes.len()
}

fn utf8_lead_len(b: u8) -> Option<usize> {
    match b {
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}

fn char_code_to_event(code: KeyCode) -> KeyEvent {
    let modifiers = match code {
        KeyCode::Char(c) if c.is_uppercase() => KeyModifiers::SHIFT,
        _ => KeyModifiers::empty(),
    };
    KeyEvent::new(code, modifiers)
}

fn alt_char(c: char) -> KeyEvent {
    let mut modifiers = KeyModifiers::ALT;
    if c.is_uppercase() {
        modifiers |= KeyModifiers::SHIFT;
    }
    KeyEvent::new(KeyCode::Char(c), modifiers)
}

fn decode_utf8_char(bytes: &[u8]) -> Option<KeyEvent> {
    let s = std::str::from_utf8(bytes).ok()?;
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(char_code_to_event(KeyCode::Char(c)))
}

fn decode_single_byte(b: u8) -> Option<KeyEvent> {
    match b {
        b'\r' => Some(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        b'\t' => Some(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        0x7f => Some(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
        0x00 => Some(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL)),
        0x01..=0x1a => Some(KeyEvent::new(
            KeyCode::Char((b - 1 + b'a') as char),
            KeyModifiers::CONTROL,
        )),
        0x1c..=0x1f => Some(KeyEvent::new(
            KeyCode::Char((b - 0x1c + b'4') as char),
            KeyModifiers::CONTROL,
        )),
        0x20..=0x7e => Some(char_code_to_event(KeyCode::Char(b as char))),
        _ => None,
    }
}

fn decode_ss3(b: u8) -> Option<KeyEvent> {
    match b {
        b'A' => Some(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
        b'B' => Some(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        b'C' => Some(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
        b'D' => Some(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        b'F' => Some(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
        b'H' => Some(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
        b'P'..=b'S' => Some(KeyEvent::new(KeyCode::F(1 + b - b'P'), KeyModifiers::NONE)),
        b'a' => Some(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL)),
        b'b' => Some(KeyEvent::new(KeyCode::Down, KeyModifiers::CONTROL)),
        b'c' => Some(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL)),
        b'd' => Some(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL)),
        b'M' => Some(KeyEvent::new_with_kind_and_state(
            KeyCode::Enter,
            KeyModifiers::NONE,
            KeyEventKind::Press,
            KeyEventState::KEYPAD,
        )),
        b'X' => Some(KeyEvent::new_with_kind_and_state(
            KeyCode::Char('='),
            KeyModifiers::NONE,
            KeyEventKind::Press,
            KeyEventState::KEYPAD,
        )),
        b'j'..=b'y' => {
            let ch = match b {
                b'j' => '*',
                b'k' => '+',
                b'l' => ',',
                b'm' => '-',
                b'n' => '.',
                b'o' => '/',
                b'p'..=b'y' => (b'0' + (b - b'p')) as char,
                _ => return None,
            };
            Some(KeyEvent::new_with_kind_and_state(
                KeyCode::Char(ch),
                KeyModifiers::NONE,
                KeyEventKind::Press,
                KeyEventState::KEYPAD,
            ))
        }
        _ => None,
    }
}

fn is_csi_passthrough(raw: &[u8]) -> bool {
    let Some(rest) = raw.strip_prefix(b"\x1b[") else {
        return false;
    };
    let Some((&final_byte, body)) = rest.split_last() else {
        return false;
    };
    match final_byte {
        // FocusIn / FocusOut (`\x1b[I` / `\x1b[O`).
        b'I' | b'O' => body.is_empty(),
        // DA1 (`\x1b[?...c`), DA2 (`\x1b[>...c`), DA3 (`\x1b[=...c`).
        b'c' => matches!(body.first(), Some(b'?' | b'>' | b'=')),
        // DECRPM (`\x1b[?...$y` or `\x1b[...$y`).
        b'y' => body.ends_with(b"$"),
        // Kitty keyboard query response (`\x1b[?...u`).
        b'u' => body.starts_with(b"?"),
        // Window / cell pixel size and in-band resize responses (`\x1b[4;...t`, `\x1b[6;...t`, etc.).
        b't' => !body.is_empty() && body.iter().all(|&b| b.is_ascii_digit() || b == b';'),
        // Cursor Position Report (`\x1b[<row>;<col>R` or `\x1b[?<row>;<col>R`).
        // Kitty modified F3 with event type (`\x1b[1;2:1R`) contains `:` and is excluded.
        b'R' => {
            let params = body.strip_prefix(b"?").unwrap_or(body);
            let mut parts = params.split(|&b| b == b';');
            let first = parts.next();
            let second = parts.next();
            let third = parts.next();
            matches!((first, second, third), (Some(a), Some(b), None)
                if !a.is_empty()
                    && !b.is_empty()
                    && a.iter().all(u8::is_ascii_digit)
                    && b.iter().all(u8::is_ascii_digit))
        }
        // DSR status & color-scheme reports (`\x1b[0n`, `\x1b[?997;1n`, etc.).
        b'n' => {
            let params = body.strip_prefix(b"?").unwrap_or(body);
            !params.is_empty() && params.iter().all(|&b| b.is_ascii_digit() || b == b';')
        }
        // XTSMGRAPHICS reply (`\x1b[?...S`).
        b'S' => body.starts_with(b"?"),
        // XTQMODKEYS reply (`\x1b[>4;...m`).
        b'm' => body.starts_with(b">"),
        _ => false,
    }
}

fn parse_csi_modifiers(mask: u8) -> KeyModifiers {
    let bits = mask.saturating_sub(1);
    let mut modifiers = KeyModifiers::empty();
    if bits & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    if bits & 8 != 0 {
        modifiers |= KeyModifiers::SUPER;
    }
    if bits & 16 != 0 {
        modifiers |= KeyModifiers::HYPER;
    }
    if bits & 32 != 0 {
        modifiers |= KeyModifiers::META;
    }
    modifiers
}

fn parse_csi_modifier_state(mask: u8) -> KeyEventState {
    let bits = mask.saturating_sub(1);
    let mut state = KeyEventState::empty();
    if bits & 64 != 0 {
        state |= KeyEventState::CAPS_LOCK;
    }
    if bits & 128 != 0 {
        state |= KeyEventState::NUM_LOCK;
    }
    state
}

fn parse_csi_event_kind(code: u8) -> Option<KeyEventKind> {
    match code {
        1 => Some(KeyEventKind::Press),
        2 => Some(KeyEventKind::Repeat),
        3 => Some(KeyEventKind::Release),
        _ => None,
    }
}

/// Parse Kitty/xterm `modifiers[:event-type]` field (empty modifier defaults to 1).
fn parse_modifier_and_kind(field: &str) -> Option<(KeyModifiers, KeyEventKind, KeyEventState)> {
    let mut sub = field.split(':');
    let mod_str = sub.next()?;
    let mask = if mod_str.is_empty() {
        1u8
    } else {
        mod_str.parse::<u8>().ok()?
    };
    let kind = match sub.next() {
        None | Some("") => KeyEventKind::Press,
        Some(k) => parse_csi_event_kind(k.parse::<u8>().ok()?)?,
    };
    if sub.next().is_some() {
        return None;
    }
    Some((
        parse_csi_modifiers(mask),
        kind,
        parse_csi_modifier_state(mask),
    ))
}

fn decode_csi_key(raw: &[u8]) -> Option<KeyEvent> {
    let rest = raw.strip_prefix(b"\x1b[")?;
    let (&final_byte, body_bytes) = rest.split_last()?;
    let body = std::str::from_utf8(body_bytes).ok()?;

    if body.is_empty() {
        return match final_byte {
            b'A' => Some(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            b'B' => Some(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            b'C' => Some(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
            b'D' => Some(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
            b'E' => Some(KeyEvent::new(KeyCode::KeypadBegin, KeyModifiers::NONE)),
            b'F' => Some(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
            b'H' => Some(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
            b'P' => Some(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE)),
            b'Q' => Some(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE)),
            b'R' => Some(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE)),
            b'S' => Some(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE)),
            b'Z' => Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
            b'a' => Some(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT)),
            b'b' => Some(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT)),
            b'c' => Some(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT)),
            b'd' => Some(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT)),
            _ => None,
        };
    }

    match final_byte {
        b'u' => decode_kitty_csi_u(body),
        b'~' => decode_csi_tilde(body),
        b'A' | b'B' | b'C' | b'D' | b'E' | b'F' | b'H' | b'P' | b'Q' | b'R' | b'S' | b'Z' => {
            decode_csi_modified_letter(body, final_byte)
        }
        _ => None,
    }
}

fn decode_csi_modified_letter(body: &str, final_byte: u8) -> Option<KeyEvent> {
    let mut parts = body.split(';');
    let first = parts.next()?;
    if !matches!(first, "" | "1") {
        return None;
    }
    let mod_field = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let (mut modifiers, kind, state) = parse_modifier_and_kind(mod_field)?;
    let code = match final_byte {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'E' => KeyCode::KeypadBegin,
        b'F' => KeyCode::End,
        b'H' => KeyCode::Home,
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        b'Z' => {
            modifiers |= KeyModifiers::SHIFT;
            KeyCode::BackTab
        }
        _ => return None,
    };
    Some(KeyEvent::new_with_kind_and_state(
        code, modifiers, kind, state,
    ))
}

fn decode_csi_tilde(body: &str) -> Option<KeyEvent> {
    let mut parts = body.split(';');
    let first = parts.next()?.parse::<u16>().ok()?;
    let second = parts.next();
    let third = parts.next();
    if parts.next().is_some() {
        return None;
    }

    // xterm modifyOtherKeys: `CSI 27 ; <modifier> ; <codepoint> ~`
    if first == 27 {
        let mod_mask = second?.parse::<u8>().ok()?;
        let codepoint = third?.parse::<u32>().ok()?;
        let modifiers = parse_csi_modifiers(mod_mask);
        let state = parse_csi_modifier_state(mod_mask);
        let code = match codepoint {
            27 => KeyCode::Esc,
            13 => KeyCode::Enter,
            9 if modifiers.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
            9 => KeyCode::Tab,
            8 | 127 => KeyCode::Backspace,
            cp => KeyCode::Char(char::from_u32(cp)?),
        };
        return Some(KeyEvent::new_with_kind_and_state(
            code,
            modifiers,
            KeyEventKind::Press,
            state,
        ));
    }

    if third.is_some() {
        return None;
    }
    let (modifiers, kind, state) = match second {
        Some(field) => parse_modifier_and_kind(field)?,
        None => (KeyModifiers::NONE, KeyEventKind::Press, KeyEventState::NONE),
    };
    let code = match first {
        1 | 7 => KeyCode::Home,
        2 => KeyCode::Insert,
        3 => KeyCode::Delete,
        4 | 8 => KeyCode::End,
        5 => KeyCode::PageUp,
        6 => KeyCode::PageDown,
        v @ 11..=15 => KeyCode::F((v - 10) as u8),
        v @ 17..=21 => KeyCode::F((v - 11) as u8),
        v @ 23..=26 => KeyCode::F((v - 12) as u8),
        v @ 28..=29 => KeyCode::F((v - 15) as u8),
        v @ 31..=34 => KeyCode::F((v - 17) as u8),
        _ => return None,
    };
    Some(KeyEvent::new_with_kind_and_state(
        code, modifiers, kind, state,
    ))
}

fn decode_kitty_csi_u(body: &str) -> Option<KeyEvent> {
    let mut fields = body.split(';');
    let mut codepoints = fields.next()?.split(':');
    let codepoint = codepoints.next()?.parse::<u32>().ok()?;
    let shifted = codepoints
        .next()
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
        .and_then(char::from_u32);

    let (mut modifiers, kind, state_from_modifiers) = match fields.next() {
        Some(field) if !field.is_empty() => parse_modifier_and_kind(field)?,
        _ => (KeyModifiers::NONE, KeyEventKind::Press, KeyEventState::NONE),
    };

    let (mut code, state_from_key) =
        if let Some((special, state)) = translate_kitty_functional_key(codepoint) {
            (special, state)
        } else {
            let c = char::from_u32(codepoint)?;
            let code = match c {
                '\x1b' => KeyCode::Esc,
                '\r' => KeyCode::Enter,
                '\t' if modifiers.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
                '\t' => KeyCode::Tab,
                '\x7f' => KeyCode::Backspace,
                _ => KeyCode::Char(c),
            };
            (code, KeyEventState::NONE)
        };

    if let KeyCode::Modifier(modifier_key) = code {
        match modifier_key {
            ModifierKeyCode::LeftAlt | ModifierKeyCode::RightAlt => {
                modifiers.insert(KeyModifiers::ALT)
            }
            ModifierKeyCode::LeftControl | ModifierKeyCode::RightControl => {
                modifiers.insert(KeyModifiers::CONTROL)
            }
            ModifierKeyCode::LeftShift | ModifierKeyCode::RightShift => {
                modifiers.insert(KeyModifiers::SHIFT)
            }
            ModifierKeyCode::LeftSuper | ModifierKeyCode::RightSuper => {
                modifiers.insert(KeyModifiers::SUPER)
            }
            ModifierKeyCode::LeftHyper | ModifierKeyCode::RightHyper => {
                modifiers.insert(KeyModifiers::HYPER)
            }
            ModifierKeyCode::LeftMeta | ModifierKeyCode::RightMeta => {
                modifiers.insert(KeyModifiers::META)
            }
            _ => {}
        }
    }

    if modifiers.contains(KeyModifiers::SHIFT) {
        if let Some(shifted_c) = shifted {
            code = KeyCode::Char(shifted_c);
            modifiers.remove(KeyModifiers::SHIFT);
        }
    }

    Some(KeyEvent::new_with_kind_and_state(
        code,
        modifiers,
        kind,
        state_from_key | state_from_modifiers,
    ))
}

fn translate_kitty_functional_key(codepoint: u32) -> Option<(KeyCode, KeyEventState)> {
    let keypad = match codepoint {
        57399 => Some(KeyCode::Char('0')),
        57400 => Some(KeyCode::Char('1')),
        57401 => Some(KeyCode::Char('2')),
        57402 => Some(KeyCode::Char('3')),
        57403 => Some(KeyCode::Char('4')),
        57404 => Some(KeyCode::Char('5')),
        57405 => Some(KeyCode::Char('6')),
        57406 => Some(KeyCode::Char('7')),
        57407 => Some(KeyCode::Char('8')),
        57408 => Some(KeyCode::Char('9')),
        57409 => Some(KeyCode::Char('.')),
        57410 => Some(KeyCode::Char('/')),
        57411 => Some(KeyCode::Char('*')),
        57412 => Some(KeyCode::Char('-')),
        57413 => Some(KeyCode::Char('+')),
        57414 => Some(KeyCode::Enter),
        57415 => Some(KeyCode::Char('=')),
        57416 => Some(KeyCode::Char(',')),
        57417 => Some(KeyCode::Left),
        57418 => Some(KeyCode::Right),
        57419 => Some(KeyCode::Up),
        57420 => Some(KeyCode::Down),
        57421 => Some(KeyCode::PageUp),
        57422 => Some(KeyCode::PageDown),
        57423 => Some(KeyCode::Home),
        57424 => Some(KeyCode::End),
        57425 => Some(KeyCode::Insert),
        57426 => Some(KeyCode::Delete),
        57427 => Some(KeyCode::KeypadBegin),
        _ => None,
    };
    if let Some(code) = keypad {
        return Some((code, KeyEventState::KEYPAD));
    }

    let special = match codepoint {
        57358 => KeyCode::CapsLock,
        57359 => KeyCode::ScrollLock,
        57360 => KeyCode::NumLock,
        57361 => KeyCode::PrintScreen,
        57362 => KeyCode::Pause,
        57363 => KeyCode::Menu,
        57376..=57398 => KeyCode::F((codepoint - 57376 + 13) as u8),
        57428 => KeyCode::Media(MediaKeyCode::Play),
        57429 => KeyCode::Media(MediaKeyCode::Pause),
        57430 => KeyCode::Media(MediaKeyCode::PlayPause),
        57431 => KeyCode::Media(MediaKeyCode::Reverse),
        57432 => KeyCode::Media(MediaKeyCode::Stop),
        57433 => KeyCode::Media(MediaKeyCode::FastForward),
        57434 => KeyCode::Media(MediaKeyCode::Rewind),
        57435 => KeyCode::Media(MediaKeyCode::TrackNext),
        57436 => KeyCode::Media(MediaKeyCode::TrackPrevious),
        57437 => KeyCode::Media(MediaKeyCode::Record),
        57438 => KeyCode::Media(MediaKeyCode::LowerVolume),
        57439 => KeyCode::Media(MediaKeyCode::RaiseVolume),
        57440 => KeyCode::Media(MediaKeyCode::MuteVolume),
        57441 => KeyCode::Modifier(ModifierKeyCode::LeftShift),
        57442 => KeyCode::Modifier(ModifierKeyCode::LeftControl),
        57443 => KeyCode::Modifier(ModifierKeyCode::LeftAlt),
        57444 => KeyCode::Modifier(ModifierKeyCode::LeftSuper),
        57445 => KeyCode::Modifier(ModifierKeyCode::LeftHyper),
        57446 => KeyCode::Modifier(ModifierKeyCode::LeftMeta),
        57447 => KeyCode::Modifier(ModifierKeyCode::RightShift),
        57448 => KeyCode::Modifier(ModifierKeyCode::RightControl),
        57449 => KeyCode::Modifier(ModifierKeyCode::RightAlt),
        57450 => KeyCode::Modifier(ModifierKeyCode::RightSuper),
        57451 => KeyCode::Modifier(ModifierKeyCode::RightHyper),
        57452 => KeyCode::Modifier(ModifierKeyCode::RightMeta),
        57453 => KeyCode::Modifier(ModifierKeyCode::IsoLevel3Shift),
        57454 => KeyCode::Modifier(ModifierKeyCode::IsoLevel5Shift),
        _ => return None,
    };
    Some((special, KeyEventState::NONE))
}

#[derive(Debug, Clone, Copy)]
struct Win32Key {
    vk: u16,
    uc: u16,
    key_down: bool,
    control_state: u32,
}

enum Win32Decoded {
    HighSurrogate(u16),
    LowSurrogate(u16),
    Event(Option<KeyEvent>),
}

/// Parse ConPTY Win32 Input Mode: `\x1b[Vk;Sc;Uc;Kd;Cs;Rc_`.
fn parse_win32_input_mode(raw: &[u8]) -> Option<Win32Key> {
    let body = raw.strip_prefix(b"\x1b[")?.strip_suffix(b"_")?;
    if body.is_empty() || !body.iter().all(|&b| b.is_ascii_digit() || b == b';') {
        return None;
    }
    let body = std::str::from_utf8(body).ok()?;
    let mut parts = body.split(';');
    let parse_u16 = |s: Option<&str>, default: u16| -> Option<u16> {
        match s {
            None | Some("") => Some(default),
            Some(v) => v.parse::<u16>().ok(),
        }
    };
    let parse_u32 = |s: Option<&str>, default: u32| -> Option<u32> {
        match s {
            None | Some("") => Some(default),
            Some(v) => v.parse::<u32>().ok(),
        }
    };
    let vk = parse_u16(parts.next(), 0)?;
    let _sc = parse_u16(parts.next(), 0)?;
    let uc = parse_u16(parts.next(), 0)?;
    let kd = parse_u16(parts.next(), 0)?;
    let cs = parse_u32(parts.next(), 0)?;
    let _rc = parse_u16(parts.next(), 1)?;
    if parts.next().is_some() {
        return None;
    }
    Some(Win32Key {
        vk,
        uc,
        key_down: kd != 0,
        control_state: cs,
    })
}

fn win32_modifiers_and_state(cs: u32, vk: u16) -> (KeyModifiers, KeyEventState) {
    let mut modifiers = KeyModifiers::empty();
    if cs & SHIFT_PRESSED != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if cs & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    if cs & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    let mut state = KeyEventState::empty();
    if cs & CAPSLOCK_ON != 0 {
        state |= KeyEventState::CAPS_LOCK;
    }
    if cs & NUMLOCK_ON != 0 {
        state |= KeyEventState::NUM_LOCK;
    }
    if (0x60..=0x6f).contains(&vk) {
        state |= KeyEventState::KEYPAD;
    }
    (modifiers, state)
}

fn decode_win32_key(key: Win32Key) -> Win32Decoded {
    let (modifiers, state) = win32_modifiers_and_state(key.control_state, key.vk);
    let kind = if key.key_down {
        KeyEventKind::Press
    } else {
        KeyEventKind::Release
    };

    // Windows Alt+Numpad code completion arrives on VK_MENU key-up with non-zero uChar.
    if key.vk == 0x12 && !key.key_down && key.uc != 0 {
        return match key.uc {
            0xD800..=0xDBFF => Win32Decoded::HighSurrogate(key.uc),
            0xDC00..=0xDFFF => Win32Decoded::LowSurrogate(key.uc),
            uc => Win32Decoded::Event(char::from_u32(u32::from(uc)).map(|c| {
                KeyEvent::new_with_kind_and_state(KeyCode::Char(c), modifiers, kind, state)
            })),
        };
    }

    // Ignore numpad digits used to enter Alt codes (matching crossterm Windows).
    if (0x60..=0x69).contains(&key.vk) && modifiers == KeyModifiers::ALT && key.uc == 0 {
        return Win32Decoded::Event(None);
    }

    let named = match key.vk {
        // Standalone modifier key press/release: pass through with `key: None` so
        // ConPTY keeps balanced modifier down/up state when overlays take focus.
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => return Win32Decoded::Event(None),
        0x08 => Some(KeyCode::Backspace),
        0x09 if modifiers.contains(KeyModifiers::SHIFT) => Some(KeyCode::BackTab),
        0x09 => Some(KeyCode::Tab),
        0x0D => Some(KeyCode::Enter),
        0x13 => Some(KeyCode::Pause),
        0x14 => Some(KeyCode::CapsLock),
        0x1B => Some(KeyCode::Esc),
        0x21 => Some(KeyCode::PageUp),
        0x22 => Some(KeyCode::PageDown),
        0x23 => Some(KeyCode::End),
        0x24 => Some(KeyCode::Home),
        0x25 => Some(KeyCode::Left),
        0x26 => Some(KeyCode::Up),
        0x27 => Some(KeyCode::Right),
        0x28 => Some(KeyCode::Down),
        0x2C => Some(KeyCode::PrintScreen),
        0x2D => Some(KeyCode::Insert),
        0x2E => Some(KeyCode::Delete),
        0x5D => Some(KeyCode::Menu),
        0x70..=0x87 => Some(KeyCode::F((key.vk - 0x70 + 1) as u8)),
        0x90 => Some(KeyCode::NumLock),
        0x91 => Some(KeyCode::ScrollLock),
        _ => None,
    };
    if let Some(code) = named {
        return Win32Decoded::Event(Some(KeyEvent::new_with_kind_and_state(
            code, modifiers, kind, state,
        )));
    }

    match key.uc {
        0xD800..=0xDBFF => Win32Decoded::HighSurrogate(key.uc),
        0xDC00..=0xDFFF => Win32Decoded::LowSurrogate(key.uc),
        0x20..=0xD7FF | 0xE000..=0xFFFF => {
            Win32Decoded::Event(char::from_u32(u32::from(key.uc)).map(|c| {
                KeyEvent::new_with_kind_and_state(KeyCode::Char(c), modifiers, kind, state)
            }))
        }
        0x00..=0x1F => {
            let code = if key.vk == 0 {
                match key.uc {
                    0x08 => Some(KeyCode::Backspace),
                    0x09 if modifiers.contains(KeyModifiers::SHIFT) => Some(KeyCode::BackTab),
                    0x09 => Some(KeyCode::Tab),
                    0x0D => Some(KeyCode::Enter),
                    0x1B => Some(KeyCode::Esc),
                    _ => None,
                }
            } else {
                let shift = modifiers.contains(KeyModifiers::SHIFT);
                let caps = state.contains(KeyEventState::CAPS_LOCK);
                win32_vk_char_fallback(key.vk, shift, caps).map(KeyCode::Char)
            };
            Win32Decoded::Event(
                code.map(|c| KeyEvent::new_with_kind_and_state(c, modifiers, kind, state)),
            )
        }
    }
}

fn win32_vk_char_fallback(vk: u16, shift: bool, caps: bool) -> Option<char> {
    match vk {
        0x20 => Some(' '),
        0x30..=0x39 => Some(vk as u8 as char),
        0x41..=0x5A => {
            let upper = vk as u8;
            Some(if shift ^ caps { upper } else { upper + 32 } as char)
        }
        0x60..=0x69 => Some((b'0' + (vk - 0x60) as u8) as char),
        0x6A => Some('*'),
        0x6B => Some('+'),
        0x6D => Some('-'),
        0x6E => Some('.'),
        0x6F => Some('/'),
        0xBA => Some(if shift { ':' } else { ';' }),
        0xBB => Some(if shift { '+' } else { '=' }),
        0xBC => Some(if shift { '<' } else { ',' }),
        0xBD => Some(if shift { '_' } else { '-' }),
        0xBE => Some(if shift { '>' } else { '.' }),
        0xBF => Some(if shift { '?' } else { '/' }),
        0xC0 => Some(if shift { '~' } else { '`' }),
        0xDB => Some(if shift { '{' } else { '[' }),
        0xDC => Some(if shift { '|' } else { '\\' }),
        0xDD => Some(if shift { '}' } else { ']' }),
        0xDE => Some(if shift { '"' } else { '\'' }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Mouse {
            button: u16,
            release: bool,
            x: u16,
            y: u16,
            raw: Vec<u8>,
        },
        Passthrough(Vec<u8>),
        PasteStart(Vec<u8>),
        PasteEnd(Vec<u8>),
        Chunk {
            raw: Vec<u8>,
            key: Option<KeyEvent>,
            in_paste: bool,
        },
    }

    fn collect(bytes: &[u8], mouse_active: bool, flush: bool) -> Vec<Event> {
        let mut decoder = InputDecoder::default();
        let mut out = Vec::new();
        let mut record = |ev: DecodedInput<'_>| match ev {
            DecodedInput::Mouse(r) => out.push(Event::Mouse {
                button: r.button,
                release: r.release,
                x: r.x,
                y: r.y,
                raw: r.raw_bytes().to_vec(),
            }),
            DecodedInput::Passthrough(raw) => out.push(Event::Passthrough(raw.to_vec())),
            DecodedInput::PasteStart(raw) => out.push(Event::PasteStart(raw.to_vec())),
            DecodedInput::PasteEnd(raw) => out.push(Event::PasteEnd(raw.to_vec())),
            DecodedInput::Chunk { chunk, in_paste } => out.push(Event::Chunk {
                raw: chunk.raw.to_vec(),
                key: chunk.key,
                in_paste,
            }),
        };
        decoder.feed(bytes, mouse_active, &mut record);
        if flush {
            decoder.flush(&mut record);
        }
        out
    }

    #[test]
    fn decodes_legacy_unix_keys_arrows_and_utf8() {
        let events = collect(
            b"\x1be\x1bE\x1b[A\x1b[1;5C\x1bOD\x03\r\t\x1b[Z\x7f",
            true,
            true,
        );
        let keys: Vec<_> = events
            .iter()
            .map(|e| match e {
                Event::Chunk {
                    key,
                    in_paste: false,
                    ..
                } => *key,
                other => panic!("unexpected event: {other:?}"),
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                Some(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::ALT)),
                Some(KeyEvent::new(
                    KeyCode::Char('E'),
                    KeyModifiers::ALT | KeyModifiers::SHIFT
                )),
                Some(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
                Some(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL)),
                Some(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
                Some(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                Some(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                Some(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
                Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
                Some(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
            ]
        );

        // UTF-8 multibyte character (including Alt+UTF-8) split across reads.
        let utf8 = "界\x1b中🦀".as_bytes();
        for split in 0..=utf8.len() {
            let mut d = InputDecoder::default();
            let mut got = Vec::new();
            for part in [&utf8[..split], &utf8[split..]] {
                d.feed(part, true, |ev| {
                    if let DecodedInput::Chunk { chunk, in_paste } = ev {
                        assert!(!in_paste);
                        got.push((chunk.raw.to_vec(), chunk.key));
                    }
                });
            }
            assert!(!d.has_pending());
            assert_eq!(
                got,
                vec![
                    (
                        "界".as_bytes().to_vec(),
                        Some(KeyEvent::new(KeyCode::Char('界'), KeyModifiers::NONE))
                    ),
                    (
                        "\x1b中".as_bytes().to_vec(),
                        Some(KeyEvent::new(KeyCode::Char('中'), KeyModifiers::ALT))
                    ),
                    (
                        "🦀".as_bytes().to_vec(),
                        Some(KeyEvent::new(KeyCode::Char('🦀'), KeyModifiers::NONE))
                    ),
                ]
            );
        }
    }

    #[test]
    fn decodes_kitty_csi_u_and_modify_other_keys_even_when_split() {
        let stream =
            b"\x1b[101;3u\x1b[101;3:2u\x1b[101;3:3u\x1b[27u\x1b[27;3;101~\x1b[27;5;13~\x1b[1;2:3A";
        for split in 0..=stream.len() {
            let mut d = InputDecoder::default();
            let mut got = Vec::new();
            for part in [&stream[..split], &stream[split..]] {
                d.feed(part, true, |ev| match ev {
                    DecodedInput::Chunk {
                        chunk,
                        in_paste: false,
                    } => got.push((chunk.raw.to_vec(), chunk.key)),
                    other => panic!("unexpected {other:?}"),
                });
            }
            assert!(!d.has_pending(), "split={split}");
            assert_eq!(
                got,
                vec![
                    (
                        b"\x1b[101;3u".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[101;3:2u".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Repeat
                        ))
                    ),
                    (
                        b"\x1b[101;3:3u".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Release
                        ))
                    ),
                    (
                        b"\x1b[27u".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Esc,
                            KeyModifiers::NONE,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[27;3;101~".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[27;5;13~".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Enter,
                            KeyModifiers::CONTROL,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[1;2:3A".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Up,
                            KeyModifiers::SHIFT,
                            KeyEventKind::Release
                        ))
                    ),
                ],
                "split={split}"
            );
        }
    }

    #[test]
    fn decodes_win32_input_mode_alt_e_releases_and_utf16_surrogates() {
        // Alt+E press (uChar='e'), Alt+E press (uChar=0 fallback), Alt+E release,
        // Esc press/release, bare LeftAlt press/release, and UTF-16 surrogate pair for '🦀'.
        let stream = concat!(
            "\x1b[69;18;101;1;2;1_",
            "\x1b[69;18;0;1;2;1_",
            "\x1b[69;18;101;0;2;1_",
            "\x1b[27;1;27;1;0;1_",
            "\x1b[18;56;0;1;2;1_",
            "\x1b[0;0;55358;1;0;1_",
            "\x1b[0;0;56704;1;0;1_",
            "\x1b[0;0;55358;0;0;1_",
            "\x1b[0;0;56704;0;0;1_"
        )
        .as_bytes();

        for split in 0..=stream.len() {
            let mut d = InputDecoder::default();
            let mut got = Vec::new();
            for part in [&stream[..split], &stream[split..]] {
                d.feed(part, true, |ev| match ev {
                    DecodedInput::Chunk {
                        chunk,
                        in_paste: false,
                    } => got.push((chunk.raw.to_vec(), chunk.key)),
                    other => panic!("unexpected {other:?}"),
                });
            }
            assert!(!d.has_pending(), "split={split}");
            assert_eq!(
                got,
                vec![
                    (
                        b"\x1b[69;18;101;1;2;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[69;18;0;1;2;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[69;18;101;0;2;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('e'),
                            KeyModifiers::ALT,
                            KeyEventKind::Release
                        ))
                    ),
                    (
                        b"\x1b[27;1;27;1;0;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Esc,
                            KeyModifiers::NONE,
                            KeyEventKind::Press
                        ))
                    ),
                    // Bare VK_MENU modifier stays `key: None` so ConPTY keeps balanced state.
                    (b"\x1b[18;56;0;1;2;1_".to_vec(), None),
                    (
                        b"\x1b[0;0;55358;1;0;1_\x1b[0;0;56704;1;0;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('🦀'),
                            KeyModifiers::NONE,
                            KeyEventKind::Press
                        ))
                    ),
                    (
                        b"\x1b[0;0;55358;0;0;1_\x1b[0;0;56704;0;0;1_".to_vec(),
                        Some(KeyEvent::new_with_kind(
                            KeyCode::Char('🦀'),
                            KeyModifiers::NONE,
                            KeyEventKind::Release
                        ))
                    ),
                ],
                "split={split}"
            );
        }
    }

    #[test]
    fn single_read_bracketed_paste_splits_strictly_into_three_segments() {
        let events = collect(b"a\x1b[200~\x1be\x1b[201~b", true, false);
        assert_eq!(
            events,
            vec![
                Event::Chunk {
                    raw: b"a".to_vec(),
                    key: Some(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
                    in_paste: false,
                },
                Event::PasteStart(b"\x1b[200~".to_vec()),
                Event::Chunk {
                    raw: b"\x1be".to_vec(),
                    key: None,
                    in_paste: true,
                },
                Event::PasteEnd(b"\x1b[201~".to_vec()),
                Event::Chunk {
                    raw: b"b".to_vec(),
                    key: Some(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
                    in_paste: false,
                },
            ]
        );

        // Also verify arbitrary byte splits keep every payload byte in_paste=true
        // and reconstruct the exact original stream.
        let raw = b"a\x1b[200~\x1be\x1b[<0;10;1M\x1b[20\x1b[201~b";
        for split in 0..=raw.len() {
            let mut d = InputDecoder::default();
            let mut rebuilt = Vec::new();
            let mut paste_bytes = Vec::new();
            let mut non_paste_chunks = Vec::new();
            for part in [&raw[..split], &raw[split..]] {
                d.feed(part, true, |ev| match ev {
                    DecodedInput::PasteStart(b) | DecodedInput::PasteEnd(b) => {
                        rebuilt.extend_from_slice(b);
                    }
                    DecodedInput::Chunk { chunk, in_paste } => {
                        rebuilt.extend_from_slice(chunk.raw);
                        if in_paste {
                            assert!(chunk.key.is_none());
                            paste_bytes.extend_from_slice(chunk.raw);
                        } else {
                            non_paste_chunks.push(chunk.raw.to_vec());
                        }
                    }
                    other => panic!("unexpected {other:?} at split={split}"),
                });
            }
            assert!(!d.has_pending());
            assert_eq!(rebuilt, raw);
            assert_eq!(paste_bytes, b"\x1be\x1b[<0;10;1M\x1b[20");
            assert_eq!(non_paste_chunks, vec![b"a".to_vec(), b"b".to_vec()]);
        }
    }

    #[test]
    fn only_the_default_detach_key_matches_decoded_ctrl_bracket() {
        for bytes in [
            b"\x1d".as_slice(),
            b"\x1b[93;5u",
            b"\x1b[93;5:2u",
            b"\x1b[27;5;93~",
            b"\x1b[221;27;93;1;8;1_",
        ] {
            for cut in 0..=bytes.len() {
                let mut decoder = InputDecoder::default();
                let mut count = 0;
                for part in [&bytes[..cut], &bytes[cut..]] {
                    decoder.feed(part, false, |ev| {
                        assert!(!ev.is_detach(None));
                        assert!(!ev.is_detach(Some(0x1c)));
                        count += usize::from(ev.is_detach(Some(0x1d)));
                    });
                }
                assert_eq!(count, 1, "missed {bytes:?} split at {cut}");
            }
        }
        let mut decoder = InputDecoder::default();
        for bytes in [
            b"\x1b[93;5:3u".as_slice(), // release
            b"\x1b[93;7u",              // Alt+Ctrl+]
            b"\x1b[200~\x1d\x1b[93;5u\x1b[201~",
            b"\x1b]11;\x1d[93;5u\x07",
        ] {
            decoder.feed(bytes, false, |ev| {
                assert!(!ev.is_detach(Some(0x1d)), "{ev:?}")
            });
        }
    }

    #[test]
    fn paste_chunks_keep_utf8_scalars_intact_across_reads() {
        let text = "aé中🦀b";
        for chunk_size in 1..=text.len() {
            let mut decoder = InputDecoder::default();
            let mut received = String::new();
            decoder.feed(PASTE_START, false, |_| {});
            for part in text.as_bytes().chunks(chunk_size) {
                decoder.feed(part, false, |ev| match ev {
                    DecodedInput::Chunk {
                        chunk,
                        in_paste: true,
                    } => {
                        received.push_str(std::str::from_utf8(chunk.raw).unwrap());
                    }
                    _ => panic!("unexpected event {ev:?}"),
                });
                assert_eq!(decoder.pending_timeout(), None);
            }
            decoder.feed(PASTE_END, false, |ev| {
                assert!(matches!(ev, DecodedInput::PasteEnd(_)))
            });
            assert_eq!(received, text);
            assert!(!decoder.has_pending());
        }
    }

    #[test]
    fn paste_drain_preserves_partial_text_before_a_split_terminator() {
        let mut decoder = InputDecoder::default();
        decoder.feed(b"\x1b[200~before\xe4\xb8\x1b[20", false, |_| {});
        let mut raw = Vec::new();
        decoder.drain_raw_reset(|bytes, in_paste| {
            assert!(in_paste);
            raw.extend_from_slice(bytes);
        });
        assert_eq!(raw, b"\xe4\xb8\x1b[20");
        assert!(!decoder.has_pending());
        assert!(!decoder.in_paste());
    }

    #[test]
    fn lone_esc_and_alt_introducers_flush_as_keys_through_chunk_pipeline() {
        for (raw, expected) in [
            (
                b"\x1b".as_slice(),
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            ),
            (
                b"\x1b[",
                KeyEvent::new(KeyCode::Char('['), KeyModifiers::ALT),
            ),
            (
                b"\x1bO",
                KeyEvent::new(KeyCode::Char('O'), KeyModifiers::ALT | KeyModifiers::SHIFT),
            ),
            (
                b"\x1b]",
                KeyEvent::new(KeyCode::Char(']'), KeyModifiers::ALT),
            ),
            (
                b"\x1b_",
                KeyEvent::new(KeyCode::Char('_'), KeyModifiers::ALT),
            ),
            (
                b"\x1bP",
                KeyEvent::new(KeyCode::Char('P'), KeyModifiers::ALT | KeyModifiers::SHIFT),
            ),
        ] {
            let mut d = InputDecoder::default();
            let mut events = Vec::new();
            d.feed(raw, true, |ev| events.push(format!("{ev:?}")));
            assert!(events.is_empty(), "{raw:?} should wait for timeout");
            assert_eq!(d.pending_timeout(), Some(INPUT_TIMEOUT));

            let mut flushed = Vec::new();
            d.flush(|ev| match ev {
                DecodedInput::Chunk {
                    chunk,
                    in_paste: false,
                } => flushed.push((chunk.raw.to_vec(), chunk.key)),
                other => panic!("unexpected {other:?}"),
            });
            assert!(!d.has_pending());
            assert_eq!(flushed, vec![(raw.to_vec(), Some(expected))]);
        }
    }

    #[test]
    fn terminal_query_responses_and_focus_reports_bypass_intercept() {
        let replies: &[&[u8]] = &[
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[?62;4c",
            b"\x1b[>1;10;0c",
            b"\x1b[?2026;2$y",
            b"\x1b[?31u",
            b"\x1b[4;600;800t",
            b"\x1b[6;16;8t",
            b"\x1b[12;34R",
            b"\x1b[?12;34R",
            b"\x1b[?997;1n",
            b"\x1b[0n",
            b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07",
            b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\",
            b"\x1b_Gi=1;OK\x1b\\",
            b"\x1bP>|ghostty 1.0\x1b\\",
        ];
        for &reply in replies {
            for split in 0..=reply.len() {
                let mut d = InputDecoder::default();
                let mut got = Vec::new();
                for part in [&reply[..split], &reply[split..]] {
                    d.feed(part, true, |ev| match ev {
                        DecodedInput::Passthrough(raw) => got.push(raw.to_vec()),
                        other => panic!(
                            "reply {:?} split={split} unexpectedly emitted {other:?}",
                            String::from_utf8_lossy(reply)
                        ),
                    });
                }
                assert!(
                    !d.has_pending(),
                    "reply {:?} left pending bytes at split={split}",
                    String::from_utf8_lossy(reply)
                );
                assert_eq!(got, vec![reply.to_vec()]);
            }
        }
    }

    #[test]
    fn mouse_reports_only_strip_when_mouse_active_and_handle_mixed_splits() {
        // When mouse_active=false, valid SGR mouse passes through untouched.
        assert_eq!(
            collect(b"\x1b[<0;10;5M", false, true),
            vec![Event::Passthrough(b"\x1b[<0;10;5M".to_vec())]
        );

        // Ported legacy mixed split test from mouse.rs: invalid SGR reports and
        // lone ESC before an SGR mouse report stay lossless across every split.
        let raw = b"a\x1b[A\x1b[<1;0;3M\x1b[<0;65536;2M\x1b\x1b[<32;12;5mz\x1b";
        for split in 0..=raw.len() {
            let mut d = InputDecoder::default();
            let mut out = Vec::new();
            let mut hits = Vec::new();
            let mut handle = |ev: DecodedInput<'_>| match ev {
                DecodedInput::Mouse(r) => hits.push((r.x, r.y)),
                DecodedInput::Passthrough(b)
                | DecodedInput::PasteStart(b)
                | DecodedInput::PasteEnd(b) => out.extend_from_slice(b),
                DecodedInput::Chunk { chunk, .. } => out.extend_from_slice(chunk.raw),
            };
            for part in [&raw[..split], &raw[split..]] {
                d.feed(part, true, &mut handle);
            }
            d.flush(&mut handle);
            assert_eq!(hits, [(12, 5)], "split={split}");
            assert_eq!(
                out, b"a\x1b[A\x1b[<1;0;3M\x1b[<0;65536;2M\x1bz\x1b",
                "split={split}"
            );
        }
    }
}
