//! Disk space (Settings → Storage): what agents' worktrees take, removing their build output
//! (automatically once an agent has been idle a while, on archive, or on request), leftover
//! worktree folders, and the low-disk alert.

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

impl Core {
    /// The folder Kvistcode makes agents' worktrees in.
    fn worktrees_root(&self) -> PathBuf {
        self.inner.data_dir.join("worktrees")
    }

    /// Whether `cwd` is one of Kvistcode's own worktrees (never the user's project folder).
    fn is_managed_worktree(&self, cwd: &Path) -> bool {
        let (Ok(real), Ok(root)) = (cwd.canonicalize(), self.worktrees_root().canonicalize())
        else {
            return false;
        };
        real != root && real.starts_with(&root)
    }

    /// Something may be using the worktree's build output right now: a turn, a running
    /// worktree setup (`npm install`), or commands the agent left running (a dev server).
    fn uses_build_output(&self, agent: &Agent) -> bool {
        agent.status.is_busy()
            || agent.worktree_setup.is_some()
            || self.ctx(&agent.id).is_turn_active()
            || self
                .background_tasks(&agent.id)
                .is_ok_and(|t| t.total() > 0)
    }

    /// Agents with a Kvistcode worktree, one per folder (a folder shared by several agents
    /// counts as in use when any of them is).
    fn worktree_agents(&self) -> Vec<(Agent, bool)> {
        let agents = self.agents().unwrap_or_default();
        let mut by_cwd: HashMap<String, (Agent, bool)> = HashMap::new();
        for a in agents {
            if !a.worktree || !self.is_managed_worktree(Path::new(&a.cwd)) {
                continue;
            }
            let busy = self.uses_build_output(&a);
            by_cwd
                .entry(a.cwd.clone())
                .and_modify(|(kept, b)| {
                    *b |= busy;
                    // The most recently active one names the folder.
                    if a.last_activity_at > kept.last_activity_at {
                        *kept = a.clone();
                    }
                })
                .or_insert((a, busy));
        }
        let mut list: Vec<_> = by_cwd.into_values().collect();
        list.sort_by(|a, b| a.0.cwd.cmp(&b.0.cwd));
        list
    }

    /// Settings → Storage: the disk, Kvistcode's data, each agent's worktree and leftovers.
    pub async fn storage_report(&self) -> Result<StorageReport> {
        let data_dir = self.inner.data_dir.clone();
        let mut agents = Vec::new();
        let mut known = Vec::new();
        for (agent, busy) in self.worktree_agents() {
            let cwd = PathBuf::from(&agent.cwd);
            known.push(cwd.canonicalize().unwrap_or_else(|_| cwd.clone()));
            let builds = match git::ignored_folders(&cwd).await {
                Ok(listing) => storage::build_dirs_from_ignored(&cwd, &listing),
                Err(_) => Vec::new(),
            };
            let (bytes, build_bytes) = tokio::task::spawn_blocking(move || {
                let build: u64 = builds.iter().map(|d| storage::dir_size(d)).sum();
                (storage::dir_size(&cwd), build)
            })
            .await
            .unwrap_or_default();
            agents.push(AgentStorage {
                agent_id: agent.id.clone(),
                title: agent.title.clone(),
                project: super::budgets::basename(&agent.project_path),
                path: agent.cwd.clone(),
                bytes,
                build_bytes,
                archived: agent.archived,
                busy,
                last_activity_at: agent.last_activity_at,
            });
        }
        agents.sort_by_key(|a| std::cmp::Reverse(a.bytes));
        let mut leftovers = Vec::new();
        for path in self.leftover_folders(&known) {
            let has_changes = git::has_uncommitted_changes(&path).await;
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
        let (disk, data) = tokio::task::spawn_blocking(move || {
            (storage::disk_space(&dir), storage::data_parts(&dir))
        })
        .await
        .unwrap_or((None, Vec::new()));
        Ok(StorageReport {
            disk,
            disk_low: disk.is_some_and(|d| d.is_low()),
            data_dir: data_dir.to_string_lossy().into_owned(),
            data,
            agents,
            leftovers,
        })
    }

    /// Folders in the worktrees folder no agent uses (`known` are agents' real paths).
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
                // An agent whose worktree is a folder inside this one (a sub-project) uses it.
                !known.iter().any(|k| k.starts_with(&real))
            })
            .collect();
        out.sort();
        out
    }

    /// Removes the build output from the worktrees of `agent_ids` (all agents' when None).
    /// Agents that are working are skipped.
    pub async fn clean_build_files(&self, agent_ids: Option<Vec<String>>) -> Result<CleanResult> {
        let wanted = |a: &Agent| agent_ids.as_ref().is_none_or(|ids| ids.contains(&a.id));
        let mut result = CleanResult::default();
        for (agent, busy) in self.worktree_agents() {
            if !wanted(&agent) {
                continue;
            }
            if busy {
                result.skipped_busy += 1;
                continue;
            }
            let freed = self.clean_worktree(&agent).await;
            if freed > 0 {
                result.cleaned += 1;
                result.freed_bytes += freed;
            }
        }
        Ok(result)
    }

    /// Removes one worktree's build output. Bytes freed.
    async fn clean_worktree(&self, agent: &Agent) -> u64 {
        let cwd = PathBuf::from(&agent.cwd);
        if !self.is_managed_worktree(&cwd) {
            return 0;
        }
        let listing = match git::ignored_folders(&cwd).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("build files of {}: {e:#}", agent.cwd);
                return 0;
            }
        };
        let dirs = storage::build_dirs_from_ignored(&cwd, &listing);
        if dirs.is_empty() {
            return 0;
        }
        let freed = tokio::task::spawn_blocking(move || storage::remove_dirs(&dirs))
            .await
            .unwrap_or_default();
        if freed > 0 {
            tracing::info!(
                "removed {} MB of build files from {}",
                freed / 1_000_000,
                agent.cwd
            );
        }
        freed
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
        let known: Vec<PathBuf> = self
            .agents()?
            .iter()
            .filter_map(|a| Path::new(&a.cwd).canonicalize().ok())
            .collect();
        if known.iter().any(|k| k.starts_with(&real)) {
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
                let _ = core.clean_build_files(Some(vec![id])).await;
            }
        });
    }

    /// Every few minutes: warns once when the disk is nearly full; now and then, removes
    /// build output from agents idle longer than the setting.
    pub(super) fn spawn_storage_watch(&self) {
        let weak = self.weak();
        let started = now_ms();
        tokio::spawn(async move {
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
                    if settings.auto_clean {
                        core.clean_idle(settings.clean_after_days).await;
                    }
                }
                let dir = core.inner.data_dir.clone();
                let disk = tokio::task::spawn_blocking(move || storage::disk_space(&dir))
                    .await
                    .ok()
                    .flatten();
                if let Some(disk) = disk {
                    core.check_disk(disk, settings.low_disk_warning);
                }
            }
        });
    }

    /// Removes build output from agents idle at least `days`.
    pub(crate) async fn clean_idle(&self, days: u32) -> CleanResult {
        let cutoff = now_ms() - i64::from(days.max(storage::MIN_CLEAN_AFTER_DAYS)) * DAY_MS;
        let ids: Vec<String> = self
            .worktree_agents()
            .into_iter()
            .filter(|(a, busy)| !busy && a.last_activity_at <= cutoff)
            .map(|(a, _)| a.id)
            .collect();
        if ids.is_empty() {
            return CleanResult::default();
        }
        self.clean_build_files(Some(ids)).await.unwrap_or_default()
    }

    /// One look at the disk: a `DiskLow` event the first time it is nearly full, and again
    /// only after it had room again.
    pub(crate) fn check_disk(&self, disk: DiskSpace, warn: bool) {
        if disk.is_recovered() {
            self.inner.disk_warned.store(false, Ordering::SeqCst);
            return;
        }
        if !warn || !disk.is_low() || self.inner.disk_warned.swap(true, Ordering::SeqCst) {
            return;
        }
        self.emit(KvistcodeEvent::DiskLow {
            free_bytes: disk.free,
            total_bytes: disk.total,
        });
    }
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
}
