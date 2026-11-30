//! Startup-only diagnostic probes for terminal rendering quirks:
//! - East Asian Ambiguous character cell width (`│` U+2502 via CPR delta)
//! - Synchronized Output support (DEC Mode 2026 via DECRQM + DA1 sentinel)

use std::time::Duration;

/// Measured terminal cell width for East Asian Ambiguous box-drawing glyphs (`│`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AmbiguousWidth {
    #[default]
    Unknown,
    /// Rendered as 1 column (matches Unicode default and `rsille-render`).
    Narrow,
    /// Rendered as 2 columns (can misalign borders and block graphics).
    Wide,
}

/// Terminal support for DEC Private Mode 2026 (Synchronized Output).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncUpdateSupport {
    #[default]
    Unknown,
    /// Advertised via DECRPM (`Ps = 1, 2, or 3`).
    Supported,
    /// Explicitly rejected via DECRPM (`Ps = 0 or 4`).
    Unsupported,
    /// Terminal answered DA1 without replying to DECRQM for Mode 2026.
    NotAdvertised,
}

/// Measured non-graphics terminal behavior that affects TUI/raster fidelity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalQuirks {
    pub ambiguous_width: AmbiguousWidth,
    pub sync_update: SyncUpdateSupport,
}

/// Save cursor, query CPR before and after printing `│` (U+2502), restore and
/// clear to end-of-line, query DECRQM for Mode 2026, and end with a DA1
/// sentinel so terminals without DECRQM finish immediately instead of timing out.
#[cfg(any(unix, test))]
const QUIRK_PROBE: &[u8] = b"\x1b7\x1b[6n\xe2\x94\x82\x1b[6n\x1b8\x1b[K\x1b[?2026$p\x1b[c";

#[cfg(any(unix, test))]
#[derive(Default)]
struct QuirkScanner {
    state: ScanState,
    buf: Vec<u8>,
    cpr1: Option<(u16, u16)>,
    cpr2: Option<(u16, u16)>,
    sync_update: Option<SyncUpdateSupport>,
    saw_da1: bool,
}

#[cfg(any(unix, test))]
#[derive(Clone, Copy, Default)]
enum ScanState {
    #[default]
    Idle,
    Esc,
    Csi,
}

#[cfg(any(unix, test))]
impl QuirkScanner {
    fn push(&mut self, byte: u8) -> bool {
        if byte == 0x1b {
            self.state = ScanState::Esc;
            self.buf.clear();
            return false;
        }
        match self.state {
            ScanState::Idle => {}
            ScanState::Esc => {
                if byte == b'[' {
                    self.state = ScanState::Csi;
                    self.buf.clear();
                } else {
                    self.state = ScanState::Idle;
                }
            }
            ScanState::Csi => {
                if (0x40..=0x7e).contains(&byte) {
                    self.handle_csi(byte);
                    self.state = ScanState::Idle;
                    self.buf.clear();
                } else if self.buf.len() < 128 {
                    self.buf.push(byte);
                } else {
                    self.state = ScanState::Idle;
                    self.buf.clear();
                }
            }
        }
        self.saw_da1
    }

    fn handle_csi(&mut self, final_byte: u8) {
        let Ok(params) = std::str::from_utf8(&self.buf) else {
            return;
        };
        match final_byte {
            b'R' => {
                if let Some(pos) = parse_cpr(params) {
                    if self.cpr1.is_none() {
                        self.cpr1 = Some(pos);
                    } else if self.cpr2.is_none() {
                        self.cpr2 = Some(pos);
                    }
                }
            }
            b'y' => {
                if let Some(support) = parse_sync_decrpm(params) {
                    self.sync_update = Some(support);
                }
            }
            b'c' if params.starts_with('?') => {
                self.saw_da1 = true;
            }
            _ => {}
        }
    }

    fn finish(self) -> TerminalQuirks {
        let ambiguous_width = match (self.cpr1, self.cpr2) {
            (Some((r1, c1)), Some((r2, c2))) if r1 == r2 => match c2.checked_sub(c1) {
                Some(1) => AmbiguousWidth::Narrow,
                Some(2) => AmbiguousWidth::Wide,
                _ => AmbiguousWidth::Unknown,
            },
            _ => AmbiguousWidth::Unknown,
        };
        let sync_update = match self.sync_update {
            Some(status) => status,
            None if self.saw_da1 => SyncUpdateSupport::NotAdvertised,
            None => SyncUpdateSupport::Unknown,
        };
        TerminalQuirks {
            ambiguous_width,
            sync_update,
        }
    }
}

#[cfg(any(unix, test))]
fn parse_cpr(params: &str) -> Option<(u16, u16)> {
    let (row, col) = params.split_once(';')?;
    if row.is_empty()
        || col.is_empty()
        || !row.bytes().all(|b| b.is_ascii_digit())
        || !col.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((row.parse().ok()?, col.parse().ok()?))
}

#[cfg(any(unix, test))]
fn parse_sync_decrpm(params: &str) -> Option<SyncUpdateSupport> {
    let inner = params.strip_prefix("?2026;")?.strip_suffix('$')?;
    let status: u8 = inner.parse().ok()?;
    match status {
        1 | 2 | 3 => Some(SyncUpdateSupport::Supported),
        0 | 4 => Some(SyncUpdateSupport::Unsupported),
        _ => None,
    }
}

/// Probes ambiguous-width glyph rendering and DEC Mode 2026 support in one
/// bounded TTY round-trip. Must be called before starting any input reader.
pub fn probe_terminal_quirks(timeout: Duration) -> TerminalQuirks {
    #[cfg(unix)]
    {
        unix::probe(timeout).unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        let _ = timeout;
        TerminalQuirks::default()
    }
}

#[cfg(unix)]
mod unix {
    use super::{QuirkScanner, TerminalQuirks, QUIRK_PROBE};
    use std::{
        fs::{File, OpenOptions},
        io::{self, IsTerminal, Read, Write},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        time::{Duration, Instant},
    };

    struct RawMode {
        fd: libc::c_int,
        saved: libc::termios,
        restored: bool,
    }

    impl RawMode {
        fn acquire(tty: &File) -> io::Result<Self> {
            let mut saved = std::mem::MaybeUninit::uninit();
            // SAFETY: tcgetattr initializes `saved` on success.
            if unsafe { libc::tcgetattr(tty.as_raw_fd(), saved.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let guard = Self {
                fd: tty.as_raw_fd(),
                saved: unsafe { saved.assume_init() },
                restored: false,
            };
            let mut raw = guard.saved;
            raw.c_iflag &= !(libc::IGNBRK
                | libc::BRKINT
                | libc::PARMRK
                | libc::ISTRIP
                | libc::INLCR
                | libc::IGNCR
                | libc::ICRNL
                | libc::IXON);
            raw.c_oflag &= !libc::OPOST;
            raw.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG | libc::IEXTEN);
            raw.c_cflag = (raw.c_cflag & !(libc::CSIZE | libc::PARENB)) | libc::CS8;
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            set_attributes(guard.fd, &raw)?;
            Ok(guard)
        }

        fn restore(&mut self) -> io::Result<()> {
            set_attributes(self.fd, &self.saved)?;
            self.restored = true;
            Ok(())
        }
    }

    impl Drop for RawMode {
        fn drop(&mut self) {
            if !self.restored {
                let _ = self.restore();
            }
        }
    }

    fn set_attributes(fd: libc::c_int, attrs: &libc::termios) -> io::Result<()> {
        loop {
            // SAFETY: fd stays open for the lifetime of RawMode.
            if unsafe { libc::tcsetattr(fd, libc::TCSANOW, attrs) } == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    fn remaining(deadline: Instant) -> Option<Duration> {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    #[cfg(target_os = "macos")]
    fn wait_ready(fd: libc::c_int, for_read: bool, left: Duration) -> io::Result<bool> {
        if fd as usize >= libc::FD_SETSIZE {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "tty fd exceeds select capacity",
            ));
        }
        let mut tv = libc::timeval {
            tv_sec: left.as_secs().min(i32::MAX as u64) as _,
            tv_usec: left.subsec_micros() as _,
        };
        // SAFETY: fd belongs to an open file and fits within FD_SETSIZE.
        let ready = unsafe {
            let mut set = std::mem::zeroed();
            libc::FD_SET(fd, &mut set);
            let null = std::ptr::null_mut();
            let (read, write) = if for_read {
                (&mut set as *mut _, null)
            } else {
                (null, &mut set as *mut _)
            };
            libc::select(fd + 1, read, write, null, &mut tv)
        };
        if ready < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(ready > 0)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn wait_ready(fd: libc::c_int, for_read: bool, left: Duration) -> io::Result<bool> {
        let millis = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let events = if for_read {
            libc::POLLIN
        } else {
            libc::POLLOUT
        };
        let mut pfd = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: single initialized pollfd with bounded timeout.
        if unsafe { libc::poll(&mut pfd, 1, millis) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(pfd.revents & (events | libc::POLLHUP | libc::POLLERR) != 0)
    }

    pub(super) fn probe(timeout: Duration) -> io::Result<TerminalQuirks> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Ok(TerminalQuirks::default());
        }
        let deadline = Instant::now() + timeout;
        let mut tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
            .open("/dev/tty")?;
        // SAFETY: descriptors are live for the duration of the check.
        let session = unsafe { libc::tcgetsid(tty.as_raw_fd()) };
        if session < 0
            || [io::stdin().as_raw_fd(), io::stdout().as_raw_fd()]
                .iter()
                .any(|fd| unsafe { libc::tcgetsid(*fd) } != session)
        {
            return Ok(TerminalQuirks::default());
        }

        let mut raw = RawMode::acquire(&tty)?;
        let mut written = 0;
        while written < QUIRK_PROBE.len() {
            let Some(left) = remaining(deadline) else {
                break;
            };
            match tty.write(&QUIRK_PROBE[written..]) {
                Ok(0) => break,
                Ok(n) => written += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !wait_ready(tty.as_raw_fd(), false, left)? {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    let _ = raw.restore();
                    return Err(e);
                }
            }
        }

        let mut scanner = QuirkScanner::default();
        let mut buf = [0u8; 256];
        while let Some(left) = remaining(deadline) {
            match tty.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if buf[..n].iter().any(|&b| scanner.push(b)) {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    match wait_ready(tty.as_raw_fd(), true, left) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = raw.restore();
        Ok(scanner.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(bytes: &[u8]) -> TerminalQuirks {
        let mut scanner = QuirkScanner::default();
        for &b in bytes {
            if scanner.push(b) {
                break;
            }
        }
        scanner.finish()
    }

    #[test]
    fn parses_narrow_and_wide_ambiguous_glyphs_with_sync_decrpm() {
        let narrow = scan(b"\x1b[12;1R\x1b[12;2R\x1b[?2026;2$y\x1b[?62;4c");
        assert_eq!(narrow.ambiguous_width, AmbiguousWidth::Narrow);
        assert_eq!(narrow.sync_update, SyncUpdateSupport::Supported);

        let wide = scan(b"noise\x1b[5;1R\x1b[5;3R\x1b[?2026;1$y\x1b[?62;4c");
        assert_eq!(wide.ambiguous_width, AmbiguousWidth::Wide);
        assert_eq!(wide.sync_update, SyncUpdateSupport::Supported);
    }

    #[test]
    fn distinguishes_rejected_and_unadvertised_sync_update_modes() {
        let rejected = scan(b"\x1b[1;1R\x1b[1;2R\x1b[?2026;0$y\x1b[?1;2c");
        assert_eq!(rejected.ambiguous_width, AmbiguousWidth::Narrow);
        assert_eq!(rejected.sync_update, SyncUpdateSupport::Unsupported);

        let unadvertised = scan(b"\x1b[1;1R\x1b[1;2R\x1b[?1;2c");
        assert_eq!(unadvertised.ambiguous_width, AmbiguousWidth::Narrow);
        assert_eq!(unadvertised.sync_update, SyncUpdateSupport::NotAdvertised);

        // Wrapped CPR (cursor at right edge) safely reports Unknown.
        let wrapped = scan(b"\x1b[1;80R\x1b[2;1R\x1b[?1;2c");
        assert_eq!(wrapped.ambiguous_width, AmbiguousWidth::Unknown);
    }

    #[test]
    fn probe_sequence_ends_with_da1_sentinel() {
        assert!(QUIRK_PROBE.starts_with(b"\x1b7\x1b[6n"));
        assert!(QUIRK_PROBE.ends_with(b"\x1b[?2026$p\x1b[c"));
    }
}
