//! Child-process environment merging, validation and Unix `PATH` resolution.
use std::{collections::BTreeMap, ffi::OsString, io};

#[cfg(unix)]
use std::{
    ffi::{CString, OsStr},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

/// A single environment mutation queued on [`crate::Session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EnvOp {
    Set(OsString, OsString),
    Remove(OsString),
}

/// Validate all queued environment operations up front so invalid keys or
/// values fail with [`io::ErrorKind::InvalidInput`] before touching the terminal.
#[cfg(any(unix, windows, test))]
pub(crate) fn validate_ops(ops: &[EnvOp]) -> io::Result<()> {
    #[cfg(unix)]
    {
        for op in ops {
            match op {
                EnvOp::Set(key, value) => {
                    validate_unix_key(key.as_bytes())?;
                    validate_unix_value(value.as_bytes())?;
                }
                EnvOp::Remove(key) => {
                    validate_unix_key(key.as_bytes())?;
                }
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        for op in ops {
            match op {
                EnvOp::Set(key, value) => {
                    validate_windows_key(key.encode_wide())?;
                    validate_windows_value(value.encode_wide())?;
                }
                EnvOp::Remove(key) => {
                    validate_windows_key(key.encode_wide())?;
                }
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = ops;
        Ok(())
    }
}

#[cfg(unix)]
fn validate_unix_key(bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "environment variable key must not be empty",
        ));
    }
    if bytes.contains(&b'=') || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "environment variable key must not contain '=' or NUL",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn validate_unix_value(bytes: &[u8]) -> io::Result<()> {
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "environment variable value must not contain NUL",
        ));
    }
    Ok(())
}

/// Deduplicated Unix `envp` payload plus the child's resolved `PATH` value.
#[cfg(unix)]
pub(crate) struct UnixEnv {
    pub entries: Vec<CString>,
    pub path: Option<OsString>,
}

/// Build a deduplicated Unix environment table from the inherited environment,
/// applying `Session` overrides first and optional zsh `ZDOTDIR` wrapping last.
#[cfg(unix)]
pub(crate) fn build_unix_env(ops: &[EnvOp], zdotdir: Option<&Path>) -> io::Result<UnixEnv> {
    build_unix_env_from(std::env::vars_os(), ops, zdotdir)
}

#[cfg(unix)]
pub(crate) fn build_unix_env_from(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    ops: &[EnvOp],
    zdotdir: Option<&Path>,
) -> io::Result<UnixEnv> {
    let mut map = BTreeMap::<OsString, OsString>::new();
    for (key, value) in base {
        let key_bytes = key.as_bytes();
        if key_bytes.is_empty()
            || key_bytes.contains(&b'=')
            || key_bytes.contains(&0)
            || value.as_bytes().contains(&0)
        {
            continue;
        }
        // POSIX `getenv` returns the first entry if duplicates exist in `environ`.
        map.entry(key).or_insert(value);
    }
    for op in ops {
        match op {
            EnvOp::Set(key, value) => {
                validate_unix_key(key.as_bytes())?;
                validate_unix_value(value.as_bytes())?;
                map.insert(key.clone(), value.clone());
            }
            EnvOp::Remove(key) => {
                validate_unix_key(key.as_bytes())?;
                map.remove(key);
            }
        }
    }
    if let Some(dir) = zdotdir {
        validate_unix_value(dir.as_os_str().as_bytes())?;
        map.remove(OsStr::new("_RSILLE_ORIG_ZDOTDIR"));
        if let Some(orig) = map.remove(OsStr::new("ZDOTDIR")) {
            map.insert(OsString::from("_RSILLE_ORIG_ZDOTDIR"), orig);
        }
        map.insert(OsString::from("ZDOTDIR"), dir.as_os_str().to_os_string());
    }
    let path = map.get(OsStr::new("PATH")).cloned();
    let mut entries = Vec::with_capacity(map.len());
    for (key, value) in map {
        let mut pair = Vec::with_capacity(key.as_bytes().len() + 1 + value.as_bytes().len());
        pair.extend_from_slice(key.as_bytes());
        pair.push(b'=');
        pair.extend_from_slice(value.as_bytes());
        entries.push(CString::new(pair).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "environment entry must not contain NUL",
            )
        })?);
    }
    Ok(UnixEnv { entries, path })
}

/// Resolve a bare executable name (containing no `/`) using the child's merged
/// `PATH`, checking `is_file()`, execute permission bits (`mode & 0o111 != 0`)
/// and `access(X_OK)`. Returns an absolute path ready for `execve` while leaving
/// `argv[0]` untouched.
#[cfg(unix)]
pub(crate) fn resolve_in_path(program: &OsStr, path: Option<&OsStr>) -> io::Result<CString> {
    let prog_bytes = program.as_bytes();
    if prog_bytes.is_empty() || prog_bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid program name",
        ));
    }
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("program not found in PATH: {}", program.to_string_lossy()),
        ));
    };
    let cwd = std::env::current_dir().ok();
    let mut saw_permission_denied = false;
    for dir in std::env::split_paths(path) {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir.as_path()
        };
        let joined = dir.join(program);
        let candidate = if joined.is_relative() {
            match &cwd {
                Some(cwd) => cwd.join(&joined),
                None => PathBuf::from(".").join(&joined),
            }
        } else {
            joined
        };
        match std::fs::metadata(&candidate) {
            Ok(meta) if meta.is_file() => {
                let mode = meta.permissions().mode();
                let c_candidate = CString::new(candidate.as_os_str().as_bytes()).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "resolved executable path contains NUL",
                    )
                })?;
                if mode & 0o111 != 0
                    && unsafe { libc::access(c_candidate.as_ptr(), libc::X_OK) == 0 }
                {
                    return Ok(c_candidate);
                }
                saw_permission_denied = true;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                saw_permission_denied = true;
            }
            Err(_) => {}
        }
    }
    if saw_permission_denied {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "program in PATH is not executable: {}",
                program.to_string_lossy()
            ),
        ))
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("program not found in PATH: {}", program.to_string_lossy()),
        ))
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WinEnvOp {
    Set(Vec<u16>, Vec<u16>),
    Remove(Vec<u16>),
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct WinEnvKey {
    /// False for hidden per-drive current-directory entries (`=C:`, `=D:`, ...),
    /// placing them ahead of ordinary environment variables.
    normal: bool,
    upper: Vec<u16>,
}

#[cfg(any(windows, test))]
impl WinEnvKey {
    fn new(raw: &[u16]) -> Self {
        Self {
            normal: raw.first().copied() != Some(u16::from(b'=')),
            upper: uppercase_utf16(raw),
        }
    }
}

#[cfg(any(windows, test))]
fn uppercase_utf16(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        match decoded {
            Ok(ch) => {
                let mut buf = [0u16; 2];
                for upper in ch.to_uppercase() {
                    out.extend_from_slice(upper.encode_utf16(&mut buf));
                }
            }
            Err(unpaired) => out.push(unpaired.unpaired_surrogate()),
        }
    }
    out
}

#[cfg(any(windows, test))]
fn validate_windows_key(mut units: impl Iterator<Item = u16>) -> io::Result<()> {
    let Some(first) = units.next() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "environment variable key must not be empty",
        ));
    };
    for unit in std::iter::once(first).chain(units) {
        if unit == 0 || unit == u16::from(b'=') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "environment variable key must not contain '=' or NUL",
            ));
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn validate_windows_value(mut units: impl Iterator<Item = u16>) -> io::Result<()> {
    if units.any(|unit| unit == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "environment variable value must not contain NUL",
        ));
    }
    Ok(())
}

/// Build a UTF-16 `KEY=VAL\0...\0\0` environment block for `CreateProcessW`
/// with `CREATE_UNICODE_ENVIRONMENT`, deduplicated and sorted case-insensitively
/// while preserving leading drive current-directory entries (`=C:=...`).
#[cfg(windows)]
pub(crate) fn build_windows_env_block(ops: &[EnvOp]) -> io::Result<Vec<u16>> {
    let base = std::env::vars_os().map(|(k, v)| {
        (
            k.encode_wide().collect::<Vec<u16>>(),
            v.encode_wide().collect::<Vec<u16>>(),
        )
    });
    let win_ops: Vec<WinEnvOp> = ops
        .iter()
        .map(|op| match op {
            EnvOp::Set(k, v) => WinEnvOp::Set(k.encode_wide().collect(), v.encode_wide().collect()),
            EnvOp::Remove(k) => WinEnvOp::Remove(k.encode_wide().collect()),
        })
        .collect();
    build_windows_env_block_from(base, &win_ops)
}

#[cfg(any(windows, test))]
pub(crate) fn build_windows_env_block_from(
    base: impl IntoIterator<Item = (Vec<u16>, Vec<u16>)>,
    ops: &[WinEnvOp],
) -> io::Result<Vec<u16>> {
    let mut map = BTreeMap::<WinEnvKey, (Vec<u16>, Vec<u16>)>::new();
    for (key, value) in base {
        if key.is_empty()
            || key.contains(&0)
            || key[1..].contains(&u16::from(b'='))
            || value.contains(&0)
        {
            continue;
        }
        map.entry(WinEnvKey::new(&key)).or_insert((key, value));
    }
    for op in ops {
        match op {
            WinEnvOp::Set(key, value) => {
                validate_windows_key(key.iter().copied())?;
                validate_windows_value(value.iter().copied())?;
                map.insert(WinEnvKey::new(key), (key.clone(), value.clone()));
            }
            WinEnvOp::Remove(key) => {
                validate_windows_key(key.iter().copied())?;
                map.remove(&WinEnvKey::new(key));
            }
        }
    }
    let mut block = Vec::new();
    for (_, (key, value)) in map {
        block.extend_from_slice(&key);
        block.push(u16::from(b'='));
        block.extend_from_slice(&value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn decode_windows_block(block: &[u16]) -> Vec<String> {
        assert!(block.len() >= 2, "block must be double-NUL terminated");
        assert_eq!(&block[block.len() - 2..], &[0, 0]);
        let body = &block[..block.len() - 1];
        if body == [0] {
            return Vec::new();
        }
        body.split(|&u| u == 0)
            .filter(|entry| !entry.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    #[test]
    fn windows_env_block_merges_case_insensitively_sorts_and_keeps_drive_entries_first() {
        let base = [
            ("Path", r"C:\Windows"),
            ("_UNDER", "1"),
            ("=D:", r"D:\work"),
            ("b_var", "2"),
            ("=C:", r"C:\Users\dev"),
            ("!BANG", "bang"),
            ("RemoveMe", "old"),
            ("0NUM", "zero"),
            ("ALPHA", "a"),
        ]
        .into_iter()
        .map(|(k, v)| (utf16(k), utf16(v)));

        let ops = [
            WinEnvOp::Set(utf16("PATH"), utf16(r"C:\Custom")),
            WinEnvOp::Remove(utf16("removeme")),
            WinEnvOp::Set(utf16("Overlay_Sock"), utf16(r"\\.\pipe\rsille")),
            WinEnvOp::Set(utf16("alpha"), utf16("A2")),
            WinEnvOp::Set(utf16("UNICODE_VAL"), utf16("中文🦀")),
        ];

        let block = build_windows_env_block_from(base, &ops).unwrap();
        let entries = decode_windows_block(&block);
        assert_eq!(
            entries,
            vec![
                r"=C:=C:\Users\dev",
                r"=D:=D:\work",
                "!BANG=bang",
                "0NUM=zero",
                "alpha=A2",
                "b_var=2",
                r"Overlay_Sock=\\.\pipe\rsille",
                r"PATH=C:\Custom",
                "UNICODE_VAL=中文🦀",
                "_UNDER=1",
            ]
        );
    }

    #[test]
    fn windows_env_block_handles_empty_block_and_override_order() {
        let base = [("Foo", "1")]
            .into_iter()
            .map(|(k, v)| (utf16(k), utf16(v)));
        let empty = build_windows_env_block_from(base, &[WinEnvOp::Remove(utf16("FOO"))]).unwrap();
        assert_eq!(empty, vec![0, 0]);
        assert!(decode_windows_block(&empty).is_empty());

        let restored = build_windows_env_block_from(
            [(utf16("Foo"), utf16("1"))],
            &[
                WinEnvOp::Remove(utf16("foo")),
                WinEnvOp::Set(utf16("FOO"), utf16("2")),
            ],
        )
        .unwrap();
        assert_eq!(decode_windows_block(&restored), vec!["FOO=2"]);
    }

    #[test]
    fn windows_env_rejects_empty_equals_and_nul() {
        for bad in [
            WinEnvOp::Set(utf16(""), utf16("1")),
            WinEnvOp::Set(utf16("A=B"), utf16("1")),
            WinEnvOp::Set(utf16("=C:"), utf16("1")),
            WinEnvOp::Set(utf16("A\0B"), utf16("1")),
            WinEnvOp::Set(utf16("A"), utf16("1\0b")),
            WinEnvOp::Remove(utf16("")),
            WinEnvOp::Remove(utf16("A=B")),
            WinEnvOp::Remove(utf16("A\0B")),
        ] {
            let err = build_windows_env_block_from(std::iter::empty(), &[bad]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_env_deduplicates_applies_order_and_wraps_zdotdir_after_overrides() {
        let base = [
            ("PATH", "/usr/bin"),
            ("KEEP", "base"),
            ("KEEP", "duplicate-ignored"),
            ("DROP", "bye"),
            ("ZDOTDIR", "/parent/zdotdir"),
            ("_RSILLE_ORIG_ZDOTDIR", "/stale"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));

        let ops = [
            EnvOp::Set("FOO".into(), "1".into()),
            EnvOp::Set("FOO".into(), "2".into()),
            EnvOp::Remove("DROP".into()),
            EnvOp::Set("ZDOTDIR".into(), "/session/zdotdir".into()),
            EnvOp::Set("PATH".into(), "/custom/bin:/usr/bin".into()),
        ];

        let env = build_unix_env_from(base, &ops, Some(Path::new("/tmp/rsille-zsh"))).unwrap();
        assert_eq!(env.path, Some(OsString::from("/custom/bin:/usr/bin")));
        let rendered: Vec<String> = env
            .entries
            .iter()
            .map(|c| c.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            rendered,
            vec![
                "FOO=2",
                "KEEP=base",
                "PATH=/custom/bin:/usr/bin",
                "ZDOTDIR=/tmp/rsille-zsh",
                "_RSILLE_ORIG_ZDOTDIR=/session/zdotdir",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_env_remove_zdotdir_does_not_restore_parent_zdotdir_with_zsh_hooks() {
        let base = [
            ("ZDOTDIR", "/parent/zdotdir"),
            ("_RSILLE_ORIG_ZDOTDIR", "/stale"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));

        let env = build_unix_env_from(
            base,
            &[EnvOp::Remove("ZDOTDIR".into())],
            Some(Path::new("/tmp/rsille-zsh")),
        )
        .unwrap();
        let rendered: Vec<String> = env
            .entries
            .iter()
            .map(|c| c.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(rendered, vec!["ZDOTDIR=/tmp/rsille-zsh"]);
    }

    #[cfg(unix)]
    #[test]
    fn unix_env_rejects_empty_equals_and_nul_keys_and_values() {
        for bad in [
            EnvOp::Set("".into(), "1".into()),
            EnvOp::Set("A=B".into(), "1".into()),
            EnvOp::Set("A\0B".into(), "1".into()),
            EnvOp::Set("A".into(), "1\0b".into()),
            EnvOp::Remove("".into()),
            EnvOp::Remove("A=B".into()),
            EnvOp::Remove("A\0B".into()),
        ] {
            assert_eq!(
                validate_ops(std::slice::from_ref(&bad)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                build_unix_env_from(std::iter::empty(), &[bad], None)
                    .err()
                    .unwrap()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_in_path_checks_is_file_and_executable_bits() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let dir3 = tempfile::tempdir().unwrap();

        // dir1/tool is a directory (must be skipped).
        std::fs::create_dir(dir1.path().join("tool")).unwrap();
        // dir2/tool is a non-executable file (mode 0o644, must be skipped).
        let non_exec = dir2.path().join("tool");
        std::fs::write(&non_exec, "#!/bin/sh\necho bad\n").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        // dir3/tool is an executable file (mode 0o755, must be chosen).
        let exec = dir3.path().join("tool");
        std::fs::write(&exec, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();

        let search = std::env::join_paths([dir1.path(), dir2.path(), dir3.path()]).unwrap();
        let resolved = resolve_in_path(OsStr::new("tool"), Some(&search)).unwrap();
        assert_eq!(resolved.as_bytes(), exec.as_os_str().as_bytes());

        // Without dir3, only non-executable file matches -> PermissionDenied.
        let non_exec_only = std::env::join_paths([dir1.path(), dir2.path()]).unwrap();
        let err = resolve_in_path(OsStr::new("tool"), Some(&non_exec_only)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        // Only directory matches -> NotFound.
        let dir_only = std::env::join_paths([dir1.path()]).unwrap();
        let err = resolve_in_path(OsStr::new("tool"), Some(&dir_only)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        // Missing or empty PATH -> NotFound.
        assert_eq!(
            resolve_in_path(OsStr::new("tool"), None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            resolve_in_path(OsStr::new("tool"), Some(OsStr::new("")))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        // Symlink to an executable file resolves cleanly.
        let link_dir = tempfile::tempdir().unwrap();
        let link = link_dir.path().join("linked-tool");
        std::os::unix::fs::symlink(&exec, &link).unwrap();
        let resolved_link =
            resolve_in_path(OsStr::new("linked-tool"), Some(link_dir.path().as_os_str())).unwrap();
        assert_eq!(resolved_link.as_bytes(), link.as_os_str().as_bytes());
    }
}
