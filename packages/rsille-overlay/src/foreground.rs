//! Track, normalize, and match PTY foreground commands.
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

/// Minimum interval between `foreground_pgrp_pids` scans while the foreground
/// process group ID has not changed.
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) const SCAN_INTERVAL: Duration = Duration::from_millis(250);

/// Window after `Pty::spawn` during which a silent child's `argv` may still be
/// settling across `fork` -> `exec`.
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
const EXEC_SETTLE_WINDOW: Duration = Duration::from_secs(1);

/// OS process inspection backend used by [`ForegroundTracker`].
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) trait ForegroundProbe {
    fn foreground_pgid(&self) -> Option<i32>;
    fn foreground_pgrp_pids(&self, pgid: i32) -> Vec<i32>;
    fn foreground_command(&self, pgid: i32, pids: &[i32]) -> Option<Vec<String>>;
}

/// Cached PTY foreground command tracker shared across primary and alternate screens.
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) struct ForegroundTracker {
    fallback: Option<String>,
    child_pgid: Option<i32>,
    shell_pgid: Option<i32>,
    has_hooks: bool,
    shell_idle: bool,
    awaiting_child_exec: bool,
    started_at: Instant,
    pending_force: bool,
    last_pgid: Option<i32>,
    last_pids: Vec<i32>,
    command: Option<String>,
    probe_incomplete: bool,
    last_scan: Option<Instant>,
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
impl ForegroundTracker {
    pub(crate) fn new(
        command: &[OsString],
        direct: bool,
        child_pgid: Option<i32>,
        has_hooks: bool,
        now: Instant,
    ) -> Self {
        let cmd: Vec<String> = command
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let fallback = extract_command_name(&cmd);
        Self {
            fallback: fallback.clone(),
            child_pgid,
            shell_pgid: (!direct).then_some(child_pgid).flatten(),
            has_hooks,
            shell_idle: false,
            awaiting_child_exec: child_pgid.is_some(),
            started_at: now,
            pending_force: false,
            last_pgid: None,
            last_pids: Vec::new(),
            command: fallback,
            probe_incomplete: false,
            last_scan: None,
        }
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    pub(crate) fn needs_refresh(&self) -> bool {
        self.pending_force
    }

    /// Notify that the child has produced PTY output (so `fork` -> `exec` has completed).
    pub(crate) fn note_child_output(&mut self) {
        if self.awaiting_child_exec {
            self.awaiting_child_exec = false;
            self.pending_force = true;
        }
    }

    /// Update shell idle/invalidation state from an interactive shell hook event.
    #[cfg(any(unix, test))]
    pub(crate) fn note_shell_event(&mut self, event: crate::ShellEvent<'_>) {
        match event {
            crate::ShellEvent::Prompt => {
                self.shell_idle = self.has_hooks;
                self.awaiting_child_exec = false;
                self.pending_force = true;
            }
            crate::ShellEvent::Exec(_) | crate::ShellEvent::Done(_) => {
                self.shell_idle = false;
                self.awaiting_child_exec = false;
                self.pending_force = true;
            }
            crate::ShellEvent::Read => {
                self.shell_idle = false;
            }
            crate::ShellEvent::Edit(_) => {}
        }
    }

    /// Refresh the cached foreground command name using `probe`.
    ///
    /// Immediately rescans when `force` is set, a shell lifecycle event invalidated
    /// the cache, or `foreground_pgid()` changed. Otherwise uses the safe idle fast
    /// path at interactive shell prompts and throttles `foreground_pgrp_pids` scans
    /// to [`SCAN_INTERVAL`].
    pub(crate) fn refresh(
        &mut self,
        probe: &impl ForegroundProbe,
        now: Instant,
        force: bool,
    ) -> Option<&str> {
        let forced = force || std::mem::take(&mut self.pending_force);
        let Some(pgid) = probe.foreground_pgid() else {
            self.last_pgid = None;
            self.last_pids.clear();
            self.last_scan = Some(now);
            self.command = self.fallback.clone();
            self.probe_incomplete = false;
            return self.command.as_deref();
        };
        let pgid_changed = self.last_pgid != Some(pgid);
        let settling = self.awaiting_child_exec;
        let idle_fast_path = !forced
            && !pgid_changed
            && !settling
            && !self.probe_incomplete
            && self.shell_idle
            && self.shell_pgid == Some(pgid);
        if idle_fast_path {
            return self.command.as_deref();
        }
        if !forced
            && !pgid_changed
            && self
                .last_scan
                .is_some_and(|last| now.saturating_duration_since(last) < SCAN_INTERVAL)
        {
            return self.command.as_deref();
        }
        let pids = probe.foreground_pgrp_pids(pgid);
        let pids_changed = pids != self.last_pids;
        let recheck_argv = settling
            || self.probe_incomplete
            || self.command.as_deref().is_some_and(is_shell_command);
        self.last_pgid = Some(pgid);
        self.last_pids = pids;
        self.last_scan = Some(now);
        if forced || pgid_changed || pids_changed || recheck_argv {
            if let Some(argv) = probe.foreground_command(pgid, &self.last_pids) {
                self.command = extract_command_name(&argv);
                self.probe_incomplete = self.command.is_none();
            } else {
                self.command = self.fallback.clone();
                self.probe_incomplete = true;
            }
        }
        if self.awaiting_child_exec
            && (self.child_pgid.is_some_and(|c| c != pgid)
                || now.saturating_duration_since(self.started_at) >= EXEC_SETTLE_WINDOW)
        {
            self.awaiting_child_exec = false;
        }
        self.command.as_deref()
    }
}

#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
fn is_shell_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ash" | "ksh" | "mksh" | "csh" | "tcsh"
    )
}

/// Normalize allowlist entries to lowercase command basenames.
pub(crate) fn normalize_allowlist(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| normalize_token(name))
        .collect()
}

/// Return whether a normalized logical command name matches any entry in `allowlist`.
/// `allowlist` must already be normalized with [`normalize_allowlist`].
#[cfg_attr(not(any(unix, windows, test)), allow(dead_code))]
pub(crate) fn matches_allowlist_name(command: &str, allowlist: &[String]) -> bool {
    allowlist
        .iter()
        .any(|allowed| matches_name(command, allowed))
}

/// Return whether a foreground process `argv` matches any entry in `allowlist`.
/// `allowlist` must already be normalized with [`normalize_allowlist`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn matches_allowlist(argv: &[String], allowlist: &[String]) -> bool {
    if allowlist.is_empty() {
        return false;
    }
    let Some(command) = extract_command_name(argv) else {
        return false;
    };
    matches_allowlist_name(&command, allowlist)
}

/// Resolve the logical command name from a process `argv`.
///
/// Only unwraps known wrappers and script runtimes (`env`, `node`, `bun`,
/// `deno`, `python*`, `npx`, `uv`, `uvx`, `ruby`, `perl`, `tsx`) so ordinary
/// programs like `nvim codex.rs` always resolve strictly to `nvim`.
pub(crate) fn extract_command_name(argv: &[String]) -> Option<String> {
    extract_at(argv, 0)
}

fn extract_at(argv: &[String], mut idx: usize) -> Option<String> {
    while idx < argv.len() && argv[idx].trim().is_empty() {
        idx += 1;
    }
    let raw = argv.get(idx)?;
    let cmd = normalize_token(raw)?;

    if cmd == "env" {
        return unwrap_env(argv, idx + 1).or(Some(cmd));
    }
    if matches!(cmd.as_str(), "node" | "nodejs" | "bun" | "deno" | "tsx") {
        return unwrap_js_runtime(&cmd, argv, idx + 1).or(Some(cmd));
    }
    if is_python(&cmd) {
        return unwrap_python(argv, idx + 1).or(Some(cmd));
    }
    if matches!(cmd.as_str(), "npx" | "uvx") {
        return unwrap_package_runner(argv, idx + 1).or(Some(cmd));
    }
    if cmd == "uv" {
        return unwrap_uv(argv, idx + 1).or(Some(cmd));
    }
    if matches!(cmd.as_str(), "ruby" | "perl") {
        return unwrap_script_lang(&cmd, argv, idx + 1).or(Some(cmd));
    }

    Some(cmd)
}

fn unwrap_env(argv: &[String], mut i: usize) -> Option<String> {
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if matches!(arg, "-u" | "-C" | "-P" | "--unset" | "--chdir") {
            i += 2;
            continue;
        }
        if arg == "-S" || arg == "--split-string" {
            // `-S "node /path/to/claude"` passes a single string; split minimally.
            let next = argv.get(i + 1)?;
            let parts: Vec<String> = next.split_whitespace().map(str::to_owned).collect();
            return extract_at(&parts, 0);
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        if arg.contains('=') && !arg.starts_with('/') && !arg.starts_with('.') {
            i += 1;
            continue;
        }
        return extract_at(argv, i);
    }
    extract_at(argv, i)
}

fn unwrap_js_runtime(runtime: &str, argv: &[String], mut i: usize) -> Option<String> {
    if matches!(runtime, "bun" | "deno") && argv.get(i).is_some_and(|a| a == "run") {
        i += 1;
    }
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            return argv.get(i + 1).and_then(|s| script_identity(s));
        }
        if matches!(arg, "-e" | "--eval" | "-p" | "--print" | "eval") {
            return None;
        }
        if matches!(
            arg,
            "-r" | "--require"
                | "--loader"
                | "--import"
                | "-C"
                | "--conditions"
                | "--env-file"
                | "--env-file-if-exists"
                | "--config"
                | "-c"
                | "--title"
                | "--tsconfig"
                | "--preload"
                | "--cwd"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return script_identity(arg);
    }
    None
}

fn is_python(cmd: &str) -> bool {
    matches!(cmd, "python" | "python2" | "python3" | "pypy" | "pypy3")
        || cmd
            .strip_prefix("python3.")
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        || cmd
            .strip_prefix("python2.")
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
}

fn unwrap_python(argv: &[String], mut i: usize) -> Option<String> {
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            return argv.get(i + 1).and_then(|s| script_identity(s));
        }
        if arg == "-c" || arg == "-" {
            return None;
        }
        if arg == "-m" {
            let module = argv.get(i + 1)?;
            let top = module.split('.').next().unwrap_or(module);
            return normalize_token(top);
        }
        if let Some(module) = arg.strip_prefix("-m") {
            if !module.is_empty() {
                let top = module.split('.').next().unwrap_or(module);
                return normalize_token(top);
            }
        }
        if matches!(arg, "-W" | "-X" | "--check-hash-based-pycs") {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return script_identity(arg);
    }
    None
}

fn unwrap_package_runner(argv: &[String], mut i: usize) -> Option<String> {
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if matches!(
            arg,
            "-p" | "--package" | "--from" | "--with" | "--python" | "-c" | "--call"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return package_spec_identity(arg);
    }
    argv.get(i).and_then(|arg| package_spec_identity(arg))
}

fn unwrap_uv(argv: &[String], mut i: usize) -> Option<String> {
    while i < argv.len() && argv[i].starts_with('-') {
        if matches!(
            argv[i].as_str(),
            "--directory" | "--project" | "--config-file" | "--cache-dir"
        ) {
            i += 2;
        } else {
            i += 1;
        }
    }
    match argv.get(i)?.as_str() {
        "run" => i += 1,
        "tool" if argv.get(i + 1).is_some_and(|a| a == "run") => i += 2,
        _ => return None,
    }
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if matches!(
            arg,
            "--with" | "--from" | "--python" | "-p" | "--directory" | "--project" | "--package"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return extract_at(argv, i);
    }
    extract_at(argv, i)
}

fn unwrap_script_lang(lang: &str, argv: &[String], mut i: usize) -> Option<String> {
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            return argv.get(i + 1).and_then(|s| script_identity(s));
        }
        if arg == "-e" || (lang == "perl" && arg == "-E") {
            return None;
        }
        if matches!(arg, "-I" | "-r" | "-C") {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return script_identity(arg);
    }
    None
}

fn package_spec_identity(spec: &str) -> Option<String> {
    // Handle npm specs like `@openai/codex@latest` or `@google/gemini-cli`.
    let without_scope = if let Some(rest) = spec.strip_prefix('@') {
        rest.split_once('/').map_or(rest, |(_, name)| name)
    } else {
        spec
    };
    let without_version = without_scope
        .split_once('@')
        .map_or(without_scope, |(name, _)| name);
    let without_extras = without_version
        .split_once('[')
        .map_or(without_version, |(name, _)| name);
    normalize_token(without_extras)
}

fn script_identity(path_str: &str) -> Option<String> {
    let path = Path::new(path_str);
    let file_name = path.file_name()?.to_str()?;
    let stem = strip_script_ext(file_name).to_ascii_lowercase();
    if stem.is_empty() {
        return None;
    }
    if !is_generic_entrypoint(&stem) {
        return Some(stem);
    }
    // Generic entrypoints such as `.../claude-code/cli.js` or
    // `.../gemini-cli/dist/index.js`: climb to the owning package directory.
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_ascii_lowercase();
            if !lower.is_empty() && !lower.starts_with('@') && !is_generic_dir(&lower) {
                return Some(lower);
            }
        }
        cur = dir.parent();
    }
    Some(stem)
}

fn is_generic_entrypoint(stem: &str) -> bool {
    matches!(
        stem,
        "cli" | "index" | "main" | "app" | "entry" | "bundle" | "run" | "__main__"
    )
}

fn is_generic_dir(dir: &str) -> bool {
    matches!(
        dir,
        "bin"
            | "dist"
            | "build"
            | "lib"
            | "src"
            | "out"
            | "cjs"
            | "esm"
            | "cli"
            | "libexec"
            | "node_modules"
            | "package"
            | "vendor"
    )
}

fn strip_script_ext(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [
        ".exe", ".cmd", ".bat", ".mjs", ".cjs", ".mts", ".cts", ".js", ".ts", ".py", ".sh", ".rb",
        ".pl",
    ] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

fn normalize_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle both Unix and Windows path separators for cross-platform configs.
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let base = base.strip_prefix('-').unwrap_or(base); // login shell `-zsh`
    let lower = base.to_ascii_lowercase();
    let stripped = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn matches_name(detected: &str, allowed: &str) -> bool {
    if detected == allowed {
        return true;
    }
    let Some(suffix) = detected.strip_prefix(allowed) else {
        return false;
    };
    let Some(rest) = suffix.strip_prefix('-') else {
        return false;
    };
    matches!(rest, "cli" | "code")
        || [
            "aarch64", "arm64", "x86_64", "amd64", "darwin", "linux", "windows", "win32",
        ]
        .iter()
        .any(|prefix| {
            rest == *prefix
                || rest
                    .strip_prefix(prefix)
                    .is_some_and(|after| after.starts_with('-'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn resolves_native_binaries_and_never_inspects_ordinary_file_arguments() {
        let allow = normalize_allowlist(&["codex".into(), "claude".into(), "gemini".into()]);
        assert!(matches_allowlist(
            &args(&["/opt/homebrew/bin/codex"]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&["/vendor/codex-aarch64-apple-darwin", "--model", "o3"]),
            &allow
        ));
        assert!(!matches_allowlist(&args(&["nvim", "codex.rs"]), &allow));
        assert!(!matches_allowlist(&args(&["less", "claude.log"]), &allow));
        assert!(!matches_allowlist(&args(&["ssh", "codex"]), &allow));
        assert!(!matches_allowlist(&args(&["tmux"]), &allow));
    }

    #[test]
    fn unwraps_node_python_env_and_package_runners() {
        let allow = normalize_allowlist(&[
            "codex".into(),
            "claude".into(),
            "gemini".into(),
            "aider".into(),
        ]);
        assert!(matches_allowlist(
            &args(&["node", "/opt/homebrew/bin/claude", "--resume"]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&[
                "node",
                "--no-warnings",
                "/usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&[
                "node",
                "/opt/lib/node_modules/@google/gemini-cli/dist/index.js"
            ]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&["python3", "-m", "aider", "--dark-mode"]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&["python3.12", "/Users/u/.local/bin/aider"]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&["/usr/bin/env", "FOO=1", "node", "/opt/bin/claude"]),
            &allow
        ));
        assert!(matches_allowlist(
            &args(&["npx", "-y", "@openai/codex@latest"]),
            &allow
        ));
        assert!(matches_allowlist(&args(&["uv", "run", "aider"]), &allow));

        // Inline evaluation snippets must stay on the interpreter name and not match.
        assert!(!matches_allowlist(
            &args(&["node", "-e", "console.log('claude')"]),
            &allow
        ));
        assert!(!matches_allowlist(
            &args(&["python3", "-c", "import aider"]),
            &allow
        ));
    }

    #[test]
    fn avoids_overly_broad_prefix_matches() {
        let allow = normalize_allowlist(&["codex".into()]);
        assert!(!matches_allowlist(&args(&["codex-helper"]), &allow));
        assert!(!matches_allowlist(&args(&["codex2"]), &allow));
        assert!(matches_allowlist(&args(&["codex-cli"]), &allow));
    }

    #[test]
    fn extracts_pi_codex_claude_and_rejects_editor_file_args() {
        assert_eq!(
            extract_command_name(&args(&["node", "/opt/homebrew/bin/pi"])),
            Some("pi".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "bun",
                "run",
                "/Users/u/.local/bin/pi",
                "--model",
                "x"
            ])),
            Some("pi".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "node",
                "/usr/local/lib/node_modules/@earendil-works/pi-coding-agent/dist/cli.js"
            ])),
            Some("pi-coding-agent".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "node",
                "/usr/local/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js"
            ])),
            Some("pi-coding-agent".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "npx",
                "-y",
                "@mariozechner/pi-coding-agent@latest"
            ])),
            Some("pi-coding-agent".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "env",
                "NODE_OPTIONS=--max-old-space-size=4096",
                "codex"
            ])),
            Some("codex".into())
        );
        assert_eq!(
            extract_command_name(&args(&[
                "node",
                "/usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ])),
            Some("claude-code".into())
        );
        assert_eq!(
            extract_command_name(&args(&["nvim", "codex.rs"])),
            Some("nvim".into())
        );

        let pi_only = normalize_allowlist(&["pi".into()]);
        assert!(matches_allowlist_name("pi", &pi_only));
        assert!(!matches_allowlist_name("pi-coding-agent", &pi_only));

        let pi_explicit = normalize_allowlist(&["pi".into(), "pi-coding-agent".into()]);
        assert!(matches_allowlist_name("pi", &pi_explicit));
        assert!(matches_allowlist_name("pi-coding-agent", &pi_explicit));
    }

    struct MockProbe {
        pgid: Option<i32>,
        pids: Vec<i32>,
        argv: Option<Vec<String>>,
        pgrp_calls: std::cell::Cell<usize>,
        cmd_calls: std::cell::Cell<usize>,
    }

    impl MockProbe {
        fn new(pgid: Option<i32>, pids: Vec<i32>, argv: Option<&[&str]>) -> Self {
            Self {
                pgid,
                pids,
                argv: argv.map(args),
                pgrp_calls: std::cell::Cell::new(0),
                cmd_calls: std::cell::Cell::new(0),
            }
        }
    }

    impl ForegroundProbe for MockProbe {
        fn foreground_pgid(&self) -> Option<i32> {
            self.pgid
        }

        fn foreground_pgrp_pids(&self, _pgid: i32) -> Vec<i32> {
            self.pgrp_calls.set(self.pgrp_calls.get() + 1);
            self.pids.clone()
        }

        fn foreground_command(&self, _pgid: i32, _pids: &[i32]) -> Option<Vec<String>> {
            self.cmd_calls.set(self.cmd_calls.get() + 1);
            self.argv.clone()
        }
    }

    #[test]
    fn tracker_idle_fast_path_skips_scans_and_invalidates_on_exec() {
        let t0 = Instant::now();
        let mut tracker = ForegroundTracker::new(&[], false, Some(100), true, t0);
        let mut probe = MockProbe::new(Some(100), vec![100], Some(&["-zsh"]));

        // Prompt arrives -> enters idle state after one forced scan.
        tracker.note_shell_event(crate::ShellEvent::Prompt);
        assert_eq!(tracker.refresh(&probe, t0, false), Some("zsh"));
        assert_eq!(probe.pgrp_calls.get(), 1);
        assert_eq!(probe.cmd_calls.get(), 1);

        // Even well past SCAN_INTERVAL, idle prompt hits fast path with zero extra scans.
        assert_eq!(
            tracker.refresh(&probe, t0 + Duration::from_secs(2), false),
            Some("zsh")
        );
        assert_eq!(probe.pgrp_calls.get(), 1);
        assert_eq!(probe.cmd_calls.get(), 1);

        // `exec codex` fires ShellEvent::Exec before execve completes.
        tracker.note_shell_event(crate::ShellEvent::Exec("exec codex"));
        // Immediate forced scan still observes `zsh` pre-execve.
        assert_eq!(
            tracker.refresh(&probe, t0 + Duration::from_secs(2), false),
            Some("zsh")
        );
        assert_eq!(probe.pgrp_calls.get(), 2);
        assert_eq!(probe.cmd_calls.get(), 2);

        // Now execve replaces PID 100 in-place with `codex` (same pgid & pid!).
        probe.argv = Some(args(&["codex"]));
        // Throttled before SCAN_INTERVAL...
        assert_eq!(
            tracker.refresh(&probe, t0 + Duration::from_millis(2100), false),
            Some("zsh")
        );
        assert_eq!(probe.pgrp_calls.get(), 2);
        // ...and picks up `codex` once SCAN_INTERVAL elapses because shell_idle is false
        // and the cached command was a shell (`zsh`).
        assert_eq!(
            tracker.refresh(&probe, t0 + Duration::from_millis(2300), false),
            Some("codex")
        );
        assert_eq!(probe.pgrp_calls.get(), 3);
        assert_eq!(probe.cmd_calls.get(), 3);

        // Once replaced by non-shell `codex`, unchanged pids no longer re-read argv.
        assert_eq!(
            tracker.refresh(&probe, t0 + Duration::from_millis(2700), false),
            Some("codex")
        );
        assert_eq!(probe.pgrp_calls.get(), 4);
        assert_eq!(probe.cmd_calls.get(), 3);
    }

    #[test]
    fn tracker_detects_single_pid_child_spawn_and_wrapper_exec() {
        let t0 = Instant::now();
        let cmd = vec![
            OsString::from("/bin/sh"),
            OsString::from("-c"),
            OsString::from("wrapper"),
        ];
        let mut tracker = ForegroundTracker::new(&cmd, true, Some(200), false, t0);
        let mut probe = MockProbe::new(Some(200), vec![200], Some(&["/bin/sh", "wrapper.sh"]));

        tracker.note_child_output();
        assert_eq!(tracker.refresh(&probe, t0, false), Some("sh"));
        assert_eq!(probe.pgrp_calls.get(), 1);
        assert_eq!(probe.cmd_calls.get(), 1);

        // Wrapper script `exec`s codex with the exact same single PID (no `last_pids.len() <= 1` blind spot).
        probe.argv = Some(args(&["node", "/opt/homebrew/bin/pi"]));
        assert_eq!(
            tracker.refresh(&probe, t0 + SCAN_INTERVAL, false),
            Some("pi")
        );
        assert_eq!(probe.pgrp_calls.get(), 2);
        assert_eq!(probe.cmd_calls.get(), 2);

        // Single-process `pi` spawns `nvim` in the same pgid -> pids change -> detected after SCAN_INTERVAL.
        probe.pids = vec![200, 201];
        probe.argv = Some(args(&["nvim", "main.rs"]));
        assert_eq!(
            tracker.refresh(&probe, t0 + SCAN_INTERVAL * 2, false),
            Some("nvim")
        );
        assert_eq!(probe.pgrp_calls.get(), 3);
        assert_eq!(probe.cmd_calls.get(), 3);

        // Switching pgid bypasses SCAN_INTERVAL throttle immediately.
        probe.pgid = Some(300);
        probe.pids = vec![300];
        probe.argv = Some(args(&["claude"]));
        assert_eq!(
            tracker.refresh(
                &probe,
                t0 + SCAN_INTERVAL * 2 + Duration::from_millis(10),
                false
            ),
            Some("claude")
        );
        assert_eq!(probe.pgrp_calls.get(), 4);
        assert_eq!(probe.cmd_calls.get(), 4);
    }

    #[test]
    fn tracker_falls_back_to_session_command_when_pgid_is_unavailable() {
        let t0 = Instant::now();
        let probe = MockProbe::new(None, Vec::new(), None);

        let direct_cmd = vec![
            OsString::from("node"),
            OsString::from("/opt/homebrew/bin/pi"),
        ];
        let mut direct_tracker = ForegroundTracker::new(&direct_cmd, true, None, false, t0);
        assert_eq!(direct_tracker.refresh(&probe, t0, true), Some("pi"));
        assert_eq!(probe.pgrp_calls.get(), 0);

        let mut shell_tracker = ForegroundTracker::new(&[], false, None, false, t0);
        assert_eq!(shell_tracker.refresh(&probe, t0, true), None);
    }
}
