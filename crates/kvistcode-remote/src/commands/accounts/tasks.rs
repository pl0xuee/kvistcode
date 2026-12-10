//! Installs and updates the web app starts on the server. The desktop app runs them in its
//! terminal window; here their output goes to the desktop web app's event stream as the same
//! `terminal_output` / `terminal_exit` events, so the same window (and the first-run install
//! list) shows it. A task is either a job with a log (`toolchain`) or a program in a
//! pseudo-terminal (an install that may ask for the computer's password). Ids start with
//! [`PREFIX`]; `task_input` and `task_stop` type into and stop them.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use anyhow::{anyhow, Result};
use kvistcode_core::redact::redact_secrets;
use kvistcode_core::{toolchain, KvistcodeEvent};
use parking_lot::Mutex;
use tracing::info;

use super::pty::{Pty, Spec};
use crate::Remote;

/// Every task id starts with this.
pub(crate) const PREFIX: &str = "task-";

type ExitHook = Box<dyn FnOnce(Option<i32>) + Send>;

enum Handle {
    Job(tokio::task::AbortHandle),
    Pty(Arc<Pty>),
}

struct Task {
    handle: Handle,
    /// Only one task per key runs at a time (installs through one package manager).
    key: Option<String>,
    on_exit: ExitHook,
}

static TASKS: LazyLock<Mutex<HashMap<String, Task>>> = LazyLock::new(Default::default);

/// Sends `event` to the desktop web app streams only (never the phone app's).
pub(crate) fn publish(remote: &Remote, event: &KvistcodeEvent) {
    if remote.events.receiver_count() == 0 {
        return;
    }
    if let Ok(json) = serde_json::to_string(event) {
        let _ = remote.events.send(Arc::new(crate::Published {
            agent_id: None,
            kind: crate::PublishedKind::DesktopOnly,
            json,
            desktop_json: None,
            full_json: None,
        }));
    }
}

fn output(remote: &Remote, id: &str, data: String) {
    publish(
        remote,
        &KvistcodeEvent::TerminalOutput {
            terminal_id: id.to_string(),
            data,
        },
    );
}

/// A log line as the desktop's install terminal shows it (✓ green, ✗ red, ! yellow, ▸ cyan).
fn colorize(line: &str) -> String {
    let line = redact_secrets(line);
    let color = match line.chars().next() {
        Some('✓') => "32",
        Some('✗') => "31",
        Some('!') => "33",
        Some('▸') => "36",
        _ => return format!("{line}\r\n"),
    };
    format!("\x1b[{color}m{line}\x1b[0m\r\n")
}

/// Ends task `id` once: tells the streams and runs its exit hook.
fn finish(remote: &Remote, id: &str, code: Option<i32>) {
    let Some(task) = TASKS.lock().remove(id) else {
        return;
    };
    publish(
        remote,
        &KvistcodeEvent::TerminalExit {
            terminal_id: id.to_string(),
            code,
        },
    );
    (task.on_exit)(code);
}

fn new_id() -> String {
    format!("{PREFIX}{}", uuid::Uuid::new_v4())
}

/// Runs `job` with a log that streams to the web app; returns the task id.
pub(crate) fn spawn_job<F>(
    remote: &Arc<Remote>,
    job: impl FnOnce(toolchain::Log) -> F,
    on_exit: impl FnOnce(Option<i32>) + Send + 'static,
) -> String
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    let id = new_id();
    let log: toolchain::Log = {
        let remote = remote.clone();
        let id = id.clone();
        Arc::new(move |line: &str| output(&remote, &id, colorize(line)))
    };
    let fut = job(log.clone());
    let remote2 = remote.clone();
    let task_id = id.clone();
    // Registered before it can finish (and remove itself).
    let mut tasks = TASKS.lock();
    let handle = remote.handle.spawn(async move {
        // Let the page learn the id first.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let code = match fut.await {
            Ok(()) => 0,
            Err(e) => {
                log(&format!("✗ {e:#}"));
                1
            }
        };
        finish(&remote2, &task_id, Some(code));
    });
    tasks.insert(
        id.clone(),
        Task {
            handle: Handle::Job(handle.abort_handle()),
            key: None,
            on_exit: Box::new(on_exit),
        },
    );
    id
}

/// Runs a program in a pseudo-terminal whose output streams to the web app. With `key`,
/// a task with the same key that is still running is returned instead (`true`).
pub(crate) fn spawn_pty(
    remote: &Arc<Remote>,
    spec: Spec,
    key: Option<String>,
    on_exit: impl FnOnce(Option<i32>) + Send + 'static,
) -> Result<(String, bool)> {
    let mut tasks = TASKS.lock();
    if let Some(key) = key.as_deref() {
        if let Some((id, _)) = tasks.iter().find(|(_, t)| t.key.as_deref() == Some(key)) {
            return Ok((id.clone(), true));
        }
    }
    let id = new_id();
    let (r_out, r_exit) = (remote.clone(), remote.clone());
    let (id_out, id_exit) = (id.clone(), id.clone());
    let program = spec.program.display().to_string();
    let pty = Pty::spawn(
        spec,
        move |bytes| {
            let text = String::from_utf8_lossy(bytes);
            output(&r_out, &id_out, redact_secrets(&text).into_owned());
        },
        move |code| {
            // `finish` takes the lock: not while `spawn_pty` still holds it.
            let remote = r_exit.clone();
            r_exit
                .handle
                .spawn(async move { finish(&remote, &id_exit, code) });
        },
    )?;
    info!(task = %id, %program, "started a task in a terminal");
    tasks.insert(
        id.clone(),
        Task {
            handle: Handle::Pty(pty),
            key,
            on_exit: Box::new(on_exit),
        },
    );
    Ok((id, false))
}

/// Types `data` into task `id` (a job takes no input: ignored).
pub(crate) fn write(id: &str, data: &str) -> Result<()> {
    let tasks = TASKS.lock();
    let task = tasks
        .get(id)
        .ok_or_else(|| anyhow!("That install has already finished."))?;
    match &task.handle {
        Handle::Job(_) => Ok(()),
        Handle::Pty(pty) => pty.write(data.as_bytes()),
    }
}

/// Stops task `id`. A stopped job ends at once (exit code none); a program is signalled
/// and ends when it has gone.
pub(crate) fn kill(remote: &Remote, id: &str) {
    let job = {
        let tasks = TASKS.lock();
        match tasks.get(id).map(|t| &t.handle) {
            Some(Handle::Job(abort)) => {
                abort.abort();
                true
            }
            Some(Handle::Pty(pty)) => {
                pty.kill();
                false
            }
            None => false,
        }
    };
    if job {
        // A cancelled install may still have changed things (installed Node.js, say).
        finish(remote, id, None);
    }
}

/// Whether task `id` is running (for tests).
#[cfg(test)]
pub(crate) fn running(id: &str) -> bool {
    TASKS.lock().contains_key(id)
}
