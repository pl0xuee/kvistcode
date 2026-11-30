//! Background CLI runs that can never open a browser.
//!
//! A provider CLI that finds no usable sign-in may start its own OAuth login and open
//! the sign-in page with `xdg-open` (or `open`, `gio`, `$BROWSER`, ...). That is right
//! when the person clicked "Sign in", and wrong for a status, usage or version check
//! Kvistcode runs on its own. [`no_browser`] puts a private folder of no-op launchers
//! first on the child's `PATH` and points `BROWSER` at one of them, so such a check
//! fails quietly instead of popping up a login page.
//!
//! Only Unix gets stubs: on Windows browsers open through the shell (`start`,
//! `ShellExecute`), which a `PATH` entry can't intercept, so there it is a no-op.
//! A CLI that runs a launcher by its full path (`/usr/bin/xdg-open`) isn't caught
//! either; callers still bound such runs with a timeout and kill the process group.

use std::ffi::OsString;
use std::path::Path;

/// Launchers CLIs use to open a URL. Each becomes a script that exits 0.
#[cfg(unix)]
const LAUNCHERS: &[&str] = &[
    "xdg-open",
    "xdg-mime",
    "gtk-launch",
    "sensible-browser",
    "x-www-browser",
    "www-browser",
    "gio",
    "gvfs-open",
    "gnome-open",
    "kde-open",
    "kde-open5",
    "kde-open6",
    "kioclient",
    "kioclient5",
    "exo-open",
    "mate-open",
    "wslview",
    #[cfg(target_os = "macos")]
    "open",
];

/// What `BROWSER` points at.
#[cfg(unix)]
const BROWSER_STUB: &str = "kvistcode-no-browser";

#[cfg(unix)]
const STUB_SCRIPT: &str =
    "#!/bin/sh\n# Kvistcode: background checks never open a browser.\nexit 0\n";

/// The folder of stubs, created once per process (`None` if it couldn't be).
pub fn stub_dir() -> Option<&'static Path> {
    #[cfg(unix)]
    {
        static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        DIR.get_or_init(|| match create_stub_dir() {
            Ok(dir) => Some(dir),
            Err(e) => {
                tracing::warn!("couldn't set up the no-browser folder: {e}");
                None
            }
        })
        .as_deref()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// `<temp>/kvistcode-nobrowser-<uid>`, reused only when it is a real folder that this
/// user owns and nobody else can write to; otherwise a fresh, randomly named one.
#[cfg(unix)]
fn create_stub_dir() -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // SAFETY: getuid has no preconditions and can't fail.
    let uid = unsafe { libc::getuid() };
    let tmp = std::env::temp_dir();
    let shared = tmp.join(format!("kvistcode-nobrowser-{uid}"));
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    let dir = match builder.create(&shared) {
        Ok(()) => shared,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // symlink_metadata: a symlink planted under that name is not our folder.
            let ours = std::fs::symlink_metadata(&shared)
                .is_ok_and(|m| m.file_type().is_dir() && m.uid() == uid && m.mode() & 0o077 == 0);
            if ours {
                shared
            } else {
                let fresh = tmp.join(format!(
                    "kvistcode-nobrowser-{uid}-{}",
                    uuid::Uuid::new_v4().simple()
                ));
                builder.create(&fresh)?;
                fresh
            }
        }
        Err(e) => return Err(e),
    };
    for name in LAUNCHERS.iter().copied().chain([BROWSER_STUB]) {
        write_stub(&dir.join(name))?;
    }
    Ok(dir)
}

/// Writes one stub atomically (another Kvistcode may be using the same folder).
#[cfg(unix)]
fn write_stub(path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if std::fs::read_to_string(path).is_ok_and(|s| s == STUB_SCRIPT) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&tmp)?;
    let res = f
        .write_all(STUB_SCRIPT.as_bytes())
        .and_then(|()| f.sync_all())
        .and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// The `PATH` a child gets when nothing overrides it (the AppImage's entries removed).
fn inherited_path() -> Option<OsString> {
    match crate::childenv::appimage_env_changes(std::env::vars_os())
        .into_iter()
        .find(|(k, _)| k == "PATH")
    {
        Some((_, v)) => v,
        None => std::env::var_os("PATH"),
    }
}

/// `dir` first, then `path`'s entries (an earlier copy of `dir` dropped).
fn path_with(dir: &Path, path: Option<OsString>) -> OsString {
    let rest = path
        .as_deref()
        .map(|p| {
            std::env::split_paths(p)
                .filter(|e| e != dir)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(rest))
        .unwrap_or_else(|_| dir.as_os_str().to_owned())
}

/// The variables that keep a child from opening a browser, given the `PATH` it would
/// otherwise have. Empty when there are no stubs (Windows, or the folder failed).
fn vars_for(path: Option<OsString>) -> Vec<(OsString, OsString)> {
    let Some(dir) = stub_dir() else {
        return Vec::new();
    };
    vec![
        ("PATH".into(), path_with(dir, path)),
        (
            "BROWSER".into(),
            dir.join(no_browser_name()).into_os_string(),
        ),
        // Gemini-style CLIs print the URL instead of opening it.
        ("NO_BROWSER".into(), "true".into()),
    ]
}

fn no_browser_name() -> &'static str {
    #[cfg(unix)]
    {
        BROWSER_STUB
    }
    #[cfg(not(unix))]
    {
        ""
    }
}

/// Makes `cmd` unable to open a browser. Call it after the child's own environment is
/// applied: it keeps a `PATH` set on `cmd` (adding the stubs in front of it).
pub fn no_browser(cmd: &mut std::process::Command) {
    let set_path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .map(|(_, v)| v.map(|v| v.to_os_string()));
    let path = match set_path {
        Some(explicit) => explicit,
        None => inherited_path(),
    };
    for (k, v) in vars_for(path) {
        cmd.env(k, v);
    }
}

/// [`no_browser`] as `(name, value)` pairs, for children started from an environment
/// list (`env` is that list: a `PATH` in it is kept, behind the stubs).
pub fn no_browser_env(env: &[(String, String)]) -> Vec<(String, String)> {
    let path = match env.iter().rev().find(|(k, _)| k == "PATH") {
        Some((_, v)) => Some(OsString::from(v)),
        None => inherited_path(),
    };
    vars_for(path)
        .into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    #[test]
    fn stubs_are_private_executables_that_exit_quietly() {
        let dir = stub_dir().expect("stub folder");
        let meta = std::fs::metadata(dir).unwrap();
        assert_eq!(meta.permissions().mode() & 0o077, 0, "folder is private");
        for name in LAUNCHERS.iter().copied().chain([BROWSER_STUB]) {
            let out = std::process::Command::new(dir.join(name))
                .arg("https://accounts.google.com/o/oauth2/auth")
                .output()
                .unwrap();
            assert!(out.status.success(), "{name}");
            assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{name}");
        }
    }

    #[test]
    fn stubs_go_in_front_of_an_explicit_path() {
        let dir = stub_dir().unwrap();
        let mut cmd = std::process::Command::new("true");
        cmd.env("PATH", "/opt/a:/usr/bin");
        no_browser(&mut cmd);
        let path = cmd
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v)
            .unwrap()
            .to_os_string();
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            parts,
            vec![dir.to_path_buf(), "/opt/a".into(), "/usr/bin".into()]
        );
        // Applying it twice doesn't stack copies.
        no_browser(&mut cmd);
        let again = cmd
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v)
            .unwrap()
            .to_os_string();
        assert_eq!(again, path);

        let env = no_browser_env(&[("PATH".into(), "/opt/b".into())]);
        let browser = env.iter().find(|(k, _)| k == "BROWSER").unwrap();
        assert!(Path::new(&browser.1).starts_with(dir));
        let p = &env.iter().find(|(k, _)| k == "PATH").unwrap().1;
        assert_eq!(p, &format!("{}:/opt/b", dir.display()));
    }
}
