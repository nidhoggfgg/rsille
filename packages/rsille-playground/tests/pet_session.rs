//! Exercise playground overlays over live shells in a PTY.
#![cfg(unix)]

use rsille_overlay::vt100;
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::fd::FromRawFd,
    time::{Duration, Instant},
};

const ROWS: u16 = 30;
const COLS: u16 = 100;

struct Terminal {
    master: File,
    grid: vt100::Parser,
    pid: i32,
    seen: Vec<u8>,
    queried_kitty_keyboard: bool,
}

impl Terminal {
    fn spawn(args: &[&str], shell: &str, home: &std::path::Path, extra_env: &[&str]) -> Self {
        let exe = CString::new(env!("CARGO_BIN_EXE_rsille")).unwrap();
        let args: Vec<_> = std::iter::once(exe.clone())
            .chain(args.iter().map(|a| CString::new(*a).unwrap()))
            .collect();
        let mut argv: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        let env: Vec<_> = [
            format!("SHELL={shell}"),
            format!("HOME={}", home.display()),
            format!("XDG_CONFIG_HOME={}", home.display()),
            format!("XDG_DATA_HOME={}", home.display()),
            format!("PATH={}", std::env::var("PATH").unwrap()),
            "TERM=xterm-256color".into(),
        ]
        .into_iter()
        .chain(extra_env.iter().map(|&v| v.to_owned()))
        .map(|v| CString::new(v).unwrap())
        .collect();
        let mut envp: Vec<_> = env.iter().map(|v| v.as_ptr()).collect();
        envp.push(std::ptr::null());
        let mut size = libc::winsize {
            ws_row: ROWS,
            ws_col: COLS,
            ws_xpixel: COLS * 10,
            ws_ypixel: ROWS * 20,
        };
        let mut fd = -1;
        let pid = unsafe {
            libc::forkpty(
                &mut fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                libc::chdir(c"/".as_ptr());
                libc::execve(exe.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        Self {
            master: unsafe { File::from_raw_fd(fd) },
            grid: vt100::Parser::new(ROWS.try_into().unwrap(), COLS.try_into().unwrap(), 0),
            pid,
            seen: Vec::new(),
            queried_kitty_keyboard: false,
        }
    }

    fn pump(&mut self) {
        const QUERIES: &[(&[u8], &[u8])] = &[
            (b"\x1b[c", b"\x1b[?62;4c"),
            (b"\x1b[0c", b"\x1b[?62;4c"),
            (b"\x1b[6n", b"\x1b[1;1R"),
            (b"\x1b]11;?\x1b\\", b"\x1b]11;rgb:0000/0000/0000\x1b\\"),
            (b"\x1b[?u", b"\x1b[?0u"),
            (b"\x1b[>0q", b"\x1bP>|xterm(390)\x1b\\"),
        ];
        let mut buffer = [0; 8192];
        while let Ok(n @ 1..) = self.master.read(&mut buffer) {
            self.seen.extend_from_slice(&buffer[..n]);
            self.grid.process(&buffer[..n]);
        }
        // Answer graphics and shell capability probes like a Sixel terminal
        // (DA1 with 4, CPR, OSC 11, Kitty keyboard query, XTVERSION).
        let mut pos = 0;
        let mut consumed = 0;
        while pos < self.seen.len() {
            if let Some((query, reply)) = QUERIES
                .iter()
                .find(|(q, _)| self.seen[pos..].starts_with(q))
            {
                self.queried_kitty_keyboard |= *query == b"\x1b[?u";
                self.master.write_all(reply).unwrap();
                pos += query.len();
                consumed = pos;
            } else {
                pos += 1;
            }
        }
        let max_tail = QUERIES.iter().map(|(q, _)| q.len() - 1).max().unwrap_or(0);
        let drain_to = consumed.max(self.seen.len().saturating_sub(max_tail));
        self.seen.drain(..drain_to);
    }

    /// Visible text without line breaks or spaces, so wrapped bubbles still match.
    fn text(&self) -> String {
        self.grid.screen().contents().replace(['\n', ' '], "")
    }

    fn wait_for_any(&mut self, what: &str, lines: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            self.pump();
            let text = self.text();
            if lines
                .iter()
                .any(|line| text.contains(&line.replace(' ', "")))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "timed out waiting for {what}; screen:\n{}",
            self.grid.screen().contents()
        );
    }

    fn type_slowly(&mut self, text: &[u8]) {
        for byte in text {
            self.master.write_all(std::slice::from_ref(byte)).unwrap();
            std::thread::sleep(Duration::from_millis(30));
            self.pump();
        }
    }

    fn exit_status(&mut self) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut status = 0;
        while Instant::now() < deadline {
            self.pump();
            if unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) } == self.pid {
                return libc::WEXITSTATUS(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
        panic!("pet did not exit");
    }
}

fn find(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
}

struct ExpectedLines {
    pwd_editing: &'static [&'static str],
    pwd_done: &'static [&'static str],
    missing: &'static [&'static str],
}

const ZH_LINES: ExpectedLines = ExpectedLines {
    pwd_editing: &["游到哪儿了？", "看看咱们的位置？", "让我认认路"],
    pwd_done: &["原来在这里", "记住这个路口啦", "位置找到了"],
    missing: &[
        "咦，这条命令游哪儿去了？",
        "是不是少敲了一个字母？",
        "我也没找到这条命令",
        "再瞅瞅它叫什么？",
        "这名字我没认出来",
    ],
};

const EN_LINES: ExpectedLines = ExpectedLines {
    pwd_editing: &[
        "Where have we swum to?",
        "Checking our location?",
        "Let me get my bearings",
    ],
    pwd_done: &[
        "Aha, right here!",
        "Got this spot memorized",
        "Found where we are!",
    ],
    missing: &[
        "Where did that command swim?",
        "Missing a letter, maybe?",
        "I couldn't find that command",
        "Double-check the spelling?",
        "I don't recognize that name",
    ],
};

/// Type a known command and a missing one, and read the pet's replies.
fn talk_with(
    name: &str,
    extra_args: &[&str],
    extra_env: &[&str],
    expected: &ExpectedLines,
    configure: impl FnOnce(&std::path::Path),
) {
    let Some(shell) = find(name) else {
        eprintln!("{name} not installed; skipping");
        return;
    };
    let home = tempfile::tempdir().unwrap();
    configure(home.path());
    let mut args = vec!["pet", "--backend", "sixel", "--features", "speech"];
    args.extend_from_slice(extra_args);
    let mut term = Terminal::spawn(&args, &shell, home.path(), extra_env);
    term.wait_for_any("a prompt", &["$"]);
    term.type_slowly(b"pwd");
    term.wait_for_any("the editing line", expected.pwd_editing);
    term.type_slowly(b"\r");
    term.wait_for_any("the result line", expected.pwd_done);
    term.type_slowly(b"lxq\r");
    term.wait_for_any("the missing-command line", expected.missing);
    term.type_slowly(b"exit\r");
    assert_eq!(term.exit_status(), 0);
}

fn talk(name: &str, configure: impl FnOnce(&std::path::Path)) {
    talk_with(name, &[], &["LANG=zh_CN.UTF-8"], &ZH_LINES, configure);
}

#[test]
fn the_pet_talks_about_fish_commands_from_typing_to_their_result() {
    talk("fish", |home| {
        std::fs::create_dir_all(home.join("fish")).unwrap();
        std::fs::write(
            home.join("fish/config.fish"),
            "set -g fish_greeting\nfunction fish_prompt; echo -n '$ '; end\n",
        )
        .unwrap();
    });
}

#[test]
fn the_pet_talks_about_bash_commands_from_typing_to_their_result() {
    talk("bash", |home| {
        std::fs::write(home.join(".bashrc"), "PS1='$ '\n").unwrap();
    });
}

#[test]
fn the_pet_talks_about_zsh_commands_from_editing_to_their_result() {
    talk("zsh", |home| {
        std::fs::write(home.join(".zshrc"), "PROMPT='$ '\n").unwrap();
    });
}

#[test]
fn the_pet_auto_detects_english_from_locale_and_respects_lang_flag() {
    let configure_zsh = |home: &std::path::Path| {
        std::fs::write(home.join(".zshrc"), "PROMPT='$ '\n").unwrap();
    };
    talk_with("zsh", &[], &["LANG=en_US.UTF-8"], &EN_LINES, configure_zsh);
    talk_with(
        "zsh",
        &["--lang", "en"],
        &["LANG=zh_CN.UTF-8"],
        &EN_LINES,
        configure_zsh,
    );
    talk_with(
        "zsh",
        &["--lang", "zh"],
        &["LANG=en_US.UTF-8"],
        &ZH_LINES,
        configure_zsh,
    );
}

#[test]
fn forage_backspaces_the_echoed_unicode_prompt_tail() {
    let Some(shell) = find("zsh") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "PROMPT='$ '\nsave() { print -rn -- \"$1\" > \"$HOME/received\"; }\n",
    )
    .unwrap();
    let mut term = Terminal::spawn(
        &["pet", "--backend", "sixel", "--features", "roam,forage"],
        &shell,
        home.path(),
        &["LANG=en_US.UTF-8"],
    );
    term.wait_for_any("zsh prompt", &["$"]);
    term.master.write_all("save abc鲸鱼喵".as_bytes()).unwrap();
    term.wait_for_any("echoed command", &["abc鲸鱼喵"]);
    let deadline = Instant::now() + Duration::from_secs(22);
    loop {
        term.pump();
        let text = term.text();
        if text.contains("saveabc") && !text.contains("鲸") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "prompt tail was never eaten: {text}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    term.master.write_all(b"\r").unwrap();
    let received = home.path().join("received");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        term.pump();
        if let Ok(argument) = std::fs::read(&received) {
            if !argument.is_empty() {
                assert_eq!(argument, b"abc");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "save did not run: {}",
            term.text()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    term.master.write_all(b"exit\r").unwrap();
    assert_eq!(term.exit_status(), 0, "{}", term.text());
}

#[test]
fn forage_takes_a_multiline_bite_before_the_command_finishes() {
    let Some(shell) = find("zsh") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".zshrc"),
        "PROMPT='$ '\nstream() { repeat 35 print 0123456789abcdefghijklmnopqrstuvwxyz0123456789; while [[ ! -e $HOME/release ]]; do sleep 0.1; done; print finished; }\n").unwrap();
    let mut term = Terminal::spawn(
        &["pet", "--backend", "sixel", "--features", "roam,forage"],
        &shell,
        home.path(),
        &["LANG=en_US.UTF-8"],
    );
    term.wait_for_any("zsh prompt", &["$"]);
    term.master.write_all(b"stream\r").unwrap();
    term.wait_for_any("streamed output", &["0123456789abcdef"]);
    let deadline = Instant::now() + Duration::from_secs(22);
    loop {
        term.pump();
        let text = term.grid.screen().contents();
        // A close bite may take the end of a line. The emulator trims its
        // trailing blanks, so check the surviving cells at their original columns.
        let original = b"0123456789abcdefghijklmnopqrstuvwxyz0123456789";
        let bitten = text
            .lines()
            .filter(|line| {
                let mut kept = 0;
                let intact = line.bytes().enumerate().all(|(i, b)| {
                    if b == b' ' {
                        return true;
                    }
                    kept += 1;
                    original.get(i) == Some(&b)
                });
                intact && (1..=original.len() - 3).contains(&kept)
            })
            .count();
        if bitten >= 4 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no multiline bite while the command was running: {text}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(home.path().join("release"), b"").unwrap();
    term.wait_for_any("command completion", &["finished"]);
    term.master.write_all(b"exit\r").unwrap();
    assert_eq!(term.exit_status(), 0, "{}", term.grid.screen().contents());
}

#[test]
fn pet_scrolls_shell_history_and_hands_the_wheel_to_neovim() {
    let (Some(shell), Some(_)) = (find("bash"), find("nvim")) else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".bashrc"), "PS1='pet-shell$ '").unwrap();
    for name in ["shell", "editor"] {
        let lines: String = (1..=90).map(|i| format!("{name}-row-{i:03}\n")).collect();
        std::fs::write(home.path().join(name), lines).unwrap();
    }
    let mut term = Terminal::spawn(
        &["pet", "--backend", "sixel", "--features", "mouse"],
        &shell,
        home.path(),
        &[],
    );
    term.wait_for_any("shell prompt", &["pet-shell$"]);
    term.master.write_all(b"cat ~/shell\r").unwrap();
    term.wait_for_any("live output", &["shell-row-090"]);
    term.master.write_all(&b"\x1b[<64;2;2M".repeat(30)).unwrap();
    term.wait_for_any("shell history", &["shell-row-001"]);

    term.master
        .write_all(b"nvim -u NONE -i NONE -n '+set mouse=a' ~/editor\r")
        .unwrap();
    term.wait_for_any("first editor page", &["editor-row-001"]);
    term.master.write_all(&b"\x1b[<65;2;2M".repeat(5)).unwrap();
    term.wait_for_any("scrolled editor", &["editor-row-035"]);
    term.master.write_all(b":qa!\r").unwrap();
    term.wait_for_any("shell prompt after editor exits", &["pet-shell$"]);
    term.master.write_all(b"exit\r").unwrap();
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn spark_config_previews_saves_cancels_and_restores_an_override() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("rsille/spark.toml");
    // A picker works even when the user's shell cannot be spawned.
    let open = || Terminal::spawn(&["spark", "config"], "/no-shell", home.path(), &[]);
    let mut picker = open();
    picker.wait_for_any("effects", &["Typing [x] scope"]);
    picker.master.write_all(b"\x1b[6~").unwrap();
    picker.wait_for_any("one page down", &["Spark effects 17/"]);
    picker.master.write_all(b"\x1b[5~").unwrap();
    picker.wait_for_any("first page", &["Spark effects 1/"]);
    picker.type_slowly(b" +q");
    assert_eq!(picker.exit_status(), 0);
    assert!(!path.exists());

    let mut picker = open();
    picker.wait_for_any("effects", &["Typing [ ] fountain"]);
    picker.type_slowly(b"j jj +++-\r");
    assert_eq!(picker.exit_status(), 0);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("bottom_margin = 2"));
    assert!(saved.contains("scope = false") && saved.contains("fountain = true"));

    if let Some(shell) = find("zsh") {
        std::fs::write(home.path().join(".zshrc"), "PROMPT='SPARK> '\n").unwrap();
        let mut term = Terminal::spawn(&["spark"], &shell, home.path(), &[]);
        term.wait_for_any("spark prompt", &["SPARK>"]);
        expect_spark(&mut term, b"a", [94, 238, 177]);
        term.master.write_all(&[0x1d]).unwrap();
        assert_eq!(term.exit_status(), 0);
    }

    let mut picker = open();
    picker.wait_for_any("saved effect", &["Typing [ ] scope *"]);
    picker.type_slowly(b"jjjr\r");
    assert_eq!(picker.exit_status(), 0);
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(!saved.contains("scope"));
    assert!(saved.contains("fountain = true"));
}

#[test]
fn spark_keeps_margin_for_wrapped_input_and_releases_it_for_commands() {
    for shell in ["bash", "fish", "zsh"] {
        let Some(exe) = find(shell) else { continue };
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        std::fs::create_dir(path.join("rsille")).unwrap();
        std::fs::write(path.join("rsille/spark.toml"), "bottom_margin = 3\n").unwrap();
        std::fs::write(path.join(".bashrc"), "PS1='SPARK> '\n").unwrap();
        std::fs::write(path.join(".zshrc"), "PROMPT='SPARK> '\n").unwrap();
        std::fs::create_dir(path.join("fish")).unwrap();
        std::fs::write(
            path.join("fish/config.fish"),
            "set -g fish_greeting\nfunction fish_prompt; printf 'SPARK> '; end\n",
        )
        .unwrap();
        let mut term = Terminal::spawn(&["spark"], &exe, path, &["LANG=en_US.UTF-8"]);
        term.wait_for_any("first prompt", &["SPARK>"]);
        let wait_row = |term: &mut Terminal, row: u16, text: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                term.pump();
                let grid = term.grid.screen();
                if grid.cursor_position().0 == row
                    && grid
                        .rows(0, COLS)
                        .nth(usize::from(row))
                        .unwrap()
                        .contains(text)
                {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "{shell}: expected {text} at row {row}, cursor {:?}\n{}",
                    grid.cursor_position(),
                    grid.contents()
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        term.master
            .write_all(b"sh -c 'seq 45; printf READY; read x'\r")
            .unwrap();
        wait_row(&mut term, ROWS - 1, "READY");
        term.master.write_all(b"\r").unwrap();
        let prompt_row = ROWS - 4;
        wait_row(&mut term, prompt_row, "SPARK>");
        let arg = format!("{}TAIL", "x".repeat(usize::from(COLS) + 8));
        write!(term.master, "echo {arg}").unwrap();
        wait_row(&mut term, prompt_row, "TAIL");
        assert!(
            term.grid
                .screen()
                .rows(0, COLS)
                .nth(usize::from(prompt_row - 1))
                .unwrap()
                .contains("SPARK> echo"),
            "{shell}: {}",
            term.grid.screen().contents()
        );
        term.master.write_all(b"\r").unwrap();
        wait_row(&mut term, prompt_row, "SPARK>");
        assert!(term.grid.screen().contents().contains(&arg));
        term.master
            .write_all(b"sh -c 'tput smcup; tput cup 29 0; printf FULL; read x; tput rmcup'\r")
            .unwrap();
        wait_row(&mut term, ROWS - 1, "FULL");
        assert!(term.grid.screen().alternate_screen());
        term.master.write_all(b"\r").unwrap();
        wait_row(&mut term, prompt_row, "SPARK>");
        term.master.write_all(&[0x1d]).unwrap();
        assert_eq!(term.exit_status(), 0);
    }
}

#[test]
fn spark_starts_with_defaults_when_config_is_broken_and_keeps_the_file() {
    let Some(shell) = find("bash") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".bashrc"), "PS1='SPARK> '\n").unwrap();
    let dir = home.path().join("rsille");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("spark.toml");
    let broken = "[effects\nember = false";
    std::fs::write(&path, broken).unwrap();
    let mut term = Terminal::spawn(&["spark"], &shell, home.path(), &["LANG=en_US.UTF-8"]);
    term.wait_for_any("shell after config error", &["SPARK>"]);
    term.type_slowly(b"a");
    expect_spark(&mut term, b"b", [94, 238, 177]);
    term.master.write_all(&[0x1d]).unwrap();
    assert_eq!(term.exit_status(), 0);
    let mut picker = Terminal::spawn(&["spark", "config"], &shell, home.path(), &[]);
    assert_ne!(picker.exit_status(), 0);
    assert!(picker.text().contains("spark.toml"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), broken);
}

#[test]
fn spark_follows_wrapped_prompt_jumps_and_restores_the_editable_line() {
    let Some(shell) = find("zsh") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".zshrc"), "bindkey -e\nPROMPT='SPARK> '\n").unwrap();
    std::fs::create_dir(home.path().join("rsille")).unwrap();
    std::fs::write(
        home.path().join("rsille/spark.toml"),
        "[effects]\nember=true\nscope=false\nripples=false\nportals=true\n",
    )
    .unwrap();
    let mut term = Terminal::spawn(&["spark"], &shell, home.path(), &["LANG=en_US.UTF-8"]);
    term.wait_for_any("spark prompt", &["SPARK>"]);
    let start = term.grid.screen().cursor_position();
    let line = format!("print -r -- {} end", "水墨 ".repeat(25));
    expect_spark(&mut term, line.as_bytes(), [255, 249, 212]);
    term.wait_for_any("wrapped line", &["end"]);
    let before = term.grid.screen().contents();
    let end = term.grid.screen().cursor_position();
    assert!(end.0 > 0, "command should wrap");
    for (key, destination) in [(0x01, start), (0x05, end)] {
        term.master.write_all(&[key]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_spark = false;
        while Instant::now() < deadline {
            term.pump();
            let screen = term.grid.screen();
            let spark = (0..ROWS).any(|row| {
                (0..COLS).any(|col| {
                    matches!(
                        screen.cell(row, col).unwrap().fgcolor(),
                        vt100::Color::Rgb(..)
                    )
                })
            });
            saw_spark |= spark;
            if saw_spark && !spark {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        assert!(saw_spark, "jump should paint spark");
        assert_eq!(term.grid.screen().contents(), before);
        assert_eq!(term.grid.screen().cursor_position(), destination);
        assert!((0..ROWS).all(|r| (0..COLS).all(|c| term
            .grid
            .screen()
            .cell(r, c)
            .unwrap()
            .fgcolor()
            == vt100::Color::Default)));
    }
    term.master.write_all(b"-OK > ~/received\r").unwrap();
    term.wait_for_any("executed edited line", &["end-OK"]);
    term.master.write_all(b"exit\r").unwrap();
    assert_eq!(term.exit_status(), 0);
    assert_eq!(
        std::fs::read_to_string(home.path().join("received")).unwrap(),
        format!("{} end-OK\n", "水墨 ".repeat(25).trim_end())
    );
}

/// Sample the displayed particle, then wait for its color to disappear before
/// sending the next key. The PTY and the animation run on independent clocks.
fn expect_spark(term: &mut Terminal, keys: &[u8], rgb: [u8; 3]) {
    term.master.write_all(keys).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = false;
    while Instant::now() < deadline {
        term.pump();
        let screen = term.grid.screen();
        let active = (0..ROWS).any(|r| {
            (0..COLS).any(|c| {
                let vt100::Color::Rgb(red, green, blue) = screen.cell(r, c).unwrap().fgcolor()
                else {
                    return false;
                };
                // All three channels fade by the same factor.
                let fade = f32::from(red) / f32::from(rgb[0]);
                (0.33..=1.0).contains(&fade)
                    && (f32::from(green) - fade * f32::from(rgb[1])).abs() < 3.0
                    && (f32::from(blue) - fade * f32::from(rgb[2])).abs() < 3.0
            })
        });
        // The primary hue can fade before the last highlight in a multicolor
        // stroke. Let the remaining Braille geometry clear as well.
        if seen && !active && !screen.contents().chars().any(|c| ('⠁'..='⣿').contains(&c)) {
            return;
        }
        seen |= active;
        std::thread::sleep(Duration::from_millis(3));
    }
    panic!(
        "expected a transient {rgb:?} effect for {keys:?}, seen={seen}, screen={}",
        term.text()
    );
}

#[test]
fn spark_animates_typing_erasing_and_completing_in_live_shells() {
    for name in ["zsh", "bash", "fish"] {
        let Some(shell) = find(name) else { continue };
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path();
        std::fs::write(
            home_path.join(".zshrc"),
            "bindkey -e\nbindkey '^[[3~' delete-char\nPROMPT='SPARK> '\n",
        )
        .unwrap();
        std::fs::write(home_path.join(".bashrc"), "set -o emacs\nPS1='SPARK> '\n").unwrap();
        std::fs::create_dir(home_path.join("fish")).unwrap();
        std::fs::write(
            home_path.join("fish/config.fish"),
            "set -g fish_greeting\nfunction fish_prompt; printf 'SPARK> '; end\n",
        )
        .unwrap();
        std::fs::write(home_path.join("spark-example"), "").unwrap();
        std::fs::create_dir(home_path.join("rsille")).unwrap();
        std::fs::write(home_path.join("rsille/spark.toml"),
            "[effects]\nscope=false\nfountain=true\nrelay=true\nripples=false\n\
             overprint=false\nhard-drop=false\nzipper=true\n\
             slash=false\nswallow=true\nrejoin=false\nrelease=true\ncube-turn=false\ncrossing=true\n",
        ).unwrap();
        let mut term = Terminal::spawn(&["spark"], &shell, home_path, &["LANG=en_US.UTF-8"]);
        term.wait_for_any("spark prompt", &["SPARK>"]);
        term.type_slowly(b"ech");
        expect_spark(&mut term, b"o", [82, 158, 255]);
        expect_spark(&mut term, b" ~/spark-ex", [94, 238, 177]);
        expect_spark(&mut term, b"\t", [180, 138, 255]);
        assert!(term.text().contains("spark-example"), "{name} completion");
        term.master.write_all(b"\x15").unwrap(); // clear line
        term.type_slowly(b"echo ");
        expect_spark(&mut term, "水aa".as_bytes(), [94, 238, 177]);
        // One write mixes insertion and repeated deletion as in a fast edit.
        expect_spark(&mut term, b"x\x7f\x7f", [255, 166, 80]);
        assert!(term.text().contains("echo水a"));
        expect_spark(&mut term, b"\x02", [124, 221, 255]); // go back one character
        let pos = term.grid.screen().cursor_position();
        expect_spark(&mut term, b"\x1b[3~", [246, 116, 160]);
        assert_eq!(
            term.grid.screen().cursor_position(),
            pos,
            "{name} forward Delete"
        );
        expect_spark(&mut term, b" tmp", [94, 238, 177]);
        expect_spark(&mut term, b"\x17", [255, 166, 80]); // erase the word

        // Send the Ctrl keys in the form a keyboard-aware terminal sends to fish 4.
        let (cut, yank, transpose): (&[u8], &[u8], &[u8]) =
            if name == "fish" && term.queried_kitty_keyboard {
                (b"\x1b[119;5u", b"\x1b[121;5u", b"\x1b[116;5u")
            } else {
                (b"\x17", b"\x19", b"\x14")
            };
        expect_spark(&mut term, b"ab", [94, 238, 177]);
        expect_spark(&mut term, cut, [255, 166, 80]);
        expect_spark(&mut term, yank, [94, 238, 177]);
        expect_spark(&mut term, transpose, [246, 116, 160]);
        term.master.write_all(b" > ~/received\rexit\r").unwrap();
        assert_eq!(term.exit_status(), 0);
        assert_eq!(
            std::fs::read_to_string(home_path.join("received")).unwrap(),
            "水 ba\n",
            "{name}"
        );
    }
}

#[test]
fn spark_animates_history_yank_and_transpose_at_the_end_of_a_line() {
    let Some(shell) = find("zsh") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "bindkey -e\nprint -s 'echo ab'\nprint -s 'echo cd'\nPROMPT='SPARK> '\n",
    )
    .unwrap();
    // This test checks the colors of pages, swallow and release specifically.
    std::fs::create_dir(home.path().join("rsille")).unwrap();
    std::fs::write(
        home.path().join("rsille/spark.toml"),
        "[effects]\ntape-seek=false\netching=false\nhard-cut=false\npages=true\n\
         slash=false\nswallow=true\nrejoin=false\nrelease=true\ncube-turn=false\ncrossing=true\n",
    )
    .unwrap();
    let mut term = Terminal::spawn(&["spark"], &shell, home.path(), &[]);
    term.wait_for_any("spark prompt", &["SPARK>"]);
    for (key, command) in [
        (&b"\x1b[A"[..], "echo cd"),
        (&b"\x10"[..], "echo ab"),
        (&b"\x1b[B"[..], "echo cd"),
    ] {
        expect_spark(&mut term, key, [180, 138, 255]);
        assert!(term.grid.screen().contents().contains(command));
    }
    let end = term.grid.screen().cursor_position();
    expect_spark(&mut term, b"\x17", [255, 166, 80]);
    expect_spark(&mut term, b"\x19", [94, 238, 177]);
    assert!(term.grid.screen().contents().contains("echo cd"));
    expect_spark(&mut term, b"\x14", [246, 116, 160]);
    assert!(term.grid.screen().contents().contains("echo dc"));
    assert_eq!(term.grid.screen().cursor_position(), end);
    expect_spark(&mut term, b"\x1b[200~ paste\x1b[201~", [94, 238, 177]);
    assert!(term.grid.screen().contents().contains("echo dc paste"));
    term.master.write_all(b" > ~/received\rexit\r").unwrap();
    assert_eq!(term.exit_status(), 0);
    assert_eq!(
        std::fs::read(home.path().join("received")).unwrap(),
        b"dc paste\n"
    );
}

#[test]
fn spark_arcade_effects_follow_live_edits_and_wrapped_jumps() {
    let Some(shell) = find("zsh") else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".zshrc"),
        "bindkey -e\nprint -s 'echo previous'\nPROMPT='SPARK> '\n",
    )
    .unwrap();
    std::fs::create_dir(home.path().join("spark-path")).unwrap();
    std::fs::create_dir(home.path().join("rsille")).unwrap();
    std::fs::write(
        home.path().join("rsille/spark.toml"),
        "[effects]\nember=false\nscope=true\nportals=false\nlightcycle=true\n\
         hard-drop=false\noverprint=false\nterrain-scan=true\netching=false\ntape-seek=false\nhard-cut=true\n\
         swallow=false\nslash=false\nrollup=true\nunroll=true\n",
    )
    .unwrap();
    let mut term = Terminal::spawn(&["spark"], &shell, home.path(), &["LANG=en_US.UTF-8"]);
    term.wait_for_any("spark prompt", &["SPARK>"]);
    term.type_slowly(b"ec");
    expect_spark(&mut term, b"h", [94, 238, 177]);
    term.type_slowly(b"o ~/spark-pa");
    expect_spark(&mut term, b"\t", [255, 166, 80]);
    assert!(term.text().contains("spark-path/"));
    term.type_slowly(b" README");
    expect_spark(&mut term, b"\x17", [94, 238, 177]);
    expect_spark(&mut term, b"\x19", [94, 238, 177]); // paired even with other yanks enabled
    assert!(term.text().contains("README"));
    expect_spark(&mut term, b"\x1b[A", [77, 115, 254]);
    assert!(term.text().contains("echoprevious"));
    term.master.write_all(&[b'x'; COLS as usize]).unwrap();
    term.wait_for_any("wrapped suffix", &[&"x".repeat(COLS as usize)]);
    let end = term.grid.screen().cursor_position();
    expect_spark(&mut term, b"\x01", [124, 221, 255]);
    assert!(term.grid.screen().cursor_position().0 < end.0);
    expect_spark(&mut term, b"\x05", [124, 221, 255]);
    assert_eq!(term.grid.screen().cursor_position(), end);
    assert!(term.text().contains(&"x".repeat(COLS as usize)));
    term.master.write_all(&[0x1d]).unwrap();
    assert_eq!(term.exit_status(), 0);
}

#[test]
fn spark_magnify_shows_completion_banner_in_live_shells() {
    for name in ["zsh", "bash"] {
        let Some(shell) = find(name) else { continue };
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path();
        std::fs::write(home_path.join(".zshrc"), "bindkey -e\nPROMPT='SPARK> '\n").unwrap();
        std::fs::write(home_path.join(".bashrc"), "set -o emacs\nPS1='SPARK> '\n").unwrap();
        std::fs::write(home_path.join("spark-magnify"), "").unwrap();
        std::fs::create_dir(home_path.join("rsille")).unwrap();
        std::fs::write(
            home_path.join("rsille/spark.toml"),
            "[effects]\noverprint=false\nhard-drop=false\nmagnify=true\n",
        )
        .unwrap();

        let mut term = Terminal::spawn(&["spark"], &shell, home_path, &["LANG=en_US.UTF-8"]);
        term.wait_for_any("spark prompt", &["SPARK>"]);
        term.type_slowly(b"ls ~/spark-ma");
        expect_spark(&mut term, b"\t", [255, 238, 72]);
        assert!(
            term.text().contains("spark-magnify"),
            "{name} magnify completion"
        );

        term.master.write_all(&[0x1d]).unwrap();
        assert_eq!(term.exit_status(), 0);
    }
}

fn expect_empty_flash(term: &mut Terminal, label: &str) {
    term.master.write_all(b"\x7f").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_inverse = false;
    while Instant::now() < deadline {
        term.pump();
        let screen = term.grid.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        assert!(
            !screen.cell(cursor_row, cursor_col).unwrap().inverse(),
            "{label}: empty-flash must skip the cursor cell"
        );
        let inverse_cols = (0..COLS)
            .filter(|&c| screen.cell(cursor_row, c).unwrap().inverse())
            .count();
        let any_inverse =
            (0..ROWS).any(|r| (0..COLS).any(|c| screen.cell(r, c).unwrap().inverse()));
        let any_shade = (0..COLS).any(|c| {
            matches!(
                screen.cell(cursor_row, c).unwrap().contents(),
                "▓" | "▒" | "░"
            )
        });
        if inverse_cols >= usize::from(COLS) / 2 {
            saw_inverse = true;
        }
        if saw_inverse && !any_inverse && !any_shade {
            return;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    panic!(
        "{label}: expected empty-flash reverse highlight and clean restore (saw_inverse={saw_inverse}), screen:\n{}",
        term.grid.screen().contents()
    );
}

#[test]
fn spark_empty_flash_triggers_on_empty_backspace_and_skips_ctrl_a_in_live_shells() {
    let cases: &[(&str, &str, &str)] = &[
        ("zsh", "zsh-bell", "bindkey -e\nPROMPT='SPARK> '\n"),
        (
            "zsh",
            "zsh-silent",
            "bindkey -e\nunsetopt beep\nPROMPT='SPARK> '\n",
        ),
        ("bash", "bash-bell", "set -o emacs\nPS1='SPARK> '\n"),
        (
            "bash",
            "bash-silent",
            "set -o emacs\nbind 'set bell-style none'\nPS1='SPARK> '\n",
        ),
        (
            "fish",
            "fish-silent",
            "set -g fish_greeting\nfunction fish_prompt; printf 'SPARK> '; end\n",
        ),
    ];

    for &(name, label, rc) in cases {
        let Some(shell) = find(name) else { continue };
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path();
        match name {
            "zsh" => std::fs::write(home_path.join(".zshrc"), rc).unwrap(),
            "bash" => std::fs::write(home_path.join(".bashrc"), rc).unwrap(),
            "fish" => {
                std::fs::create_dir(home_path.join("fish")).unwrap();
                std::fs::write(home_path.join("fish/config.fish"), rc).unwrap();
            }
            _ => unreachable!(),
        }
        std::fs::create_dir(home_path.join("rsille")).unwrap();
        std::fs::write(
            home_path.join("rsille/spark.toml"),
            "[effects]\nempty-flash=true\n",
        )
        .unwrap();

        let mut term = Terminal::spawn(&["spark"], &shell, home_path, &["LANG=en_US.UTF-8"]);
        term.wait_for_any(label, &["SPARK>"]);
        // Let the initial prompt settle before pressing Backspace.
        std::thread::sleep(Duration::from_millis(60));
        term.pump();

        expect_empty_flash(&mut term, label);
        assert!(term.text().contains("SPARK>"), "{label} prompt preserved");

        // Non-empty line with cursor at start (Ctrl+A): Backspace must NOT flash.
        term.type_slowly(b"abc");
        term.wait_for_any("typed abc", &["SPARK>abc"]);
        term.master.write_all(b"\x01").unwrap();
        std::thread::sleep(Duration::from_millis(120));
        term.pump();
        term.master.write_all(b"\x7f").unwrap();
        let watch = Instant::now() + Duration::from_millis(200);
        while Instant::now() < watch {
            term.pump();
            let screen = term.grid.screen();
            assert!(
                !(0..ROWS).any(|r| (0..COLS).any(|c| screen.cell(r, c).unwrap().inverse())),
                "{label}: Ctrl+A on non-empty line must not trigger empty-flash"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // Delete back to empty and confirm empty-flash triggers again.
        term.master.write_all(b"\x05").unwrap();
        std::thread::sleep(Duration::from_millis(60));
        term.type_slowly(b"\x7f\x7f\x7f");
        std::thread::sleep(Duration::from_millis(120));
        term.pump();
        expect_empty_flash(&mut term, &format!("{label} after erase"));

        term.master.write_all(&[0x1d]).unwrap();
        assert_eq!(term.exit_status(), 0);
    }
}
