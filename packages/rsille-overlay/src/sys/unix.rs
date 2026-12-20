//! Unix PTYs: `forkpty`, termios raw mode and `poll`.
use super::{Ready, Size, Spawn};
use crate::{shell, Shell};
use std::{
    ffi::{CString, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixDatagram},
    },
    path::Path,
    time::Duration,
};

fn check(n: libc::c_int) -> io::Result<libc::c_int> {
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n)
    }
}

fn winsize(fd: i32) -> io::Result<libc::winsize> {
    unsafe {
        let mut s = std::mem::zeroed::<libc::winsize>();
        check(libc::ioctl(fd, libc::TIOCGWINSZ, &mut s))?;
        Ok(s)
    }
}

/// The size of the terminal on stdout.
pub fn size() -> io::Result<Size> {
    let s = winsize(1)?;
    Ok(Size {
        cols: s.ws_col,
        rows: s.ws_row,
        xpixel: s.ws_xpixel,
        ypixel: s.ws_ypixel,
    })
}

fn to_winsize(size: Size) -> libc::winsize {
    libc::winsize {
        ws_col: size.cols,
        ws_row: size.rows,
        ws_xpixel: size.xpixel,
        ws_ypixel: size.ypixel,
    }
}

/// `$SHELL`, or `/bin/sh`.
pub fn default_shell() -> OsString {
    std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into())
}

/// The terminal's modes, saved before the session changes them.
pub struct TerminalMode {
    original: libc::termios,
}

impl TerminalMode {
    pub fn save() -> io::Result<Self> {
        let mut original = unsafe { std::mem::zeroed() };
        check(unsafe { libc::tcgetattr(0, &mut original) })?;
        Ok(Self { original })
    }

    pub fn enter_raw(&self) -> io::Result<()> {
        let mut raw = self.original;
        unsafe {
            libc::cfmakeraw(&mut raw);
        }
        check(unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) }).map(drop)
    }
}

impl Drop for TerminalMode {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.original);
        }
    }
}

/// bash, fish and zsh hooks reporting over a datagram socket.
pub struct Hooks {
    inner: shell::Hooks,
    /// The end the child inherits. Dropped once the child has it.
    sender: Option<UnixDatagram>,
}

impl Hooks {
    pub fn prepare(
        shell: &Path,
        mark_output: bool,
        mark_prompt: bool,
        report_cwd: bool,
    ) -> io::Result<Option<Self>> {
        Ok(
            shell::Hooks::prepare(shell, mark_output, mark_prompt, report_cwd)?.map(
                |(inner, sender)| Self {
                    inner,
                    sender: Some(sender),
                },
            ),
        )
    }

    pub fn shell(&self) -> Shell {
        self.inner.shell
    }

    /// One event message, or `WouldBlock`.
    pub fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.events.recv(buf)
    }
}

struct Child(i32);

impl Child {
    fn wait(&mut self) -> io::Result<i32> {
        let mut status = 0;
        loop {
            if unsafe { libc::waitpid(self.0, &mut status, 0) } >= 0 {
                self.0 = -1;
                return Ok(if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    128 + libc::WTERMSIG(status)
                });
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.0 < 0 {
            return;
        }
        // The master is dropped first (hangup). Don't block on a shell that ignores it.
        unsafe {
            libc::kill(self.0, libc::SIGKILL);
            while libc::waitpid(self.0, std::ptr::null_mut(), 0) < 0
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        }
    }
}

pub struct WakeHandle {
    write: OwnedFd,
}

impl WakeHandle {
    pub fn signal(&self) {
        let byte = [1u8];
        loop {
            let n = unsafe { libc::write(self.write.as_raw_fd(), byte.as_ptr().cast(), 1) };
            if n >= 0 {
                break;
            }
            match io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                // EAGAIN/EWOULDBLOCK means the pipe already has unread bytes,
                // so poll() is guaranteed to wake up.
                _ => break,
            }
        }
    }
}

struct WakePipe {
    // Dropped before `read` so the bound `WakeHandle` is removed under the
    // waker's mutex before the read end closes, preventing EPIPE/SIGPIPE.
    _binding: crate::waker::WakeBinding,
    waker: crate::SessionWaker,
    read: OwnedFd,
}

impl WakePipe {
    fn new(waker: &crate::SessionWaker) -> io::Result<Self> {
        let (read, write) = nonblocking_cloexec_pipe()?;
        let binding = waker.bind(WakeHandle { write });
        Ok(Self {
            _binding: binding,
            waker: waker.clone(),
            read,
        })
    }

    fn fd(&self) -> i32 {
        self.read.as_raw_fd()
    }

    fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            let n =
                unsafe { libc::read(self.read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                continue;
            }
            if n == 0 {
                break;
            }
            match io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                _ => break,
            }
        }
        self.waker.clear_pending();
    }
}

fn nonblocking_cloexec_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1 as libc::c_int; 2];
    check(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
    let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    for fd in [read.as_raw_fd(), write.as_raw_fd()] {
        let fd_flags = check(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
        check(unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) })?;
        let fl_flags = check(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
        check(unsafe { libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK) })?;
    }
    #[cfg(target_os = "macos")]
    {
        // Defense in depth alongside WakePipe's drop order.
        let _ = unsafe { libc::fcntl(write.as_raw_fd(), libc::F_SETNOSIGPIPE, 1) };
    }
    Ok((read, write))
}

/// A child running on a pseudo terminal.
pub struct Pty {
    // Dropped before the child: the hangup comes first.
    master: File,
    child: Child,
    wake: Option<WakePipe>,
    #[cfg(target_os = "macos")]
    slave_rdev: Option<u32>,
    #[cfg(target_os = "linux")]
    slave_path: Option<String>,
}

impl Pty {
    pub fn spawn(
        spawn: &Spawn<'_>,
        mut hooks: Option<&mut Hooks>,
        mode: &TerminalMode,
    ) -> io::Result<Self> {
        let zdotdir = hooks.as_ref().and_then(|hooks| hooks.inner.zdotdir());
        let unix_env = if !spawn.env.is_empty() || zdotdir.is_some() {
            Some(crate::env::build_unix_env(spawn.env, zdotdir)?)
        } else {
            None
        };
        let environment = unix_env.as_ref().map(|env| {
            env.entries
                .iter()
                .map(|v| v.as_ptr())
                .chain(std::iter::once(std::ptr::null()))
                .collect::<Vec<_>>()
        });
        let program = CString::new(spawn.program.as_bytes())?;
        let exec_path = match &unix_env {
            Some(env) if !spawn.program.as_bytes().contains(&b'/') => {
                crate::env::resolve_in_path(spawn.program, env.path.as_deref())?
            }
            _ => program.clone(),
        };
        let arguments = spawn
            .args
            .iter()
            .map(|arg| CString::new(arg.as_bytes()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut args = vec![program.as_ptr()];
        if spawn.direct {
            args.extend(arguments.iter().map(|arg| arg.as_ptr()));
        } else {
            if let Some(hooks) = &hooks {
                args.extend(hooks.inner.args.iter().map(|arg| arg.as_ptr()));
            }
            args.push(c"-i".as_ptr());
        }
        args.push(std::ptr::null());
        // Prepared before forking: the child only calls async-signal-safe functions.
        let mut exec_error = format!("{}: cannot execute ", spawn.name).into_bytes();
        exec_error.extend_from_slice(program.as_bytes());
        exec_error.extend_from_slice(b"\r\n");
        let sender = hooks
            .as_ref()
            .and_then(|hooks| hooks.sender.as_ref())
            .map(|sender| sender.as_raw_fd());
        // Darwin declares both forkpty inputs as mutable. Keep the saved mode intact.
        let mut s = to_winsize(spawn.size);
        let mut original = mode.original;
        let mut fd = -1;
        let mut slave_name = [0 as libc::c_char; 256];
        let pid = check(unsafe {
            libc::forkpty(
                &mut fd,
                slave_name.as_mut_ptr(),
                &raw mut original,
                &raw mut s,
            )
        })?;
        if pid == 0 {
            unsafe {
                if let Some(sender) = sender {
                    if libc::fcntl(sender, libc::F_SETFD, 0) < 0 {
                        libc::_exit(127);
                    }
                }
                if let Some(env) = &environment {
                    libc::execve(exec_path.as_ptr(), args.as_ptr(), env.as_ptr());
                } else if spawn.direct {
                    libc::execvp(program.as_ptr(), args.as_ptr());
                } else {
                    libc::execv(program.as_ptr(), args.as_ptr());
                }
                libc::write(2, exec_error.as_ptr().cast(), exec_error.len());
                libc::_exit(127);
            }
        }
        let child = Child(pid);
        // Drop the parent's copy of the sending socket.
        if let Some(hooks) = &mut hooks {
            hooks.sender = None;
        }
        let master = unsafe { File::from_raw_fd(fd) };
        let flags = check(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
        check(unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
        #[cfg(target_os = "macos")]
        let slave_rdev = slave_device_rdev(&slave_name);
        #[cfg(target_os = "linux")]
        let slave_path = slave_device_path(&slave_name);
        Ok(Self {
            master,
            child,
            wake: None,
            #[cfg(target_os = "macos")]
            slave_rdev,
            #[cfg(target_os = "linux")]
            slave_path,
        })
    }

    pub fn attach_waker(&mut self, waker: &crate::SessionWaker) -> io::Result<()> {
        self.wake = Some(WakePipe::new(waker)?);
        Ok(())
    }

    pub fn resize(&mut self, size: Size) -> io::Result<()> {
        let s = to_winsize(size);
        check(unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &s) }).map(drop)
    }

    /// Wait until child output, room for input to the child (when `writing`),
    /// terminal input (when `reading`), or an external wake is available, or
    /// the timeout passes.
    pub fn poll(&mut self, reading: bool, writing: bool, timeout: Duration) -> io::Result<Ready> {
        let mut fds = [
            libc::pollfd {
                fd: if reading { 0 } else { -1 },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN | if writing { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: self.wake.as_ref().map_or(-1, WakePipe::fd),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds: libc::nfds_t = if self.wake.is_some() { 3 } else { 2 };
        let ms = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        if let Err(e) = check(unsafe { libc::poll(fds.as_mut_ptr(), nfds, ms) }) {
            if e.kind() == io::ErrorKind::Interrupted {
                return Ok(Ready::default());
            }
            return Err(e);
        }
        let woken = self.wake.is_some() && fds[2].revents & libc::POLLIN != 0;
        if woken {
            if let Some(wake) = &self.wake {
                wake.drain();
            }
        }
        Ok(Ready {
            output: fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0,
            writable: fds[1].revents & libc::POLLOUT != 0,
            input: fds[0].revents != 0,
            woken,
        })
    }

    /// Child output. 0 once the child side is closed.
    pub fn read_output(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.master.read(buf) {
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            other => other,
        }
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.master.write(bytes)
    }

    /// Terminal input. 0 at end of input.
    pub fn read_input(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    pub fn wait(&mut self) -> io::Result<i32> {
        self.child.wait()
    }

    /// Initial process group ID of the spawned child (equal to its PID after `forkpty`).
    pub fn child_pgid(&self) -> Option<i32> {
        (self.child.0 > 0).then_some(self.child.0)
    }

    /// Foreground process group ID currently controlling the PTY, if any.
    pub fn foreground_pgid(&self) -> Option<i32> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        (pgid > 0).then_some(pgid)
    }

    /// Sorted PIDs currently belonging to foreground process group `pgid`.
    pub fn foreground_pgrp_pids(&self, pgid: i32) -> Vec<i32> {
        #[cfg(target_os = "macos")]
        {
            macos_pgrp_pids(pgid)
        }
        #[cfg(target_os = "linux")]
        {
            linux_pgrp_pids(pgid)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = pgid;
            Vec::new()
        }
    }

    /// Command-line `argv` of the deepest TTY-attached process in `pids`.
    pub fn foreground_command(&self, _pgid: i32, pids: &[i32]) -> Option<Vec<String>> {
        #[cfg(target_os = "macos")]
        {
            macos_foreground_command(pids, self.slave_rdev)
        }
        #[cfg(target_os = "linux")]
        {
            linux_foreground_command(pids, self.slave_path.as_deref())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = pids;
            None
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn pick_deepest(entries: &[(i32, i32)]) -> Option<i32> {
    if entries.is_empty() {
        return None;
    }
    let depth_of = |start: i32| -> usize {
        let mut depth = 0;
        let mut cur = start;
        for _ in 0..entries.len() {
            let Some(&(_, ppid)) = entries.iter().find(|&&(p, _)| p == cur) else {
                break;
            };
            if ppid == cur || !entries.iter().any(|&(p, _)| p == ppid) {
                break;
            }
            cur = ppid;
            depth += 1;
        }
        depth
    };
    entries
        .iter()
        .map(|&(pid, _)| {
            let is_leaf = !entries
                .iter()
                .any(|&(other, ppid)| other != pid && ppid == pid);
            (is_leaf, depth_of(pid), pid)
        })
        .max()
        .map(|(_, _, pid)| pid)
}

#[cfg(target_os = "macos")]
fn slave_device_rdev(name: &[libc::c_char]) -> Option<u32> {
    if name.first().copied().unwrap_or(0) == 0 {
        return None;
    }
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::stat(name.as_ptr(), &mut st) } == 0).then_some(st.st_rdev as u32)
}

#[cfg(target_os = "macos")]
fn macos_pgrp_pids(pgid: i32) -> Vec<i32> {
    if pgid <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0 as libc::pid_t; 64];
    loop {
        // Unlike `proc_listpids` (which returns byte length), `proc_listpgrppids`
        // returns the number of PIDs written into `buf`.
        let count = unsafe {
            libc::proc_listpgrppids(
                pgid,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        };
        if count <= 0 {
            return Vec::new();
        }
        let count = count as usize;
        if count < buf.len() || buf.len() >= 1024 {
            buf.truncate(count.min(buf.len()));
            buf.sort_unstable();
            return buf;
        }
        buf.resize(buf.len() * 2, 0);
    }
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct ProcFileInfo {
    fi_openflags: u32,
    fi_status: u32,
    fi_offset: libc::off_t,
    fi_type: i32,
    fi_guardflags: u32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct VnodeFdInfo {
    pfi: ProcFileInfo,
    pvi: libc::vnode_info,
}

#[cfg(target_os = "macos")]
const PROC_PIDFDVNODEINFO: libc::c_int = 1;

#[cfg(target_os = "macos")]
fn macos_uses_pty(pid: i32, slave_rdev: u32) -> bool {
    for fd in [1, 0] {
        let mut info: VnodeFdInfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<VnodeFdInfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidfdinfo(pid, fd, PROC_PIDFDVNODEINFO, (&raw mut info).cast(), size)
        };
        if ret == size
            && (info.pvi.vi_stat.vst_mode & libc::S_IFMT) == libc::S_IFCHR
            && info.pvi.vi_stat.vst_rdev == slave_rdev
        {
            return true;
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn macos_bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let ret =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (ret == size).then_some(info)
}

#[cfg(target_os = "macos")]
fn macos_foreground_command(pids: &[i32], slave_rdev: Option<u32>) -> Option<Vec<String>> {
    if pids.is_empty() {
        return None;
    }
    let mut all = Vec::with_capacity(pids.len());
    let mut tty = Vec::with_capacity(pids.len());
    for &pid in pids {
        if pid <= 0 {
            continue;
        }
        let ppid = macos_bsd_info(pid).map_or(0, |info| info.pbi_ppid as i32);
        all.push((pid, ppid));
        if slave_rdev.is_some_and(|rdev| macos_uses_pty(pid, rdev)) {
            tty.push((pid, ppid));
        }
    }
    let chosen = pick_deepest(if tty.is_empty() { &all } else { &tty })?;
    if let Some(argv) = macos_process_argv(chosen) {
        if !argv.is_empty() {
            return Some(argv);
        }
    }
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe { libc::proc_pidpath(chosen, path.as_mut_ptr().cast(), path.len() as u32) };
    if len > 0 {
        path.truncate(len as usize);
        if let Ok(s) = String::from_utf8(path) {
            if !s.is_empty() {
                return Some(vec![s]);
            }
        }
    }
    let info = macos_bsd_info(chosen)?;
    let name = c_char_array_to_string(&info.pbi_name)
        .filter(|s| !s.is_empty())
        .or_else(|| c_char_array_to_string(&info.pbi_comm))?;
    (!name.is_empty()).then(|| vec![name])
}

#[cfg(target_os = "macos")]
fn c_char_array_to_string(buf: &[libc::c_char]) -> Option<String> {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&b| b as u8).collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(target_os = "macos")]
fn macos_process_argv(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buf = vec![0u8; 4096];
    let mut len = buf.len();
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        if io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return None;
        }
        let mut needed = 0usize;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut needed,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || needed == 0
        {
            return None;
        }
        len = needed.min(64 * 1024);
        buf.resize(len, 0);
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
    }
    buf.truncate(len);
    parse_macos_procargs2(&buf)
}

#[cfg(target_os = "macos")]
fn parse_macos_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    if buf.len() < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?);
    if argc <= 0 {
        return None;
    }
    let argc = (argc as usize).min(256);
    let mut i = 4;
    // Skip exec_path and any trailing NUL padding before argv[0].
    while i < buf.len() && buf[i] != 0 {
        i += 1;
    }
    while i < buf.len() && buf[i] == 0 {
        i += 1;
    }
    let mut args = Vec::with_capacity(argc.min(16));
    for _ in 0..argc {
        if i >= buf.len() {
            break;
        }
        let start = i;
        while i < buf.len() && buf[i] != 0 {
            i += 1;
        }
        args.push(String::from_utf8_lossy(&buf[start..i]).into_owned());
        if i < buf.len() {
            i += 1;
        }
    }
    (!args.is_empty()).then_some(args)
}

#[cfg(target_os = "linux")]
fn slave_device_path(name: &[libc::c_char]) -> Option<String> {
    if name.first().copied().unwrap_or(0) == 0 {
        return None;
    }
    let cstr = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    cstr.to_str().ok().map(str::to_owned)
}

#[cfg(target_os = "linux")]
fn linux_stat_ppid_pgrp(pid: i32) -> Option<(i32, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit_once(") ")?.1;
    let mut fields = after.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse().ok()?;
    let pgrp = fields.next()?.parse().ok()?;
    Some((ppid, pgrp))
}

#[cfg(target_os = "linux")]
fn linux_pgrp_pids(pgid: i32) -> Vec<i32> {
    if pgid <= 0 {
        return Vec::new();
    }
    // Fast path: walk the descendant tree rooted at `pgid` via task/*/children.
    if linux_stat_ppid_pgrp(pgid).is_some_and(|(_, g)| g == pgid) {
        let mut found = vec![pgid];
        let mut queue = vec![pgid];
        while let Some(pid) = queue.pop() {
            let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
                continue;
            };
            for task in tasks.flatten() {
                let Ok(children) = std::fs::read_to_string(task.path().join("children")) else {
                    continue;
                };
                for token in children.split_whitespace() {
                    let Ok(child) = token.parse::<i32>() else {
                        continue;
                    };
                    if found.contains(&child) {
                        continue;
                    }
                    if linux_stat_ppid_pgrp(child).is_some_and(|(_, g)| g == pgid) {
                        found.push(child);
                        queue.push(child);
                    }
                }
            }
        }
        found.sort_unstable();
        return found;
    }
    // Fallback if the process group leader exited while children remain in `pgid`.
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        if linux_stat_ppid_pgrp(pid).is_some_and(|(_, g)| g == pgid) {
            found.push(pid);
        }
    }
    found.sort_unstable();
    found
}

#[cfg(target_os = "linux")]
fn linux_uses_pty(pid: i32, slave_path: &str) -> bool {
    [1, 0].into_iter().any(|fd| {
        std::fs::read_link(format!("/proc/{pid}/fd/{fd}"))
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .is_some_and(|target| target == slave_path)
    })
}

#[cfg(target_os = "linux")]
fn linux_foreground_command(pids: &[i32], slave_path: Option<&str>) -> Option<Vec<String>> {
    if pids.is_empty() {
        return None;
    }
    let mut all = Vec::with_capacity(pids.len());
    let mut tty = Vec::with_capacity(pids.len());
    for &pid in pids {
        if pid <= 0 {
            continue;
        }
        let ppid = linux_stat_ppid_pgrp(pid).map_or(0, |(p, _)| p);
        all.push((pid, ppid));
        if slave_path.is_some_and(|path| linux_uses_pty(pid, path)) {
            tty.push((pid, ppid));
        }
    }
    let chosen = pick_deepest(if tty.is_empty() { &all } else { &tty })?;
    if let Ok(raw) = std::fs::read(format!("/proc/{chosen}/cmdline")) {
        let args: Vec<String> = raw
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        if !args.is_empty() {
            return Some(args);
        }
    }
    let comm = std::fs::read_to_string(format!("/proc/{chosen}/comm")).ok()?;
    let comm = comm.trim();
    (!comm.is_empty()).then(|| vec![comm.to_owned()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_deepest_prefers_leaf_child_over_parent() {
        assert_eq!(pick_deepest(&[(10, 1), (11, 10), (12, 11)]), Some(12));
        assert_eq!(pick_deepest(&[(10, 1)]), Some(10));
        assert_eq!(pick_deepest(&[]), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parses_macos_procargs2_layout() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&3i32.to_ne_bytes());
        raw.extend_from_slice(b"/usr/local/bin/node\0\0\0\0");
        raw.extend_from_slice(b"node\0/opt/bin/claude\0--resume\0HOME=/tmp\0");
        assert_eq!(
            parse_macos_procargs2(&raw),
            Some(vec![
                "node".to_owned(),
                "/opt/bin/claude".to_owned(),
                "--resume".to_owned(),
            ])
        );
    }

    fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let n = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        assert!(n >= 0, "poll failed: {}", io::Error::last_os_error());
        n > 0 && (pfd.revents & libc::POLLIN != 0)
    }

    #[test]
    fn nonblocking_cloexec_pipe_sets_expected_flags() {
        let (read, write) = nonblocking_cloexec_pipe().unwrap();
        for fd in [read.as_raw_fd(), write.as_raw_fd()] {
            let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(fd_flags >= 0);
            assert_ne!(fd_flags & libc::FD_CLOEXEC, 0);
            let fl_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            assert!(fl_flags >= 0);
            assert_ne!(fl_flags & libc::O_NONBLOCK, 0);
        }
    }

    #[test]
    fn wake_pipe_delivers_pre_bind_post_bind_and_coalesced_flood_wakes() {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
            thread,
            time::Instant,
        };

        // Pre-bind wake is remembered and immediately readable once attached.
        let waker = crate::SessionWaker::new();
        waker.wake();
        assert!(waker.is_pending());
        let pipe = WakePipe::new(&waker).unwrap();
        assert!(poll_readable(pipe.fd(), 0));
        pipe.drain();
        assert!(!poll_readable(pipe.fd(), 0));
        assert!(!waker.is_pending());

        // Cross-thread wake interrupts a long poll quickly.
        let bg = waker.clone();
        let started = Instant::now();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            bg.wake();
        });
        assert!(poll_readable(pipe.fd(), 500));
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(150),
            "poll took too long to wake: {elapsed:?}"
        );
        pipe.drain();
        assert!(!poll_readable(pipe.fd(), 0));
        handle.join().unwrap();

        // Flooding wake() beyond OS pipe buffer must never block (handles EAGAIN)
        // and a single drain() empties the pipe completely.
        for _ in 0..100_000 {
            waker.wake();
        }
        assert!(poll_readable(pipe.fd(), 0));
        pipe.drain();
        assert!(!poll_readable(pipe.fd(), 0));
        assert!(!waker.is_pending());

        // Dropping an older WakePipe after re-binding must not clobber the newer one.
        let newer = WakePipe::new(&waker).unwrap();
        drop(pipe);
        waker.wake();
        assert!(poll_readable(newer.fd(), 0));
        newer.drain();
        assert!(!waker.is_pending());

        // Concurrent wake() calls during drop must never block or trigger SIGPIPE.
        let stop = Arc::new(AtomicBool::new(false));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let w = waker.clone();
                let s = Arc::clone(&stop);
                thread::spawn(move || {
                    while !s.load(Ordering::Relaxed) {
                        w.wake();
                    }
                })
            })
            .collect();
        thread::sleep(Duration::from_millis(5));
        drop(newer);
        thread::sleep(Duration::from_millis(5));
        stop.store(true, Ordering::Relaxed);
        for worker in workers {
            worker.join().unwrap();
        }
        // Any wake after unbind stays pending for a future session.
        assert!(waker.is_pending());
        let rebound = WakePipe::new(&waker).unwrap();
        assert!(poll_readable(rebound.fd(), 0));
        rebound.drain();
        assert!(!waker.is_pending());
    }
}
