//! Drive the real session through an outer ConPTY, without a desktop or stdin.
use super::*;
use crate::{Context, MouseKind, Overlay, Pointer, Session, SessionWaker};
use std::{ffi::OsStr, sync::Mutex, time::Instant};

struct Badge(bool);
impl Overlay for Badge {
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        write!(out, "\x1b[1;1Hbadge-{}-{}", cx.cols, u8::from(self.0))
    }
    fn hide(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) {}
    fn hit(&self, p: &Pointer) -> bool {
        p.row == 1 && p.col == 1
    }
    fn pointer(&mut self, p: Pointer) {
        self.0 |= p.kind == MouseKind::LeftPress;
    }
}

#[test]
#[ignore = "child fixture launched inside the test pseudoconsole"]
fn session_child() {
    let status = Session::new()
        .command(["cmd.exe", "/D", "/Q"])
        .mouse(true)
        .run(Badge(false))
        .unwrap();
    std::process::exit(status);
}

#[test]
#[ignore = "child fixture launched inside the test pseudoconsole"]
fn session_env_child() {
    struct Noop;
    impl Overlay for Noop {
        fn draw(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) -> io::Result<()> {
            Ok(())
        }
        fn hide(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) {}
    }
    let status = Session::new()
        .command([
            "cmd.exe",
            "/D",
            "/Q",
            "/C",
            "echo SOCK=%OVERLAY_IPC_SOCK% SESS=%OVERLAY_SESSION_ID% OVER=%OVERRIDE_ME% & (if defined INHERITED_DROP (echo INH=SET) else (echo INH=UNSET)) & (if defined TEMP_VAR (echo TMP=SET) else (echo TMP=UNSET))",
        ])
        .env("OVERLAY_IPC_SOCK", r"\\.\pipe\rsille-test")
        .envs([("OVERLAY_SESSION_ID", "win-42"), ("OVERRIDE_ME", "first")])
        .env("OVERRIDE_ME", "second")
        .env_remove("inherited_drop")
        .env("TEMP_VAR", "gone")
        .env_remove("temp_var")
        .run(Noop)
        .unwrap();
    std::process::exit(status);
}

#[test]
#[ignore = "child fixture launched inside the test pseudoconsole"]
fn session_waker_child() {
    struct WakerProbe {
        label: Arc<Mutex<String>>,
        drawn: mpsc::Sender<String>,
        output_seen: mpsc::Sender<String>,
        last_drawn: String,
    }
    impl Overlay for WakerProbe {
        fn draw(&mut self, _cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
            let current = self.label.lock().unwrap().clone();
            if current != self.last_drawn {
                write!(out, "\x1b[1;1H[{current}]")?;
                self.last_drawn = current.clone();
                let _ = self.drawn.send(current);
            }
            Ok(())
        }
        fn hide(&mut self, _: &mut Context<'_>, _: &mut Vec<u8>) {}
        fn output(&mut self, bytes: &[u8], _: &mut Context<'_>) {
            let _ = self
                .output_seen
                .send(String::from_utf8_lossy(bytes).into_owned());
        }
    }

    let waker = SessionWaker::new();
    let label = Arc::new(Mutex::new("PRE".to_owned()));
    waker.wake(); // Pre-run wake must not be lost.
    let (drawn_tx, drawn_rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel::<String>();
    let (input_tx, input_rx) = mpsc::channel();

    let bg_waker = waker.clone();
    let bg_label = Arc::clone(&label);
    let bg = thread::spawn(move || {
        // Wait for initial draw ("PRE").
        while drawn_rx.recv_timeout(Duration::from_secs(5)).unwrap() != "PRE" {}
        // Wait for cmd.exe to print READY.
        let mut seen = String::new();
        while !seen.contains("READY") {
            seen.push_str(&out_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        thread::sleep(Duration::from_millis(15));
        let mut total_draw = Duration::ZERO;
        for round in 1..=5 {
            let tag = format!("W{round}");
            let start = Instant::now();
            *bg_label.lock().unwrap() = tag.clone();
            bg_waker.wake();
            loop {
                if drawn_rx.recv_timeout(Duration::from_secs(5)).unwrap() == tag {
                    break;
                }
            }
            total_draw += start.elapsed();
            thread::sleep(Duration::from_millis(10));
        }
        let tag = format!("DONE-{}", total_draw.as_millis());
        *bg_label.lock().unwrap() = tag.clone();
        bg_waker.wake();
        while drawn_rx.recv_timeout(Duration::from_secs(5)).unwrap() != tag {}
        // Forward input immediately via run_with_input + waker.
        input_tx
            .send(b"echo WAKER_INPUT_OK & exit 0\r".to_vec())
            .unwrap();
        bg_waker.wake();
    });

    let status = Session::new()
        .command(["cmd.exe", "/D", "/Q", "/K", "echo READY"])
        .waker(waker)
        .run_with_input(
            WakerProbe {
                label,
                drawn: drawn_tx,
                output_seen: out_tx,
                last_drawn: String::new(),
            },
            input_rx,
        )
        .unwrap();
    bg.join().unwrap();
    std::process::exit(status);
}

#[test]
fn nested_session_click_resize_and_exit() {
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "sys::windows::tests::session_child",
        "--ignored",
        "--nocapture",
    ]
    .map(OsString::from);
    let mut pty = Pty::spawn(&Spawn {
        program: OsStr::new(&exe),
        args: &args,
        env: &[],
        size: Size { cols: 80, rows: 24 },
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut screen = vt100::Parser::default();
    let mut step = 0;
    let mut pending: &[u8] = &[];
    let mut buf = [0; 8192];
    loop {
        assert!(
            Instant::now() < deadline,
            "stalled at step {step}: {}",
            screen.screen().contents()
        );
        let ready = pty
            .poll(false, !pending.is_empty(), Duration::from_millis(100))
            .unwrap();
        if ready.writable {
            match pty.write_input(pending) {
                Ok(n) => pending = &pending[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("{e}"),
            }
        }
        if ready.output {
            let n = pty.read_output(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            screen.process(&buf[..n]);
            let contents = screen.screen().contents();
            match step {
                0 if contents.contains("badge-80-0") => {
                    pending = b"\x1b[<0;1;1M\x1b[<0;1;1m";
                    step += 1;
                }
                1 if contents.contains("badge-80-1") => {
                    pty.resize(Size { cols: 78, rows: 20 }).unwrap();
                    step += 1;
                }
                2 if contents.contains("badge-78-1") => {
                    pending = b"exit 37\r";
                    step += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!(step, 3);
    assert_eq!(pty.wait().unwrap(), 37);
}

#[test]
fn nested_session_env_injects_and_removes_variables() {
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "sys::windows::tests::session_env_child",
        "--ignored",
        "--nocapture",
    ]
    .map(OsString::from);
    let mut pty = Pty::spawn(&Spawn {
        program: OsStr::new(&exe),
        args: &args,
        env: &[crate::env::EnvOp::Set(
            "INHERITED_DROP".into(),
            "from-parent".into(),
        )],
        size: Size {
            cols: 120,
            rows: 24,
        },
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut screen = vt100::Parser::new(24.try_into().unwrap(), 120.try_into().unwrap(), 0);
    let mut buf = [0; 8192];
    loop {
        assert!(
            Instant::now() < deadline,
            "stalled waiting for env output: {}",
            screen.screen().contents()
        );
        let ready = pty.poll(false, false, Duration::from_millis(100)).unwrap();
        if ready.output {
            let n = pty.read_output(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            screen.process(&buf[..n]);
        }
    }
    let contents = screen.screen().contents();
    assert!(
        contents.contains(r"SOCK=\\.\pipe\rsille-test SESS=win-42 OVER=second")
            && contents.contains("INH=UNSET")
            && contents.contains("TMP=UNSET"),
        "unexpected env output:\n{contents}"
    );
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn nested_session_waker_wakes_immediately_and_forwards_input() {
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "sys::windows::tests::session_waker_child",
        "--ignored",
        "--nocapture",
    ]
    .map(OsString::from);
    let mut pty = Pty::spawn(&Spawn {
        program: OsStr::new(&exe),
        args: &args,
        env: &[],
        size: Size {
            cols: 100,
            rows: 24,
        },
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut screen = vt100::Parser::new(24.try_into().unwrap(), 100.try_into().unwrap(), 0);
    let mut buf = [0; 8192];
    loop {
        assert!(
            Instant::now() < deadline,
            "stalled waiting for waker output: {}",
            screen.screen().contents()
        );
        let ready = pty.poll(false, false, Duration::from_millis(100)).unwrap();
        if ready.output {
            let n = pty.read_output(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            screen.process(&buf[..n]);
        }
    }
    let contents = screen.screen().contents();
    assert!(
        contents.contains("WAKER_INPUT_OK"),
        "missing forwarded input output:\n{contents}"
    );
    let done_pos = contents
        .find("[DONE-")
        .unwrap_or_else(|| panic!("missing DONE marker:\n{contents}"));
    let rest = &contents[done_pos + "[DONE-".len()..];
    let end = rest.find(']').unwrap();
    let total_ms: u64 = rest[..end].parse().unwrap();
    assert!(
        total_ms < 200,
        "5 external wakes took {total_ms}ms total (expected well below 5 * 100ms ticks):\n{contents}"
    );
    assert_eq!(pty.wait().unwrap(), 0);
}

#[test]
fn windows_waker_reuses_wake_event_and_distinguishes_internal_signals() {
    let wake = Arc::new(Wake::new().unwrap());
    let waker = SessionWaker::new();
    // Pre-bind wake is remembered and signals the event upon bind.
    waker.wake();
    assert!(waker.is_pending());
    let binding = waker.bind(WakeHandle(Arc::clone(&wake)));
    let wait = unsafe { WaitForSingleObject(wake.0.as_raw_handle(), 0) };
    assert_eq!(wait, WAIT_OBJECT_0);
    assert!(waker.take_pending());
    assert!(!waker.take_pending());

    // An internal ConPTY signal sets the event without setting external pending.
    wake.signal();
    let wait = unsafe { WaitForSingleObject(wake.0.as_raw_handle(), 0) };
    assert_eq!(wait, WAIT_OBJECT_0);
    assert!(!waker.take_pending());

    // Dropping an old binding after rebinding does not detach the newer handle.
    let wake2 = Arc::new(Wake::new().unwrap());
    let binding2 = waker.bind(WakeHandle(Arc::clone(&wake2)));
    drop(binding);
    waker.wake();
    let wait = unsafe { WaitForSingleObject(wake2.0.as_raw_handle(), 0) };
    assert_eq!(wait, WAIT_OBJECT_0);
    assert!(waker.take_pending());
    drop(binding2);
}
