//! bash, fish and zsh hooks that report shell activity over a private datagram socket.
use crate::{Shell, ShellEvent};
use std::{
    ffi::CString,
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixDatagram},
    },
    path::Path,
};

/// Large enough for a 4097-character line of four-byte characters.
pub const MAX_EVENT: usize = 4097 * 4 + 1;

pub struct Hooks {
    pub events: UnixDatagram,
    pub shell: Shell,
    _startup: tempfile::TempDir,
    /// Arguments placed before `-i`.
    pub args: Vec<CString>,
}

impl Hooks {
    /// Temporary `ZDOTDIR` containing zsh startup hooks, if this shell is zsh.
    pub fn zdotdir(&self) -> Option<&Path> {
        (self.shell == Shell::Zsh).then_some(self._startup.path())
    }

    /// Returns the hooks and the socket end the child must inherit, or `None`
    /// for shells without hooks.
    pub fn prepare(
        shell: &Path,
        mark_output: bool,
        mark_prompt: bool,
        report_cwd: bool,
    ) -> io::Result<Option<(Self, UnixDatagram)>> {
        let kind = match shell.file_name().and_then(|name| name.to_str()) {
            Some("bash") => Shell::Bash,
            Some("fish") => Shell::Fish,
            Some("zsh") => Shell::Zsh,
            _ => return Ok(None),
        };
        let (events, sender) = UnixDatagram::pair()?;
        events.set_nonblocking(true)?;
        sender.set_nonblocking(true)?;
        let fd = sender.as_raw_fd().to_string();
        let script = |source: &str| {
            let commands = mark_output || mark_prompt;
            let start = r"builtin printf '\033]133;C\007'";
            let end = r"builtin printf '\033]133;D\007'";
            let prompt = r"builtin printf '\033]133;A\007'";
            let cwd = match (report_cwd, kind) {
                (false, _) => "",
                (true, Shell::Zsh) => r#"_rsille_overlay_send "c$PWD""#,
                _ => r#"__rsille_overlay_send "c$PWD""#,
            };
            source
                .replace("@{CWD}@", cwd)
                .replace("@{EVENT_FD}@", &fd)
                .replace("@{OUTPUT_START}@", if commands { start } else { "" })
                .replace("@{OUTPUT_END}@", if commands { end } else { "" })
                .replace("@{PROMPT_START}@", if mark_prompt { prompt } else { "" })
        };
        let startup = tempfile::Builder::new()
            .prefix("rsille-overlay-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        if kind == Shell::Bash {
            let rc = startup.path().join("bashrc");
            fs::write(&rc, script(include_str!("shell/hooks.bash")))?;
            return Ok(Some((
                Self {
                    events,
                    shell: kind,
                    _startup: startup,
                    // Long options must precede bash's single-letter ones.
                    args: vec![c"--rcfile".into(), CString::new(rc.as_os_str().as_bytes())?],
                },
                sender,
            )));
        }
        if kind == Shell::Fish {
            let init = script(include_str!("shell/hooks.fish"));
            let script = startup.path().join("hooks.fish");
            fs::write(&script, init)?;
            // Single-quoted fish strings escape only backslash and single quote.
            let mut source = b"source '".to_vec();
            for &byte in script.as_os_str().as_bytes() {
                if matches!(byte, b'\\' | b'\'') {
                    source.push(b'\\');
                }
                source.push(byte);
            }
            source.push(b'\'');
            return Ok(Some((
                Self {
                    events,
                    shell: Shell::Fish,
                    args: vec![c"-C".into(), CString::new(source)?],
                    _startup: startup,
                },
                sender,
            )));
        }
        let script = script(include_str!("shell/hooks.zsh"));
        fs::write(
            startup.path().join(".zshenv"),
            include_str!("shell/startup.zshenv"),
        )?;
        fs::write(startup.path().join(".zshrc"), script)?;
        Ok(Some((
            Self {
                events,
                shell: Shell::Zsh,
                _startup: startup,
                args: vec![],
            },
            sender,
        )))
    }
}

pub fn parse_cwd(message: &[u8]) -> Option<&Path> {
    let bytes = message.strip_prefix(b"c")?;
    if !bytes.starts_with(b"/") || bytes.contains(&0) || message.len() >= MAX_EVENT {
        return None;
    }
    Some(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

/// Decode one datagram. Unknown or malformed messages are ignored.
pub fn parse(message: &[u8]) -> Option<ShellEvent<'_>> {
    let (&tag, rest) = message.split_first()?;
    let text = || std::str::from_utf8(rest).ok();
    match tag {
        b'p' if rest.is_empty() => Some(ShellEvent::Prompt),
        b'r' if rest.is_empty() => Some(ShellEvent::Read),
        b'e' => text().map(ShellEvent::Edit),
        b'x' => text().map(ShellEvent::Exec),
        b'd' => text()?.parse().ok().map(ShellEvent::Done),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_reports_are_separate_absolute_byte_paths() {
        let path = b"/tmp/a b/\xff";
        let message = [b"c".as_slice(), path].concat();
        assert_eq!(parse_cwd(&message).unwrap().as_os_str().as_bytes(), path);
        assert!(parse(&message).is_none());
        for bad in [b"c".as_slice(), b"c./relative", b"c/a\0b", b"x/tmp"] {
            assert!(parse_cwd(bad).is_none());
        }
        let mut truncated = vec![b'/'; MAX_EVENT];
        truncated[0] = b'c';
        assert!(parse_cwd(&truncated).is_none());
    }

    #[test]
    fn decodes_each_event_and_rejects_malformed_messages() {
        assert_eq!(parse(b"p"), Some(ShellEvent::Prompt));
        assert_eq!(parse(b"r"), Some(ShellEvent::Read));
        assert_eq!(parse(b"e"), Some(ShellEvent::Edit("")));
        assert_eq!(parse(b"egit st"), Some(ShellEvent::Edit("git st")));
        assert_eq!(
            parse("xls 文件".as_bytes()),
            Some(ShellEvent::Exec("ls 文件"))
        );
        assert_eq!(parse(b"d127"), Some(ShellEvent::Done(127)));
        for bad in [&b""[..], b"px", b"d", b"dx", b"q", b"x\xff"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fish_hooks_report_commands_and_statuses() {
        let Ok(fish) = which("fish") else { return };
        let (hooks, sender) = Hooks::prepare(&fish, false, false, false).unwrap().unwrap();
        assert_eq!(hooks.shell, Shell::Fish);
        let init = hooks.args[1].to_str().unwrap();
        // Run the hooks in a non-interactive fish with the events emitted by hand.
        let script = format!(
            "{init}; emit fish_preexec 'echo  hi | cat'; false; emit fish_postexec; emit fish_prompt"
        );
        let status = unsafe {
            let fd = sender.as_raw_fd();
            assert_eq!(libc::fcntl(fd, libc::F_SETFD, 0), 0);
            std::process::Command::new(&fish)
                .args(["--no-config", "-c", &script])
                .status()
                .unwrap()
        };
        assert!(status.success());
        let mut events = Vec::new();
        let mut buffer = [0; MAX_EVENT];
        while let Ok(n) = hooks.events.recv(&mut buffer) {
            events.push(buffer[..n].to_vec());
        }
        assert_eq!(events, [&b"xecho  hi | cat"[..], b"d1", b"p"]);
    }

    fn which(name: &str) -> io::Result<std::path::PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}
