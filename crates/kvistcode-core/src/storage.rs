//! Disk space: how big agents' worktrees are, the build output in them that a build makes
//! again (and can go), and how full the disk is.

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

/// Bytes a folder takes on disk. Symbolic links are counted as links, never followed.
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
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
    total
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
    for entry in listing.split('\0') {
        // Only whole folders: git ends them with a slash.
        let Some(rel) = entry.strip_suffix('/') else {
            continue;
        };
        let rel_path = Path::new(rel);
        if rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let Some(name) = rel_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !BUILD_DIRS.contains(&name) {
            continue;
        }
        let path = root.join(rel_path);
        // A link (to a shared cache, or anywhere) is not ours to empty.
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => out.push(path),
            _ => {}
        }
    }
    out
}

/// Removes `dirs`, returning the bytes freed. Folders that can't be removed (in use on
/// Windows, permissions) are left and counted out.
pub fn remove_dirs(dirs: &[PathBuf]) -> u64 {
    let mut freed = 0;
    for dir in dirs {
        let size = dir_size(dir);
        match std::fs::remove_dir_all(dir) {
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

fn entry_size(path: &Path) -> u64 {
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
        let freed = remove_dirs(&found);
        assert!(freed > 0);
        assert!(!root.join("target").exists());
        assert!(root.join("src").exists());
        assert!(root.join("cache").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn disk_space_of_the_temp_dir() {
        let d = disk_space(&std::env::temp_dir()).expect("disk space");
        assert!(d.total > 0 && d.free <= d.total);
    }
}
