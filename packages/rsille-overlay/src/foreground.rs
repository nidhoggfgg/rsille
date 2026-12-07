//! Normalize and match PTY foreground commands against an alternate-screen allowlist.
use std::path::Path;

/// Normalize allowlist entries to lowercase command basenames.
pub(crate) fn normalize_allowlist(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| normalize_token(name))
        .collect()
}

/// Return whether a foreground process `argv` matches any entry in `allowlist`.
/// `allowlist` must already be normalized with [`normalize_allowlist`].
pub(crate) fn matches_allowlist(argv: &[String], allowlist: &[String]) -> bool {
    if allowlist.is_empty() {
        return false;
    }
    let Some(command) = extract_command_name(argv) else {
        return false;
    };
    allowlist
        .iter()
        .any(|allowed| matches_name(&command, allowed))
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
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed);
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
        assert!(matches_allowlist(&args(&["/opt/homebrew/bin/codex"]), &allow));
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
        assert!(matches_allowlist(
            &args(&["uv", "run", "aider"]),
            &allow
        ));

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
}
