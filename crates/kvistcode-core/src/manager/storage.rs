//! Disk space (Settings → Storage): what agents' worktrees take, removing their build output
//! (automatically once an agent has been idle a while, on archive, or on request), leftover
//! worktree folders, agents' temp files, and the low-disk alert.

use std::sync::atomic::Ordering;

use super::*;
use crate::storage::{self, AgentStorage, CleanResult, DiskSpace, LeftoverWorktree, StorageReport};

/// How often the disk is checked for room, and idle agents for build output to remove.
const DISK_TICK: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// Automatic clean-ups run at most this often (and the first a while after startup, so a
/// launch isn't slowed down by it).
const CLEAN_EVERY_MS: i64 = 6 * 60 * 60 * 1000;
const FIRST_CLEAN_AFTER_MS: i64 = 10 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// One worktree folder and the agents in it.
struct WorktreeUse {
    /// Its real path, directly inside the worktrees folder.
    folder: PathBuf,
    /// The same folder as Kvistcode names it (no `\\?\` prefix on Windows), for git.
    dir: PathBuf,
    /// The most recently active agent in it, which names the folder.
    agent: Agent,
    /// Every agent in it.
    ids: Vec<String>,
    /// One of them (or a terminal open in it) may be using its build output right now.
    busy: bool,
    /// Every one of them is archived.
    archived: bool,
}

impl Core {
    /// The folder Kvistcode makes agents' worktrees in.
    fn worktrees_root(&self) -> PathBuf {
        self.inner.data_dir.join("worktrees")
    }

    /// The worktree folder (directly inside the worktrees folder) that `cwd` is in; None for
    /// any other place, such as the user's own project folder.
    fn worktree_folder(&self, cwd: &Path) -> Option<PathBuf> {
        let root = self.worktrees_root().canonicalize().ok()?;
        let real = storage::real_path(cwd)?;
        let first = real.strip_prefix(&root).ok()?.components().next()?;
        Some(root.join(first))
    }

    /// Marks `folder` as in use (a script running in it, a worktree being made) until the
    /// hold is dropped: its build output isn't removed meanwhile, and it is no leftover.
    pub fn hold_folder(&self, folder: &Path) -> storage::FolderHold {
        storage::FolderHold::new(&self.inner.folder_holds, folder, None)
    }

    /// Like `hold_folder`, but in use only while `in_use` says so (a shell is in use while
    /// it runs a command, not while it waits at its prompt). Asked whenever it matters.
    pub fn hold_folder_while(
        &self,
        folder: &Path,
        in_use: impl Fn() -> bool + Send + Sync + 'static,
    ) -> storage::FolderHold {
        storage::FolderHold::new(
            &self.inner.folder_holds,
            folder,
            Some(std::sync::Arc::new(in_use)),
        )
    }

    /// Something may be using the worktree's build output right now: a turn, a running
    /// worktree setup (`npm install`), or commands the agent left running (a dev server).
    fn uses_build_output(&self, agent: &Agent) -> bool {
        agent.status.is_busy()
            || agent.worktree_setup.is_some()
            || self.ctx(&agent.id).is_turn_active()
            || self.has_background_work(agent)
    }

    /// Commands, helpers or monitors the agent's current process started that may still
    /// run. Unlike `background_tasks` (what the agent list shows), an archived agent's count
    /// too (archiving doesn't stop them), and so do ones started long ago (a dev server runs
    /// for days, however much the agent did since). When the timeline can't be read, it may
    /// have some.
    fn has_background_work(&self, agent: &Agent) -> bool {
        let ctx = self.inner.ctxs.lock().get(&agent.id).cloned();
        let since = ctx.map_or(0, |c| c.up_since());
        if !agent.running || since == 0 {
            return false;
        }
        self.flush_ctx(&agent.id);
        let Ok(items) = self.inner.db.tool_calls_since_containing(
            &agent.id,
            since,
            crate::background::TASK_CALL_MARKS,
        ) else {
            return true;
        };
        let now = now_ms();
        let launches = crate::background::launches_of_any_age(&items, since, now);
        if launches.is_empty() {
            return false;
        }
        match self.workflow_roots(&agent.id) {
            Ok(roots) => crate::background::running(&launches, &roots, now).total() > 0,
            Err(_) => true,
        }
    }

    /// Every worktree folder agents use, with the agents in it. A folder can have several:
    /// an agent handed off to another provider shares its worktree with the new agent, which
    /// has no worktree of its own.
    fn worktree_uses(&self) -> Vec<WorktreeUse> {
        let mut by_folder: HashMap<PathBuf, WorktreeUse> = HashMap::new();
        for a in self.agents().unwrap_or_default() {
            let Some(folder) = self.worktree_folder(Path::new(&a.cwd)) else {
                continue;
            };
            let busy = self.uses_build_output(&a);
            match by_folder.entry(folder) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let w = e.get_mut();
                    w.busy |= busy;
                    w.archived &= a.archived;
                    w.ids.push(a.id.clone());
                    // The most recently active one names the folder.
                    if a.last_activity_at > w.agent.last_activity_at {
                        w.agent = a;
                    }
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    let folder = e.key().clone();
                    let dir = self
                        .worktrees_root()
                        .join(folder.file_name().unwrap_or_default());
                    e.insert(WorktreeUse {
                        folder,
                        dir,
                        ids: vec![a.id.clone()],
                        busy,
                        archived: a.archived,
                        agent: a,
                    });
                }
            }
        }
        let mut list: Vec<_> = by_folder
            .into_values()
            .map(|mut w| {
                w.busy |= storage::is_held(&self.inner.folder_holds, &w.folder);
                w
            })
            .collect();
        list.sort_by(|a, b| a.folder.cmp(&b.folder));
        list
    }

    /// Whether any agent in `folder` (or a terminal open in it) may be using its build
    /// output now. Asked again right before removing anything.
    fn folder_in_use(&self, folder: &Path) -> bool {
        storage::is_held(&self.inner.folder_holds, folder)
            || self.agents().unwrap_or_default().iter().any(|a| {
                self.worktree_folder(Path::new(&a.cwd)).as_deref() == Some(folder)
                    && self.uses_build_output(a)
            })
    }

    /// Settings → Storage: the disk, Kvistcode's data, each agent's worktree and leftovers.
    pub async fn storage_report(&self) -> Result<StorageReport> {
        let data_dir = self.inner.data_dir.clone();
        let mut agents = Vec::new();
        let mut known = Vec::new();
        for w in self.worktree_uses() {
            known.push(w.folder.clone());
            if !w.folder.is_dir() {
                continue;
            }
            let folder = w.dir.clone();
            let builds = match git::ignored_folders(&folder).await {
                Ok(listing) => storage::build_dirs_from_ignored(&folder, &listing),
                Err(_) => Vec::new(),
            };
            let (bytes, build_bytes) = tokio::task::spawn_blocking(move || {
                let build = storage::removable_bytes(&builds);
                (storage::dir_size(&folder), build)
            })
            .await
            .unwrap_or_default();
            let agent = &w.agent;
            agents.push(AgentStorage {
                agent_id: agent.id.clone(),
                title: agent.title.clone(),
                project: super::budgets::basename(&agent.project_path),
                path: agent.cwd.clone(),
                bytes,
                build_bytes,
                archived: w.archived,
                busy: w.busy,
                last_activity_at: agent.last_activity_at,
            });
        }
        agents.sort_by_key(|a| std::cmp::Reverse(a.bytes));
        let mut leftovers = Vec::new();
        for path in self.leftover_folders(&known) {
            // Without a `.git` of its own, git would answer for a repository further up
            // (a dotfiles one in the home folder): nothing tells what in it is unsaved.
            let has_changes = std::fs::symlink_metadata(path.join(".git")).is_err()
                || git::has_uncommitted_changes(&path).await;
            let p = path.clone();
            let bytes = tokio::task::spawn_blocking(move || storage::dir_size(&p))
                .await
                .unwrap_or_default();
            leftovers.push(LeftoverWorktree {
                path: path.to_string_lossy().into_owned(),
                bytes,
                has_changes,
            });
        }
        let dir = data_dir.clone();
        let (disk, data, temp_bytes) = tokio::task::spawn_blocking(move || {
            (
                storage::disk_space(&dir),
                storage::data_parts(&dir),
                storage::entry_size(&crate::agent_tmp::root(&dir)),
            )
        })
        .await
        .unwrap_or((None, Vec::new(), 0));
        Ok(StorageReport {
            disk,
            disk_low: disk.is_some_and(|d| d.is_low()),
            data_dir: data_dir.to_string_lossy().into_owned(),
            data,
            temp_bytes,
            agents,
            leftovers,
        })
    }

    /// Folders in the worktrees folder no agent uses (`known` are the worktree folders
    /// agents are in, real paths), and that aren't being made for a new agent right now.
    fn leftover_folders(&self, known: &[PathBuf]) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(self.worktrees_root()) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|p| {
                let real = p.canonicalize().unwrap_or_else(|_| p.clone());
                !known.iter().any(|k| k.starts_with(&real))
                    && !storage::is_held(&self.inner.folder_holds, &real)
            })
            .collect();
        out.sort();
        out
    }

    /// Removes the build output from the worktrees of `agent_ids` (all agents' when None).
    /// Worktrees in use are skipped.
    pub async fn clean_build_files(&self, agent_ids: Option<Vec<String>>) -> Result<CleanResult> {
        Ok(self
            .clean_where(|w| {
                agent_ids
                    .as_ref()
                    .is_none_or(|ids| w.ids.iter().any(|id| ids.contains(id)))
            })
            .await)
    }

    /// Removes the build output from the worktrees `wanted` picks, skipping those in use.
    async fn clean_where(&self, wanted: impl Fn(&WorktreeUse) -> bool) -> CleanResult {
        let mut result = CleanResult::default();
        for w in self.worktree_uses() {
            if !wanted(&w) {
                continue;
            }
            if w.busy {
                result.skipped_busy += 1;
                continue;
            }
            match self.clean_worktree(&w).await {
                Some(freed) if freed > 0 => {
                    result.cleaned += 1;
                    result.freed_bytes += freed;
                }
                Some(_) => {}
                None => result.skipped_busy += 1,
            }
        }
        result
    }

    /// Removes one worktree's build output. Bytes freed; None when it turned out to be in
    /// use (a turn started meanwhile).
    async fn clean_worktree(&self, w: &WorktreeUse) -> Option<u64> {
        let folder = &w.dir;
        if !folder.is_dir() {
            return Some(0);
        }
        let listing = match git::ignored_folders(folder).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("build files of {}: {e:#}", folder.display());
                return Some(0);
            }
        };
        let dirs = storage::build_dirs_from_ignored(folder, &listing);
        if dirs.is_empty() {
            return Some(0);
        }
        if self.folder_in_use(&w.folder) {
            return None;
        }
        let root = folder.clone();
        let freed = tokio::task::spawn_blocking(move || storage::remove_dirs(&root, &dirs))
            .await
            .unwrap_or_default();
        if freed > 0 {
            tracing::info!(
                "removed {} MB of build files from {}",
                freed / 1_000_000,
                folder.display()
            );
        }
        Some(freed)
    }

    /// Deletes a leftover worktree folder (one no agent uses). Its branch stays in the
    /// repository, so committed work isn't lost. Bytes freed.
    pub async fn remove_leftover_worktree(&self, path: &str) -> Result<u64> {
        let path = PathBuf::from(path);
        let root = self.worktrees_root().canonicalize()?;
        let real = path
            .canonicalize()
            .map_err(|_| anyhow!("That folder is already gone."))?;
        // Only a folder directly inside Kvistcode's worktrees folder.
        if real.parent() != Some(root.as_path()) {
            bail!("Only folders in Kvistcode's worktrees folder can be removed here.");
        }
        // An agent whose own folder is missing for now (a sub-folder a branch lacks) still
        // uses the worktree it is in.
        let known: Vec<PathBuf> = self
            .agents()?
            .iter()
            .filter_map(|a| storage::real_path(Path::new(&a.cwd)))
            .collect();
        if known.iter().any(|k| k.starts_with(&real))
            || storage::is_held(&self.inner.folder_holds, &real)
        {
            bail!("An agent still uses this folder. Delete the agent instead.");
        }
        let size = {
            let p = real.clone();
            tokio::task::spawn_blocking(move || storage::dir_size(&p))
                .await
                .unwrap_or_default()
        };
        if real.join(".git").is_dir() {
            bail!("This folder is a repository of its own, not a worktree; remove it by hand.");
        }
        // Only a linked worktree's own `.git` file counts: a plain folder must not be taken
        // for part of some repository further up.
        let linked = if real.join(".git").is_file() {
            git::main_checkout(&real).await
        } else {
            None
        };
        match linked {
            // A worktree git knows: let git remove it (and forget it). The branch stays.
            Some(project) => {
                git::remove_worktree(&self.inner.data_dir, &project, &real, None, true).await?
            }
            // Not a working checkout any more (its repository moved or was deleted).
            None => {
                let p = real.clone();
                tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&p))
                    .await
                    .map_err(|e| anyhow!("{e}"))??;
            }
        }
        Ok(size)
    }

    /// Whether an agent, or a side question or review of it, may be using its temp folder.
    fn uses_temp_folder(&self, agent: &Agent) -> bool {
        agent.running
            || agent.status.is_busy()
            || self.live_driver(&agent.id).is_some()
            || self
                .inner
                .start_locks
                .lock()
                .get(&agent.id)
                .is_some_and(|l| l.try_lock().is_err())
            || self
                .inner
                .side_chats
                .lock()
                .get(&agent.id)
                .is_some_and(|m| !m.is_empty())
            || self.inner.running_reviews.lock().contains(&agent.id)
    }

    /// Cleans the agents' temp folders (`agent_tmp`): what nothing has changed for
    /// `stale_after` (everything for zero) in the folders of agents that aren't running, and
    /// the folders of agents that are gone. Whether an agent runs is asked right before its
    /// folder is cleaned.
    async fn clean_temp(&self, stale_after: std::time::Duration) -> CleanResult {
        let root = crate::agent_tmp::root(&self.inner.data_dir);
        let core = self.clone();
        let cleaned = tokio::task::spawn_blocking(move || {
            let agents_named = |name: &str| -> Vec<Agent> {
                core.agents()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|a| crate::agent_tmp::folder_name(&a.id) == name)
                    .collect()
            };
            let in_use = |name: &str| agents_named(name).iter().any(|a| core.uses_temp_folder(a));
            let owned = |name: &str| !agents_named(name).is_empty();
            crate::agent_tmp::clean(
                &root,
                &in_use,
                &owned,
                stale_after,
                std::time::SystemTime::now(),
            )
        })
        .await
        .unwrap_or_default();
        if cleaned.freed_bytes > 0 {
            tracing::info!(
                "removed {} MB of agents' temp files",
                cleaned.freed_bytes / 1_000_000
            );
        }
        CleanResult {
            freed_bytes: cleaned.freed_bytes,
            cleaned: cleaned.cleaned,
            skipped_busy: cleaned.skipped_busy,
        }
    }

    /// Settings → Storage: removes the temp files of every agent that isn't running.
    pub async fn clear_temp_files(&self) -> Result<CleanResult> {
        Ok(self.clean_temp(std::time::Duration::ZERO).await)
    }

    /// Removes an agent's temp folder once it is deleted or archived, unless it (or another
    /// agent whose folder has the same name) still uses it. Runs in the background.
    pub(crate) fn remove_temp_folder(&self, agent_id: &str) {
        let name = crate::agent_tmp::folder_name(agent_id);
        let id = agent_id.to_string();
        let weak = self.weak();
        tokio::task::spawn_blocking(move || {
            let Some(core) = weak.upgrade() else {
                return;
            };
            let shared = core.agents().unwrap_or_default().iter().any(|a| {
                crate::agent_tmp::folder_name(&a.id) == name
                    && (a.id != id || core.uses_temp_folder(a))
            });
            if !shared {
                crate::agent_tmp::remove_folder(
                    &crate::agent_tmp::root(&core.inner.data_dir),
                    &name,
                );
            }
        });
    }

    /// Archiving an agent removes its worktree's build output (when automatic clean-up is
    /// on). Runs in the background.
    pub(crate) fn clean_on_archive(&self, agent_id: &str) {
        if !self.inner.settings.lock().storage.auto_clean {
            return;
        }
        let weak = self.weak();
        let id = agent_id.to_string();
        tokio::spawn(async move {
            if let Some(core) = weak.upgrade() {
                // Only once every agent in the worktree is archived (after a hand-off the
                // other one may still work there).
                core.clean_where(|w| w.archived && w.ids.contains(&id))
                    .await;
            }
        });
    }

    /// Every few minutes: warns once when the disk is nearly full (or the disk holding the
    /// system's temp folder); at startup and now and then, removes old temp files of agents
    /// that aren't running, and build output from agents idle longer than the setting.
    pub(super) fn spawn_storage_watch(&self) {
        let weak = self.weak();
        let started = now_ms();
        tokio::spawn(async move {
            if let Some(core) = weak.upgrade() {
                core.clean_temp(crate::agent_tmp::STALE_AFTER).await;
            }
            let mut last_clean = started - CLEAN_EVERY_MS + FIRST_CLEAN_AFTER_MS;
            loop {
                tokio::time::sleep(DISK_TICK).await;
                let Some(core) = weak.upgrade() else {
                    break;
                };
                if core.is_shutting_down() {
                    break;
                }
                let settings = core.inner.settings.lock().storage.clone();
                if now_ms() - last_clean >= CLEAN_EVERY_MS {
                    last_clean = now_ms();
                    core.clean_temp(crate::agent_tmp::STALE_AFTER).await;
                    if settings.auto_clean {
                        core.clean_idle(settings.clean_after_days).await;
                    }
                }
                let dir = core.inner.data_dir.clone();
                let temp = std::env::temp_dir();
                let (disk, temp_disk) = tokio::task::spawn_blocking(move || {
                    (
                        storage::disk_space(&dir),
                        storage::temp_disk_space(&temp, &dir),
                    )
                })
                .await
                .unwrap_or_default();
                if let Some(disk) = disk {
                    core.check_disk(disk, settings.low_disk_warning);
                }
                if let Some(disk) = temp_disk {
                    core.check_temp_disk(disk, &std::env::temp_dir(), settings.low_disk_warning);
                }
            }
        });
    }

    /// Removes build output from agents idle at least `days`.
    pub(crate) async fn clean_idle(&self, days: u32) -> CleanResult {
        let cutoff = now_ms() - i64::from(days.max(storage::MIN_CLEAN_AFTER_DAYS)) * DAY_MS;
        // The folder's most recently active agent counts: idle means all of them are.
        self.clean_where(|w| w.agent.last_activity_at <= cutoff)
            .await
    }

    /// One look at the disk: a `DiskLow` event the first time it is nearly full, and again
    /// only after it had room again.
    pub(crate) fn check_disk(&self, disk: DiskSpace, warn: bool) {
        if warn_once(&self.inner.disk_warned, disk, warn) {
            self.emit(KvistcodeEvent::DiskLow {
                free_bytes: disk.free,
                total_bytes: disk.total,
                temp_dir: None,
            });
        }
    }

    /// `check_disk` for the disk holding the system's temp folder `temp` (programs that keep
    /// temp files there fail once it is full).
    pub(crate) fn check_temp_disk(&self, disk: DiskSpace, temp: &Path, warn: bool) {
        if warn_once(&self.inner.temp_disk_warned, disk, warn) {
            self.emit(KvistcodeEvent::DiskLow {
                free_bytes: disk.free,
                total_bytes: disk.total,
                temp_dir: Some(temp.to_string_lossy().into_owned()),
            });
        }
    }
}

/// Whether to warn now: the first time `disk` is nearly full since it last had room.
fn warn_once(warned: &std::sync::atomic::AtomicBool, disk: DiskSpace, warn: bool) -> bool {
    if disk.is_recovered() {
        warned.store(false, Ordering::SeqCst);
        return false;
    }
    warn && disk.is_low() && !warned.swap(true, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::Arc;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<KvistcodeEvent>>);
    impl crate::EventSink for Recorder {
        fn emit(&self, e: KvistcodeEvent) {
            self.0.lock().push(e);
        }
    }

    const GB: u64 = 1_000_000_000;

    fn warnings(r: &Recorder) -> usize {
        r.0.lock()
            .iter()
            .filter(|e| matches!(e, KvistcodeEvent::DiskLow { .. }))
            .count()
    }

    /// One warning per low-disk episode; a new one only after the disk has recovered.
    #[test]
    fn the_low_disk_warning_comes_once_per_episode() {
        let root = crate::testutil::scratch("disk-warn");
        let rec = Arc::new(Recorder::default());
        let core = Core::open(root.join("data"), rec.clone()).unwrap();
        let low = DiskSpace {
            free: 3 * GB,
            total: 200 * GB,
        };
        let a_bit_better = DiskSpace {
            free: 12 * GB,
            total: 200 * GB,
        };
        let fine = DiskSpace {
            free: 80 * GB,
            total: 200 * GB,
        };
        core.check_disk(low, false);
        assert_eq!(warnings(&rec), 0, "switched off");
        core.check_disk(low, true);
        core.check_disk(low, true);
        assert_eq!(warnings(&rec), 1);
        core.check_disk(a_bit_better, true);
        core.check_disk(low, true);
        assert_eq!(warnings(&rec), 1, "not recovered yet");
        core.check_disk(fine, true);
        core.check_disk(low, true);
        assert_eq!(warnings(&rec), 2);
    }

    /// The disk holding the temp folder warns on its own, naming the folder.
    #[test]
    fn the_temp_folder_warns_apart_from_the_data_disk() {
        let root = crate::testutil::scratch("disk-warn-temp");
        let rec = Arc::new(Recorder::default());
        let core = Core::open(root.join("data"), rec.clone()).unwrap();
        let low = DiskSpace {
            free: 300_000_000,
            total: 8 * GB,
        };
        core.check_disk(low, true);
        core.check_temp_disk(low, Path::new("/tmp"), true);
        core.check_temp_disk(low, Path::new("/tmp"), true);
        let temp: Vec<Option<String>> = rec
            .0
            .lock()
            .iter()
            .filter_map(|e| match e {
                KvistcodeEvent::DiskLow { temp_dir, .. } => Some(temp_dir.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(temp, [None, Some("/tmp".to_string())]);
    }
}
