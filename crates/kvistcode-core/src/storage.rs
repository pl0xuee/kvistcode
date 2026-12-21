//! Disk space: how big agents' worktrees are, the build output in them that a build makes
//! again (and can go), and how full the disk is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Folder names that hold build output or downloaded dependencies. Removed only when git
/// ignores the folder, so nothing the project tracks (and no hand-made file like `.env`,
/// which sits outside these) is ever touched.
pub const BUILD_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "dist-web",
    "build",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    ".angular",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".gradle",
    ".zig-cache",
    "zig-cache",
    "zig-out",
    "coverage",
];

/// Settings → Storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StorageSettings {
    /// Remove build output from the worktrees of agents idle for `clean_after_days`.
    pub auto_clean: bool,
    pub clean_after_days: u32,
    /// Alert when the disk holding Kvistcode's data is nearly full.
    pub low_disk_warning: bool,
}

impl Default for StorageSettings {
    fn default() -> Self {
        StorageSettings {
            auto_clean: true,
            clean_after_days: 7,
            low_disk_warning: true,
        }
    }
}

pub const MIN_CLEAN_AFTER_DAYS: u32 = 1;
pub const MAX_CLEAN_AFTER_DAYS: u32 = 365;

/// Free and total bytes of the disk holding a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
}

const GB: u64 = 1_000_000_000;

impl DiskSpace {
    /// Below 10% free, but never warned about with 10 GB or more left (10% of a big disk is
    /// plenty of room).
    pub fn is_low(&self) -> bool {
        self.free < (self.total / 10).min(10 * GB)
    }

    /// Back to comfortable: well clear of the warning line, so a disk hovering around it
    /// doesn't warn again and again.
    pub fn is_recovered(&self) -> bool {
        self.free >= (self.total / 10).min(10 * GB).saturating_mul(3) / 2
    }
}

/// How much room is left on the disk that holds `path`.
#[cfg(unix)]
pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let block = st.f_frsize as u64;
    Some(DiskSpace {
        // What an ordinary user can still write (root's reserve isn't theirs).
        free: (st.f_bavail as u64).saturating_mul(block),
        total: (st.f_blocks as u64).saturating_mul(block),
    })
}

#[cfg(windows)]
pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut free, mut total, mut _all_free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated; the out pointers are valid u64s.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut _all_free) };
    (ok != 0).then_some(DiskSpace { free, total })
}

/// How much room is left on the disk holding the system's temp folder `temp`, when that isn't
/// the disk holding `data_dir` (watched already). Often a small RAM disk (`/tmp` as tmpfs).
#[cfg(unix)]
pub fn temp_disk_space(temp: &Path, data_dir: &Path) -> Option<DiskSpace> {
    use std::os::unix::fs::MetadataExt;
    let (temp_meta, data_meta) = (
        std::fs::metadata(temp).ok()?,
        std::fs::metadata(data_dir).ok()?,
    );
    if temp_meta.dev() == data_meta.dev() {
        return None;
    }
    disk_space(temp)
}

/// On Windows the temp folder is on the user's own disk, like everything else.
#[cfg(not(unix))]
pub fn temp_disk_space(_temp: &Path, _data_dir: &Path) -> Option<DiskSpace> {
    None
}

/// `path` with symbolic links resolved as far as it exists, the rest appended as it is: a
/// sub-folder that is gone for now (a branch without it) still names the same place.
pub(crate) fn real_path(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = at.canonicalize() {
            return Some(missing.iter().rev().fold(real, |p, part| p.join(part)));
        }
        missing.push(at.file_name()?);
        at = at.parent()?;
    }
}

/// Tells whether a held folder is being used right now (a shell running a command).
type InUse = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// Folders something besides the agents works in (an open terminal, a worktree being
/// made), by real path. Their build output is left alone while they are in use.
#[derive(Default)]
pub(crate) struct Holds {
    next: u64,
    by_id: HashMap<u64, (PathBuf, Option<InUse>)>,
}

pub(crate) type FolderHolds = std::sync::Arc<parking_lot::Mutex<Holds>>;

/// Keeps a folder marked as in use until dropped (see `Core::hold_folder`).
pub struct FolderHold {
    holds: std::sync::Weak<parking_lot::Mutex<Holds>>,
    id: u64,
}

impl FolderHold {
    /// Held all the time, or (with `in_use`) only while that says so.
    pub(crate) fn new(holds: &FolderHolds, path: &Path, in_use: Option<InUse>) -> FolderHold {
        let path = real_path(path).unwrap_or_else(|| path.to_path_buf());
        let mut h = holds.lock();
        h.next += 1;
        let id = h.next;
        h.by_id.insert(id, (path, in_use));
        FolderHold {
            holds: std::sync::Arc::downgrade(holds),
            id,
        }
    }
}

impl Drop for FolderHold {
    fn drop(&mut self) {
        if let Some(holds) = self.holds.upgrade() {
            holds.lock().by_id.remove(&self.id);
        }
    }
}

/// Whether anything holds `folder` or a folder inside it and is using it now.
pub(crate) fn is_held(holds: &FolderHolds, folder: &Path) -> bool {
    let checks: Vec<Option<InUse>> = holds
        .lock()
        .by_id
        .values()
        .filter(|(p, _)| p.starts_with(folder))
        .map(|(_, in_use)| in_use.clone())
        .collect();
    // Asked outside the lock: a check may take locks of its own.
    checks
        .iter()
        .any(|c| c.as_ref().is_none_or(|in_use| in_use()))
}

/// Names that mark a repository (a clone someone may have work in).
const REPOSITORY_MARKS: &[&str] = &[".git", ".hg", ".svn", ".bzr", ".jj"];

/// Bytes a folder takes on disk. Symbolic links are counted as links, never followed.
pub fn dir_size(path: &Path) -> u64 {
    scan(path).0
}

/// Bytes a folder takes on disk, and whether a repository sits anywhere inside it (a
/// package installed from git for editing, `.venv/src/<pkg>`). Links are never followed.
fn scan(path: &Path) -> (u64, bool) {
    let mut total = 0;
    let mut repository = false;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            repository |= REPOSITORY_MARKS.iter().any(|m| entry.file_name() == *m);
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += on_disk(&meta);
            }
        }
    }
    (total, repository)
}

#[cfg(unix)]
fn on_disk(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn on_disk(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// The build folders among git's ignored entries of a worktree (`git ls-files --others
/// --ignored --directory` output, NUL-separated): whole ignored folders named like build
/// output, that are real folders inside `root` (not links to somewhere else).
pub fn build_dirs_from_ignored(root: &Path, listing: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(real_root) = root.canonicalize() else {
        return out;
    };
    for entry in listing.split('\0') {
        // Only whole folders: git ends them with a slash.
        let Some(rel) = entry.strip_suffix('/') else {
            continue;
        };
        let rel_path = Path::new(rel);
        let Some(name) = rel_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !BUILD_DIRS.contains(&name) {
            continue;
        }
        let path = join_parts(root, rel_path);
        if is_own_folder(&real_root, rel_path, &path) {
            out.push(path);
        }
    }
    out
}

/// `base` joined with `rel` part by part: a Windows `\\?\` root doesn't take `/` as a
/// separator.
fn join_parts(base: &Path, rel: &Path) -> PathBuf {
    rel.components().fold(base.to_path_buf(), |p, c| p.join(c))
}

/// Whether `path` (`rel` inside a worktree whose real path is `real_root`) is a real folder
/// there that is ours to empty. Not a link (to a shared cache, or anywhere), not reached
/// through a linked parent (it is somewhere else), and not a repository of its own (a clone
/// inside `build/` may hold work nothing else has).
fn is_own_folder(real_root: &Path, rel: &Path, path: &Path) -> bool {
    let plain = rel.components().next().is_some()
        && rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    plain
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && path.canonicalize().ok() == Some(join_parts(real_root, rel))
        && REPOSITORY_MARKS
            .iter()
            .all(|m| std::fs::symlink_metadata(path.join(m)).is_err())
}

/// Bytes `remove_dirs` would free from `dirs`: a folder with a repository anywhere inside
/// it stays.
pub fn removable_bytes(dirs: &[PathBuf]) -> u64 {
    dirs.iter()
        .map(|d| scan(d))
        .filter(|(_, repository)| !repository)
        .map(|(bytes, _)| bytes)
        .sum()
}

/// Removes `dirs` (build folders of the worktree at `root`), returning the bytes freed. A
/// folder with a repository anywhere inside it is left, and each is checked again right
/// before it goes (a parent swapped for a link meanwhile would point it somewhere else).
/// Folders that can't be removed (in use on Windows, permissions) are left and counted out.
pub fn remove_dirs(root: &Path, dirs: &[PathBuf]) -> u64 {
    let Ok(real_root) = root.canonicalize() else {
        return 0;
    };
    let mut freed = 0;
    for dir in dirs {
        let Ok(rel) = dir.strip_prefix(root) else {
            continue;
        };
        let (size, repository) = scan(dir);
        if repository {
            tracing::info!("left {}: a repository is inside", dir.display());
            continue;
        }
        if !is_own_folder(&real_root, rel, dir) {
            tracing::warn!("left {}: it changed while cleaning", dir.display());
            continue;
        }
        match remove_inside(&real_root, rel, dir) {
            Ok(()) => freed += size,
            Err(e) => {
                tracing::warn!("couldn't remove {}: {e}", dir.display());
                // Partly removed: count what went.
                if dir.exists() {
                    freed += size.saturating_sub(dir_size(dir));
                }
            }
        }
    }
    freed
}

/// Removes the folder `rel` (at `path`) inside the worktree whose real path is `real_root`.
/// On Linux each parent is opened in turn without following links, and the removal goes
/// through the last one opened: a parent swapped for a link even after the check fails it
/// instead of sending it elsewhere. Elsewhere it goes by path, checked just before.
fn remove_inside(real_root: &Path, rel: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    if Path::new("/proc/self/fd").is_dir() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let open = |p: &Path| {
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(p)
        };
        // The open folder itself, whatever its path has become since.
        let at = |dir: &std::fs::File| PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
        let parts: Vec<_> = rel.components().collect();
        let Some((last, parents)) = parts.split_last() else {
            return Err(std::io::Error::other("nothing to remove"));
        };
        let mut dir = open(real_root)?;
        for part in parents {
            dir = open(&at(&dir).join(part))?;
        }
        return std::fs::remove_dir_all(at(&dir).join(last));
    }
    let _ = (real_root, rel);
    std::fs::remove_dir_all(path)
}

/// What one agent's worktree takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStorage {
    pub agent_id: String,
    pub title: String,
    pub project: String,
    pub path: String,
    /// The whole worktree, build output included.
    pub bytes: u64,
    /// Build output that "Clean" would remove.
    pub build_bytes: u64,
    pub archived: bool,
    /// Working right now (its build output is left alone).
    pub busy: bool,
    pub last_activity_at: i64,
}

/// A folder in Kvistcode's worktrees folder that no agent uses any more (an agent removed
/// with "keep the worktree", or a crash).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverWorktree {
    pub path: String,
    pub bytes: u64,
    /// Files changed and not committed (removing it loses them).
    pub has_changes: bool,
}

/// One part of Kvistcode's own data folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataPart {
    pub label: String,
    pub bytes: u64,
}

/// Settings → Storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageReport {
    pub disk: Option<DiskSpace>,
    pub disk_low: bool,
    pub data_dir: String,
    pub data: Vec<DataPart>,
    /// Agents' temp files (also among `data`), which "Clear temp files" removes.
    pub temp_bytes: u64,
    pub agents: Vec<AgentStorage>,
    pub leftovers: Vec<LeftoverWorktree>,
}

/// What a clean-up removed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanResult {
    pub freed_bytes: u64,
    /// Agents whose build output was removed.
    pub cleaned: u32,
    /// Agents left alone because they are working.
    pub skipped_busy: u32,
}

/// The parts of the data folder worth naming (the rest is summed as "Other").
pub fn data_parts(data_dir: &Path) -> Vec<DataPart> {
    const NAMED: &[(&str, &[&str])] = &[
        ("Database", &["armada.db", "armada.db-wal", "armada.db-shm"]),
        ("Tools", &["tools", "runtime", "profiles"]),
        ("Voice models", &["voice"]),
        ("Pictures", &["pictures"]),
        ("Logs", &["logs"]),
        ("Temp files", &[crate::agent_tmp::DIR]),
    ];
    let mut parts = Vec::new();
    let mut named: Vec<&str> = vec!["worktrees"];
    for (label, names) in NAMED {
        let bytes = names
            .iter()
            .map(|n| entry_size(&data_dir.join(n)))
            .sum::<u64>();
        named.extend(names.iter());
        parts.push(DataPart {
            label: (*label).to_string(),
            bytes,
        });
    }
    let other = std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !named.contains(&e.file_name().to_string_lossy().as_ref()))
        .map(|e| entry_size(&e.path()))
        .sum();
    parts.push(DataPart {
        label: "Other".into(),
        bytes: other,
    });
    parts
}

pub(crate) fn entry_size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => dir_size(path),
        Ok(m) => on_disk(&m),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_disk_line() {
        let gb = GB;
        // A big disk: warned under 10 GB, not at 10% (25 GB).
        assert!(!DiskSpace {
            free: 20 * gb,
            total: 250 * gb
        }
        .is_low());
        assert!(DiskSpace {
            free: 8 * gb,
            total: 250 * gb
        }
        .is_low());
        // A small disk: 10%.
        assert!(DiskSpace {
            free: 5 * gb,
            total: 64 * gb
        }
        .is_low());
        assert!(!DiskSpace {
            free: 7 * gb,
            total: 64 * gb
        }
        .is_low());
        // Recovered only well clear of the line.
        assert!(!DiskSpace {
            free: 12 * gb,
            total: 250 * gb
        }
        .is_recovered());
        assert!(DiskSpace {
            free: 16 * gb,
            total: 250 * gb
        }
        .is_recovered());
    }

    #[test]
    fn only_ignored_build_folders_inside_the_worktree() {
        let root = std::env::temp_dir().join(format!("kv-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["target", "apps/web/node_modules", "src", "cache"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("target/x"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("cache"), root.join("dist")).unwrap();
        let listing = [
            "target/",
            "apps/web/node_modules/",
            ".env",
            "src/",
            "dist/",
            "../outside/target/",
            "/abs/target/",
            "missing/build/",
        ]
        .join("\0");
        let found = build_dirs_from_ignored(&root, &listing);
        assert_eq!(
            found,
            vec![root.join("target"), root.join("apps/web/node_modules")]
        );
        let freed = remove_dirs(&root, &found);
        assert!(freed > 0);
        assert!(!root.join("target").exists());
        assert!(root.join("src").exists());
        assert!(root.join("cache").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_build_folder_behind_a_link_or_holding_a_repository() {
        let base = std::env::temp_dir().join(format!("kv-storage-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("wt");
        for d in ["wt/web", "wt/own/build/.git", "outside/node_modules"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("outside/node_modules/x"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("outside"), root.join("linked")).unwrap();
        let listing = ["linked/node_modules/", "own/build/", "web/"].join("\0");
        assert!(build_dirs_from_ignored(&root, &listing).is_empty());
        assert!(base.join("outside/node_modules/x").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn real_path_of_a_folder_that_is_gone_for_now() {
        let root = std::env::temp_dir().join(format!("kv-realpath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("wt")).unwrap();
        let real = root.canonicalize().unwrap();
        assert_eq!(real_path(&root.join("wt")), Some(real.join("wt")));
        // Part by part: Windows' `\\?\` paths don't take `/` as a separator.
        assert_eq!(
            real_path(&root.join("wt").join("apps").join("web")),
            Some(real.join("wt").join("apps").join("web"))
        );
        #[cfg(unix)]
        {
            std::fs::create_dir_all(root.join("elsewhere")).unwrap();
            std::os::unix::fs::symlink(root.join("elsewhere"), root.join("wt/link")).unwrap();
            assert_eq!(
                real_path(&root.join("wt/link/missing")),
                Some(real.join("elsewhere/missing"))
            );
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn disk_space_of_the_temp_dir() {
        let d = disk_space(&std::env::temp_dir()).expect("disk space");
        assert!(d.total > 0 && d.free <= d.total);
    }

    /// git lists an ignored `.venv/` as one entry even with an editable clone deep inside
    /// (`pip install -e git+…` puts it in `.venv/src/<pkg>`): that clone's edits stay.
    #[test]
    fn a_repository_deep_inside_a_build_folder_keeps_it() {
        let root = std::env::temp_dir().join(format!("kv-storage-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            ".venv/src/mypkg/.git",
            "build/_deps/lib-src/.hg",
            "target/debug",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join(".venv/src/mypkg/edited.py"), "mine\n").unwrap();
        std::fs::write(root.join("target/debug/app"), vec![1u8; 8192]).unwrap();
        let found = build_dirs_from_ignored(&root, ".venv/\0build/\0target/\0");
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(
            removable_bytes(&found),
            dir_size(&root.join("target")),
            "only target/ would go"
        );
        assert!(remove_dirs(&root, &found) > 0);
        assert!(!root.join("target").exists());
        assert_eq!(
            std::fs::read_to_string(root.join(".venv/src/mypkg/edited.py")).unwrap(),
            "mine\n"
        );
        assert!(root.join("build/_deps/lib-src/.hg").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A parent folder swapped for a link after the folders were picked (while earlier ones
    /// were being removed) can't point a removal outside the worktree.
    #[cfg(unix)]
    #[test]
    fn a_parent_swapped_for_a_link_before_removal_is_left_alone() {
        let base = std::env::temp_dir().join(format!("kv-storage-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("wt");
        for d in ["wt/apps/build", "thesis/build"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("thesis/build/chapter.pdf"), "work").unwrap();
        let found = build_dirs_from_ignored(&root, "apps/build/\0");
        assert_eq!(found, vec![root.join("apps/build")]);
        std::fs::remove_dir_all(root.join("apps")).unwrap();
        std::os::unix::fs::symlink(base.join("thesis"), root.join("apps")).unwrap();
        assert_eq!(remove_dirs(&root, &found), 0);
        assert!(base.join("thesis/build/chapter.pdf").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Even past the check (a parent swapped for a link right after it), the removal itself
    /// never goes through a link on Linux; a real folder still goes.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_removal_itself_never_follows_a_linked_parent() {
        let base = std::env::temp_dir().join(format!("kv-storage-nofollow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["wt/apps", "wt/web/build/deep", "thesis/build"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("thesis/build/chapter.pdf"), "work").unwrap();
        std::fs::write(base.join("wt/web/build/deep/out.js"), "x").unwrap();
        let root = base.join("wt").canonicalize().unwrap();
        std::fs::remove_dir(root.join("apps")).unwrap();
        std::os::unix::fs::symlink(base.join("thesis"), root.join("apps")).unwrap();
        let rel = Path::new("apps/build");
        assert!(remove_inside(&root, rel, &root.join(rel)).is_err());
        assert!(base.join("thesis/build/chapter.pdf").exists());
        // The last part a link: only the link goes.
        std::fs::remove_file(root.join("apps")).unwrap();
        std::fs::create_dir(root.join("apps")).unwrap();
        std::os::unix::fs::symlink(base.join("thesis/build"), root.join("apps/build")).unwrap();
        let _ = remove_inside(&root, rel, &root.join(rel));
        assert!(base.join("thesis/build/chapter.pdf").exists());
        let rel = Path::new("web/build");
        remove_inside(&root, rel, &root.join(rel)).unwrap();
        assert!(!root.join("web/build").exists());
        assert!(root.join("web").is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A hold with a check counts only while the check says the folder is in use.
    #[test]
    fn a_hold_counts_while_its_folder_is_in_use() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = std::env::temp_dir().join(format!("kv-storage-hold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("wt/src")).unwrap();
        let wt = root.join("wt").canonicalize().unwrap();
        let holds = FolderHolds::default();
        let running = std::sync::Arc::new(AtomicBool::new(false));
        let r = running.clone();
        let shell = FolderHold::new(
            &holds,
            &root.join("wt/src"),
            Some(std::sync::Arc::new(move || r.load(Ordering::SeqCst))),
        );
        assert!(!is_held(&holds, &wt), "a shell at its prompt");
        running.store(true, Ordering::SeqCst);
        assert!(is_held(&holds, &wt), "a command running in it");
        let always = FolderHold::new(&holds, &root.join("wt"), None);
        drop(shell);
        assert!(is_held(&holds, &wt));
        drop(always);
        assert!(!is_held(&holds, &wt));
        assert!(holds.lock().by_id.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
