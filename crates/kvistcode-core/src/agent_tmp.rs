//! Agents' temp files. Each agent gets a folder of its own in Kvistcode's data folder
//! (`<data>/tmp/<start of its id>`), given to its process as `CLAUDE_CODE_TMPDIR` and
//! `TMPDIR`. What Claude Code and the agent's builds and tests write there lands on disk next
//! to Kvistcode's data instead of a shared `/tmp`, which on many Linux systems (a headless
//! server especially) is a small RAM disk that nothing empties. A folder per agent can be
//! removed with the agent, and is never touched while its agent runs.
//!
//! Left alone:
//! - Windows and macOS: the system's temp folder is already per user, on disk, and emptied by
//!   the system.
//! - Sandboxed agents: they get a private `/tmp` that goes away with them, and the sandbox
//!   keeps the set of host folders they can write to small.
//! - A `TMPDIR` the user set (in Kvistcode's own environment or the agent's): their choice.
//!   `TMPDIR=/tmp` is the default spelled out, so it doesn't count.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The folder in Kvistcode's data folder that holds the agents' temp folders.
pub const DIR: &str = "tmp";

/// Entries in the folder of an agent that isn't running are removed once nothing in them has
/// changed for this long.
pub const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Characters of the agent's id that name its folder: short, so paths in it stay short.
const NAME_LEN: usize = 8;

/// The longest folder given as `TMPDIR`. Programs make Unix sockets in it, and a socket's
/// whole path must fit in 108 bytes (Python's `pymp-…/listener-…` adds about 35).
/// `CLAUDE_CODE_TMPDIR` has no limit: Claude Code moves its sockets elsewhere itself.
const MAX_TMPDIR_LEN: usize = 70;

/// The system keeps temp files on disk, per user, and empties them (Windows, macOS).
const SYSTEM_TEMP_ON_DISK: bool = cfg!(any(windows, target_os = "macos"));

/// The folder holding every agent's temp folder.
pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

/// The name of an agent's temp folder: the start of its id. Empty for an id without letters
/// or digits (never a real one).
pub fn folder_name(agent_id: &str) -> String {
    agent_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(NAME_LEN)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Whether an agent's process gets a temp folder of Kvistcode's. Pure, for testing.
pub fn wanted(system_temp_on_disk: bool, sandboxed: bool) -> bool {
    !system_temp_on_disk && !sandboxed
}

/// The temp folder to give an agent's process (made when missing), or None when its temp
/// files are left where they go anyway (see the module notes) or the folder can't be made.
pub fn for_launch(data_dir: &Path, agent_id: &str, sandboxed: bool) -> Option<PathBuf> {
    if !wanted(SYSTEM_TEMP_ON_DISK, sandboxed) {
        return None;
    }
    ensure(data_dir, agent_id)
}

/// Where an agent's temp folder is (made or not). None for an id it can't be named after.
pub fn folder(data_dir: &Path, agent_id: &str) -> Option<PathBuf> {
    let name = folder_name(agent_id);
    (!name.is_empty()).then(|| root(data_dir).join(name))
}

/// Makes an agent's temp folder (and the folder holding it), private to this user.
pub fn ensure(data_dir: &Path, agent_id: &str) -> Option<PathBuf> {
    let dir = folder(data_dir, agent_id)?;
    let root = root(data_dir);
    match make_private(&root).and_then(|()| make_private(&dir)) {
        Ok(()) => Some(dir),
        Err(e) => {
            tracing::warn!("agent temp folder {}: {e}", dir.display());
            None
        }
    }
}

/// Makes `dir` (its parent exists) with mode 0700, or checks that the one there is a real
/// folder (not a link) and makes it 0700.
fn make_private(dir: &Path) -> std::io::Result<()> {
    // Only Unix changes the builder (its mode); elsewhere `mut` would be unused.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other(
            "something other than a folder is there",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Whether the user chose a value for `name` themselves: in the agent's own environment
/// (`own`), or inherited by Kvistcode (`inherited`). An empty value is no choice, and
/// neither is `TMPDIR=/tmp`, the default spelled out. Pure, for testing.
pub fn explicitly_set(name: &str, inherited: Option<&OsStr>, own: &[(String, String)]) -> bool {
    if own.iter().any(|(k, _)| k == name) {
        return true;
    }
    inherited.is_some_and(|v| {
        !v.is_empty() && !(name == "TMPDIR" && matches!(v.to_str(), Some("/tmp" | "/tmp/")))
    })
}

/// The variables that point an agent's process at `folder`, leaving out the ones `is_set`
/// says the user chose. Pure, for testing.
pub fn temp_vars(folder: &Path, is_set: impl Fn(&str) -> bool) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if !is_set("CLAUDE_CODE_TMPDIR") {
        out.push(("CLAUDE_CODE_TMPDIR", folder.to_path_buf()));
    }
    if !is_set("TMPDIR") && folder.as_os_str().len() <= MAX_TMPDIR_LEN {
        out.push(("TMPDIR", folder.to_path_buf()));
    }
    out
}

/// Points a child at its temp folder. `own` is the environment given to it on top of
/// Kvistcode's.
pub(crate) fn apply(cmd: &mut tokio::process::Command, folder: &Path, own: &[(String, String)]) {
    let is_set = |name: &str| explicitly_set(name, std::env::var_os(name).as_deref(), own);
    for (name, value) in temp_vars(folder, is_set) {
        cmd.env(name, value);
    }
}

/// What a temp clean-up did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub freed_bytes: u64,
    /// Folders something was removed from.
    pub cleaned: u32,
    /// Folders left alone because their agent is running.
    pub skipped_busy: u32,
}

/// Cleans the agents' temp folders in `root`: in each folder whose name isn't in `in_use`,
/// removes the entries nothing has changed in for `stale_after` (every entry for zero), and
/// then the folder itself when it is empty and `owned` says no agent has it. Links are
/// removed as links, never followed; a `root` that is a link is left alone.
pub fn clean(
    root: &Path,
    in_use: &dyn Fn(&str) -> bool,
    owned: &dyn Fn(&str) -> bool,
    stale_after: Duration,
    now: SystemTime,
) -> Cleaned {
    let mut out = Cleaned::default();
    if !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return out;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if in_use(&name) {
            out.skipped_busy += 1;
            continue;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let freed = if kind.is_dir() {
            let freed = remove_stale(&path, stale_after, now);
            if !owned(&name) && is_empty_dir(&path) {
                let _ = std::fs::remove_dir(&path);
            }
            freed
        } else if is_stale(&path, stale_after, now) {
            // A stray file or link: not a folder of Kvistcode's.
            remove_entry(&path)
        } else {
            0
        };
        if freed > 0 {
            out.cleaned += 1;
            out.freed_bytes += freed;
        }
    }
    out
}

/// Removes the entries in `folder` (a real folder, not a link) nothing has changed in for
/// `stale_after`. Bytes freed.
fn remove_stale(folder: &Path, stale_after: Duration, now: SystemTime) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_stale(p, stale_after, now))
        .map(|p| remove_entry(&p))
        .sum()
}

/// Removes one agent's whole temp folder (its agent is gone). Bytes freed.
pub fn remove_folder(root: &Path, name: &str) -> u64 {
    if name.is_empty() || !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return 0;
    }
    let path = root.join(name);
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
        return 0;
    }
    remove_entry(&path)
}

/// Removes a file, a link (not what it points to) or a folder and all in it. Bytes freed.
fn remove_entry(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    let size = crate::storage::entry_size(path);
    // `remove_dir_all` removes links inside as links: it never follows them out.
    let removed = if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Ok(()) => size,
        Err(e) => {
            tracing::debug!("temp file {}: {e}", path.display());
            0
        }
    }
}

/// Nothing in `path` has changed for `stale_after`. Zero counts everything as stale.
fn is_stale(path: &Path, stale_after: Duration, now: SystemTime) -> bool {
    if stale_after.is_zero() {
        return true;
    }
    match newest_change(path) {
        Some(t) => now.duration_since(t).is_ok_and(|age| age >= stale_after),
        None => false,
    }
}

/// The newest modification time of `path` and everything in it. Links count by their own
/// time and are never followed.
fn newest_change(path: &Path) -> Option<SystemTime> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let mut newest = meta.modified().ok()?;
    let mut stack = Vec::new();
    if meta.is_dir() {
        stack.push(path.to_path_buf());
    }
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if let Ok(t) = meta.modified() {
                newest = newest.max(t);
            }
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Some(newest)
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut e| e.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn folder_names_are_short_and_plain() {
        assert_eq!(
            folder_name("1A2B3C4D-5e6f-7a8b-9c0d-112233445566"),
            "1a2b3c4d"
        );
        assert_eq!(folder_name("../.."), "");
        assert_eq!(folder_name("ab"), "ab");
    }

    #[test]
    fn only_where_temp_files_would_go_to_a_shared_tmp() {
        assert!(wanted(false, false));
        assert!(!wanted(true, false), "Windows and macOS are left alone");
        assert!(!wanted(false, true), "a sandbox has its own /tmp");
        assert!(!wanted(true, true));
    }

    #[test]
    fn a_temp_folder_the_user_chose_is_kept() {
        let no_env: &[(String, String)] = &[];
        assert!(!explicitly_set("TMPDIR", None, no_env));
        assert!(!explicitly_set("TMPDIR", Some(OsStr::new("")), no_env));
        assert!(!explicitly_set("TMPDIR", Some(OsStr::new("/tmp")), no_env));
        assert!(!explicitly_set("TMPDIR", Some(OsStr::new("/tmp/")), no_env));
        assert!(explicitly_set(
            "TMPDIR",
            Some(OsStr::new("/big/disk")),
            no_env
        ));
        assert!(explicitly_set(
            "CLAUDE_CODE_TMPDIR",
            Some(OsStr::new("/tmp")),
            no_env
        ));
        // In the agent's own environment, any value counts (even `/tmp`).
        let own = vec![("TMPDIR".to_string(), "/tmp".to_string())];
        assert!(explicitly_set("TMPDIR", None, &own));

        let folder = Path::new("/home/u/.local/share/kvistcode/tmp/1a2b3c4d");
        let all = temp_vars(folder, none);
        assert_eq!(
            all.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["CLAUDE_CODE_TMPDIR", "TMPDIR"]
        );
        assert!(all.iter().all(|(_, v)| v == folder));
        let kept = temp_vars(folder, |n| n == "TMPDIR");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "CLAUDE_CODE_TMPDIR");
        assert!(temp_vars(folder, |_| true).is_empty());
    }

    #[test]
    fn a_long_folder_is_not_given_as_tmpdir() {
        let long = PathBuf::from(format!("/home/{}/tmp/1a2b3c4d", "x".repeat(80)));
        let vars = temp_vars(&long, none);
        assert_eq!(vars.len(), 1);
        assert_eq!(vars[0].0, "CLAUDE_CODE_TMPDIR");
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let data = crate::testutil::scratch("agent-tmp-mode");
        let dir = ensure(&data, "1a2b3c4d-0000").unwrap();
        assert_eq!(dir, data.join("tmp/1a2b3c4d"));
        for d in [&dir, &data.join("tmp")] {
            let mode = std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", d.display());
        }
        // One made too open (by hand) is made private again.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure(&data, "1a2b3c4d-0000").unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_folder_is_refused() {
        let data = crate::testutil::scratch("agent-tmp-link");
        let elsewhere = crate::testutil::scratch("agent-tmp-elsewhere");
        std::fs::create_dir_all(data.join("tmp")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, data.join("tmp/1a2b3c4d")).unwrap();
        assert!(ensure(&data, "1a2b3c4d").is_none());
    }

    #[test]
    fn old_entries_go_new_ones_stay() {
        let data = crate::testutil::scratch("agent-tmp-age");
        let dir = ensure(&data, "aaaaaaaa").unwrap();
        std::fs::create_dir_all(dir.join("claude-1000/tasks")).unwrap();
        std::fs::write(dir.join("claude-1000/tasks/out.txt"), "x".repeat(5000)).unwrap();
        std::fs::write(dir.join("build.log"), "y").unwrap();
        let root = root(&data);
        let owned = |n: &str| n == "aaaaaaaa";

        let r = clean(&root, &none, &owned, DAY, SystemTime::now());
        assert_eq!(r, Cleaned::default(), "nothing is a day old yet");
        assert!(dir.join("claude-1000/tasks/out.txt").exists());

        let later = SystemTime::now() + 2 * DAY;
        let r = clean(&root, &none, &owned, DAY, later);
        assert_eq!(r.cleaned, 1);
        assert!(r.freed_bytes > 0);
        assert!(dir.is_dir(), "the agent still has its folder");
        assert!(is_empty_dir(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_with_anything_recent_deep_inside_stays() {
        let data = crate::testutil::scratch("agent-tmp-recent");
        let dir = ensure(&data, "aaaaaaaa").unwrap();
        let build = dir.join("cargo-build");
        std::fs::create_dir_all(build.join("deep")).unwrap();
        std::fs::write(build.join("deep/new.o"), "z").unwrap();
        let now = SystemTime::now();
        let age = |p: &Path| {
            std::fs::File::open(p)
                .unwrap()
                .set_modified(now - 3 * DAY)
                .unwrap()
        };
        age(&build);
        age(&build.join("deep"));
        assert!(!is_stale(&build, DAY, now), "new.o is new");
        age(&build.join("deep/new.o"));
        assert!(is_stale(&build, DAY, now));
    }

    #[test]
    fn a_running_agents_folder_is_never_touched() {
        let data = crate::testutil::scratch("agent-tmp-busy");
        let busy = ensure(&data, "bbbbbbbb").unwrap();
        let idle = ensure(&data, "cccccccc").unwrap();
        std::fs::write(busy.join("socket-dir"), "s").unwrap();
        std::fs::write(idle.join("old"), "o").unwrap();
        let in_use = |n: &str| n == "bbbbbbbb";
        let owned = |_: &str| true;
        let r = clean(
            &root(&data),
            &in_use,
            &owned,
            Duration::ZERO,
            SystemTime::now(),
        );
        assert_eq!(r.skipped_busy, 1);
        assert_eq!(r.cleaned, 1);
        assert!(busy.join("socket-dir").exists());
        assert!(!idle.join("old").exists());
    }

    #[test]
    fn a_folder_no_agent_has_goes_once_empty() {
        let data = crate::testutil::scratch("agent-tmp-orphan");
        let gone = ensure(&data, "dddddddd").unwrap();
        let kept = ensure(&data, "eeeeeeee").unwrap();
        std::fs::write(gone.join("f"), "f").unwrap();
        let owned = |n: &str| n == "eeeeeeee";
        clean(
            &root(&data),
            &none,
            &owned,
            Duration::ZERO,
            SystemTime::now(),
        );
        assert!(!gone.exists());
        assert!(kept.is_dir());
        assert_eq!(remove_folder(&root(&data), "eeeeeeee"), 0);
        assert!(!kept.exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_removed_never_followed() {
        let data = crate::testutil::scratch("agent-tmp-follow");
        let outside = crate::testutil::scratch("agent-tmp-outside");
        std::fs::write(outside.join("precious"), "keep me").unwrap();
        let dir = ensure(&data, "ffffffff").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link-to-outside")).unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("sub/inner-link")).unwrap();
        std::os::unix::fs::symlink(outside.join("precious"), dir.join("file-link")).unwrap();
        let r = clean(
            &root(&data),
            &none,
            &|_| true,
            Duration::ZERO,
            SystemTime::now(),
        );
        assert_eq!(r.cleaned, 1);
        assert!(is_empty_dir(&dir));
        assert_eq!(
            std::fs::read_to_string(outside.join("precious")).unwrap(),
            "keep me"
        );

        // A root (or an agent's folder) that is itself a link is left alone.
        let other = crate::testutil::scratch("agent-tmp-linked-root");
        std::fs::create_dir_all(outside.join("gggggggg")).unwrap();
        std::fs::write(outside.join("gggggggg/x"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, other.join("tmp")).unwrap();
        let r = clean(
            &root(&other),
            &none,
            &|_| false,
            Duration::ZERO,
            SystemTime::now(),
        );
        assert_eq!(r, Cleaned::default());
        assert_eq!(remove_folder(&root(&other), "gggggggg"), 0);
        assert!(outside.join("gggggggg/x").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_agent_folder_is_unlinked_not_emptied() {
        let data = crate::testutil::scratch("agent-tmp-linked-folder");
        let outside = crate::testutil::scratch("agent-tmp-linked-target");
        std::fs::write(outside.join("precious"), "keep me").unwrap();
        std::fs::create_dir_all(root(&data)).unwrap();
        std::os::unix::fs::symlink(&outside, root(&data).join("hhhhhhhh")).unwrap();
        clean(
            &root(&data),
            &none,
            &|_| true,
            Duration::ZERO,
            SystemTime::now(),
        );
        assert!(outside.join("precious").exists());
        assert!(std::fs::symlink_metadata(root(&data).join("hhhhhhhh")).is_err());
        assert_eq!(remove_folder(&root(&data), "hhhhhhhh"), 0);
    }
}
