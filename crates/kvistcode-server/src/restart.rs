//! What the server remembers across a restart, in small files in its data folder:
//!
//! - `server-run.json`: this run's version and start, and how it ended, so the next start can
//!   say why it happened ("Update from 1.1.4").
//! - `resume-after-update.json`: the agents a restart for an update cut off. The next start
//!   resumes exactly those, whatever `auto_resume` says, and then deletes the file. A start
//!   that keeps crashing gives up on it after [`RESUME_TRIES`].
//! - `update-pending.json` (Unix): an update installed but not yet proven. Each start counts
//!   one; once the new version has served for [`PROVEN_AFTER`] (or stopped cleanly) the file
//!   goes. A version that fails to start [`FAILED_STARTS`] times is rolled back.
//! - `update-skip` (Unix): a version that was rolled back, so it isn't installed again by
//!   itself.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tracing::warn;

use crate::VERSION;

/// How long a new version must serve before its update counts as good.
#[cfg(unix)]
pub const PROVEN_AFTER: Duration = Duration::from_secs(60);
/// Starts a resume marker gets before it is dropped (a start that crashes each time).
const RESUME_TRIES: u32 = 2;
/// Starts a new version may fail before the server goes back to the previous one.
#[cfg(unix)]
const FAILED_STARTS: u32 = 2;

/// How a run ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum Stop {
    /// Stopped by the user or the service manager.
    Stopped,
    /// Restarted into an update.
    Update,
    /// Went back to the previous version because `failed` didn't start.
    Rollback { failed: String },
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
struct RunRecord {
    #[serde(default)]
    version: String,
    #[serde(default)]
    started_at: i64,
    /// `None` while running, or after a crash or kill.
    #[serde(default)]
    stop: Option<Stop>,
}

/// This start, as [`begin`] found it.
pub struct Start {
    pub started_at: i64,
    /// Why the server started, in words.
    pub last_restart: String,
    /// The version that failed to start, when this start is the rollback from it.
    pub rolled_back_from: Option<String>,
}

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

fn read<T: DeserializeOwned>(file: &Path) -> Option<T> {
    let text = std::fs::read_to_string(file).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            warn!("ignoring {}: {e}", file.display());
            None
        }
    }
}

/// Written whole or not at all (a crash mid-write leaves the old file).
fn write<T: Serialize>(file: &Path, value: &T) {
    let tmp = file.with_extension("tmp");
    let result = serde_json::to_vec(value)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, file));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        warn!("couldn't write {}: {e}", file.display());
    }
}

fn remove(file: &Path) {
    match std::fs::remove_file(file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => warn!("couldn't remove {}: {e}", file.display()),
    }
}

const RUN_FILE: &str = "server-run.json";

/// Reads how the last run ended and records this one as running.
pub fn begin(dir: &Path) -> Start {
    let file = path(dir, RUN_FILE);
    let last: Option<RunRecord> = read(&file);
    let started_at = kvistcode_core::now_ms();
    write(
        &file,
        &RunRecord {
            version: VERSION.into(),
            started_at,
            stop: None,
        },
    );
    let rolled_back_from = match last.as_ref().and_then(|r| r.stop.as_ref()) {
        Some(Stop::Rollback { failed }) => Some(failed.clone()),
        _ => None,
    };
    Start {
        started_at,
        last_restart: describe(last.as_ref()),
        rolled_back_from,
    }
}

/// Records how this run ended.
pub fn end(dir: &Path, stop: Stop) {
    let file = path(dir, RUN_FILE);
    let mut record: RunRecord = read(&file).unwrap_or_default();
    record.stop = Some(stop);
    write(&file, &record);
}

fn describe(last: Option<&RunRecord>) -> String {
    let Some(last) = last else {
        return "First start".into();
    };
    match &last.stop {
        None => "Started again after an unexpected stop (a crash, or the machine went down)".into(),
        Some(Stop::Stopped) => "Started again after a stop".into(),
        Some(Stop::Update) if !last.version.is_empty() && last.version != VERSION => {
            format!("Update from {}", last.version)
        }
        Some(Stop::Update) => "Restarted for an update".into(),
        Some(Stop::Rollback { failed }) => {
            format!("Went back from {failed}, which failed to start")
        }
    }
}

const RESUME_FILE: &str = "resume-after-update.json";

#[derive(Serialize, Deserialize)]
struct ResumeMarker {
    agents: Vec<String>,
    #[serde(default)]
    tries: u32,
}

/// Remembers the agents a restart for an update cut off (nothing when there are none).
pub fn save_resume(dir: &Path, agents: &[String]) {
    if agents.is_empty() {
        return;
    }
    write(
        &path(dir, RESUME_FILE),
        &ResumeMarker {
            agents: agents.to_vec(),
            tries: 0,
        },
    );
}

/// The agents to resume at this start. Counts the try; once [`RESUME_TRIES`] starts have
/// tried, the marker is dropped instead.
pub fn take_resume(dir: &Path) -> Vec<String> {
    let file = path(dir, RESUME_FILE);
    let Some(mut marker) = read::<ResumeMarker>(&file) else {
        remove(&file);
        return Vec::new();
    };
    if marker.tries >= RESUME_TRIES {
        warn!(
            agents = marker.agents.len(),
            "not resuming the agents an update cut off: earlier starts didn't get through it"
        );
        remove(&file);
        return Vec::new();
    }
    marker.tries += 1;
    write(&file, &marker);
    marker.agents
}

/// The agents were resumed: forget them.
pub fn resume_done(dir: &Path) {
    remove(&path(dir, RESUME_FILE));
}

/// The starts that used up the tries were a version that is being rolled back: the version
/// it goes back to gets them anew.
#[cfg(unix)]
pub fn retry_resume(dir: &Path) {
    let file = path(dir, RESUME_FILE);
    if let Some(mut marker) = read::<ResumeMarker>(&file) {
        marker.tries = 0;
        write(&file, &marker);
    }
}

#[cfg(unix)]
const PENDING_FILE: &str = "update-pending.json";
#[cfg(unix)]
const SKIP_FILE: &str = "update-skip";

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
struct Pending {
    from: String,
    to: String,
    #[serde(default)]
    starts: u32,
}

/// An update from this version to `to` was installed; the next starts count until it is proven.
#[cfg(unix)]
pub fn mark_pending(dir: &Path, to: &str) {
    write(
        &path(dir, PENDING_FILE),
        &Pending {
            from: VERSION.into(),
            to: to.into(),
            starts: 0,
        },
    );
}

/// Counts this start against an update not yet proven. `Some(version)`: that version (this
/// one) failed to start too often; go back to the previous one.
#[cfg(unix)]
pub fn count_start(dir: &Path) -> Option<String> {
    let file = path(dir, PENDING_FILE);
    let mut pending: Pending = read(&file)?;
    if pending.to != VERSION {
        // Another version runs here now (installed by hand, or already rolled back).
        remove(&file);
        return None;
    }
    pending.starts += 1;
    if pending.starts > FAILED_STARTS {
        remove(&file);
        return Some(pending.to);
    }
    write(&file, &pending);
    None
}

/// This version runs well: the update stays.
#[cfg(unix)]
pub fn proven(dir: &Path) {
    remove(&path(dir, PENDING_FILE));
}

/// A version not to install by itself again (it was rolled back).
#[cfg(unix)]
pub fn skipped_version(dir: &Path) -> Option<String> {
    let v = std::fs::read_to_string(path(dir, SKIP_FILE)).ok()?;
    Some(v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(unix)]
pub fn skip_version(dir: &Path, version: &str) {
    if let Err(e) = std::fs::write(path(dir, SKIP_FILE), version) {
        warn!("couldn't remember to skip {version}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kvs-restart-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_start_says_why_it_happened() {
        let dir = scratch("why");
        assert_eq!(begin(&dir).last_restart, "First start");
        assert!(begin(&dir).last_restart.contains("unexpected stop"));
        end(&dir, Stop::Stopped);
        assert_eq!(begin(&dir).last_restart, "Started again after a stop");
        // The old version wrote its record before restarting into this one.
        write(
            &path(&dir, RUN_FILE),
            &RunRecord {
                version: "0.0.1".into(),
                started_at: 1,
                stop: Some(Stop::Update),
            },
        );
        assert_eq!(begin(&dir).last_restart, "Update from 0.0.1");
        end(&dir, Stop::Update);
        assert_eq!(begin(&dir).last_restart, "Restarted for an update");
        end(
            &dir,
            Stop::Rollback {
                failed: "9.9.9".into(),
            },
        );
        let start = begin(&dir);
        assert_eq!(
            start.last_restart,
            "Went back from 9.9.9, which failed to start"
        );
        assert_eq!(start.rolled_back_from.as_deref(), Some("9.9.9"));
        // A damaged file reads as a first start.
        std::fs::write(path(&dir, RUN_FILE), "{").unwrap();
        assert_eq!(begin(&dir).last_restart, "First start");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cut_off_agents_are_resumed_on_two_starts_at_most() {
        let dir = scratch("resume");
        assert!(take_resume(&dir).is_empty());
        save_resume(&dir, &[]);
        assert!(!path(&dir, RESUME_FILE).exists(), "nothing to remember");
        let agents = vec!["a1".to_string(), "a2".to_string()];
        save_resume(&dir, &agents);
        assert_eq!(take_resume(&dir), agents);
        // That start crashed before it was done: one more try, then never again.
        assert_eq!(take_resume(&dir), agents);
        assert!(take_resume(&dir).is_empty());
        assert!(!path(&dir, RESUME_FILE).exists());
        save_resume(&dir, &agents);
        assert_eq!(take_resume(&dir), agents);
        resume_done(&dir);
        assert!(take_resume(&dir).is_empty());
        // A rollback: the version gone back to resumes them, though the failed one tried twice.
        #[cfg(unix)]
        {
            save_resume(&dir, &agents);
            take_resume(&dir);
            take_resume(&dir);
            retry_resume(&dir);
            assert_eq!(take_resume(&dir), agents);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_new_version_that_fails_to_start_twice_is_rolled_back() {
        let dir = scratch("pending");
        assert_eq!(count_start(&dir), None, "no update pending");
        // Pretend the update installed this very version.
        write(
            &path(&dir, PENDING_FILE),
            &Pending {
                from: "0.0.1".into(),
                to: VERSION.into(),
                starts: 0,
            },
        );
        assert_eq!(count_start(&dir), None, "the first start");
        assert_eq!(count_start(&dir), None, "failed once, started again");
        assert_eq!(count_start(&dir).as_deref(), Some(VERSION), "failed twice");
        assert!(!path(&dir, PENDING_FILE).exists());
        // A version that served long enough stays.
        mark_pending(&dir, VERSION);
        assert_eq!(count_start(&dir), None);
        proven(&dir);
        assert_eq!(count_start(&dir), None);
        assert_eq!(count_start(&dir), None);
        assert_eq!(count_start(&dir), None);
        // Some other version runs now (installed by hand): the marker is dropped.
        mark_pending(&dir, "9.9.9");
        assert_eq!(count_start(&dir), None);
        assert!(!path(&dir, PENDING_FILE).exists());
        assert_eq!(skipped_version(&dir), None);
        skip_version(&dir, "9.9.9");
        assert_eq!(skipped_version(&dir).as_deref(), Some("9.9.9"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
