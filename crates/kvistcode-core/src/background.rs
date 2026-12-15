//! Claude Code work that outlives the turn that started it: a command run in the background
//! (Bash `run_in_background`), a helper (sub-agent) launched in the background, a Monitor.
//! The turn ends at once; Claude Code is woken again by a `<task-notification>` when the task
//! ends, and that wake-up reaches us only as new timeline items with no message before them.
//! Workflow runs are the same idea with their own reader (`workflow.rs`).
//!
//! What the timeline shows (observed on real sessions):
//!  * a command's result is "Command running in background with ID: <id>. Output is being
//!    written to: <dir>/tasks/<id>.output. …"; when the command ends, Claude Code appends
//!    "[exited with code N]" to that file;
//!  * a helper's result is "Async agent launched successfully. … agentId: <id> … output_file:
//!    <dir>/tasks/<id>.output", that file a symlink to the helper's transcript
//!    (`<config>/projects/<project>/<session>/subagents/agent-<id>.jsonl`), whose last line is
//!    an assistant `end_turn` (or a tool result that ends the turn) once it is done; its own
//!    tool calls name the launch as their parent, the last one `SubagentHandback` when it reports;
//!  * a Monitor's result is "Monitor started (task <id>, expires in 30m …)"; it writes the same
//!    kind of `tasks/<id>.output` file (in the session's tasks folder, not named in the result);
//!  * `TaskStop` answers "Successfully stopped task: <id> …".
//!
//! The notification itself is never shown to us, so the end of a task is read from those files
//! (or from the timeline: a stop, a hand-back, a later call that read "[exited with code").
//! Paths come out of agent output and are untrusted: only a file named `<id>.output` directly in a
//! `tasks` folder is looked at (the last few bytes of a regular file), and a helper's transcript
//! only where `workflow::config_roots` allows. Nothing but counts leaves this module.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;

use crate::model::{ItemBody, TimelineItem, ToolStatus};
use crate::workflow::{self, WorkflowAgentStatus};

/// Tasks launched longer ago than this are not asked about (the same 12 hours as workflow runs).
pub const TASK_MAX_AGE_MS: i64 = 12 * 3600 * 1000;
/// At most this many of an agent's newest launches are looked at.
const TASK_MAX: usize = 8;
/// A Monitor whose result names no expiry is taken to stop after this long.
const MONITOR_DEFAULT_MS: i64 = 30 * 60 * 1000;
/// How much of a command's output file is read (only its end: the exit line).
const EXIT_TAIL_BYTES: u64 = 256;
/// What Claude Code appends to a background task's output file when it ends.
const EXIT_MARK: &str = "[exited with code";
/// Text in every call that launches a task or tells it ended (a stop, a read of the exit
/// line): a timeline narrowed to calls with one of these still has every launch. Helpers'
/// own calls aren't among them, so a helper is then judged by its transcript alone.
pub const TASK_CALL_MARKS: &[&str] = &[
    "Command running in background with ID:",
    crate::model::ASYNC_LAUNCH_PREFIX,
    "Monitor started (task",
    EXIT_MARK,
    "TaskStop",
    "KillShell",
    "KillBash",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    Command,
    Helper,
    Monitor,
}

/// One background task an agent launched, as its tool call's result tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLaunch {
    pub kind: TaskKind,
    pub task_id: String,
    /// Where Claude Code writes its output (commands, helpers). Untrusted.
    pub output_file: Option<String>,
    pub launched_at: i64,
    /// A Monitor ends on its own at this time.
    pub expires_at: Option<i64>,
}

/// Background tasks still running, by kind. Counts only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTasks {
    pub commands: u32,
    pub helpers: u32,
    pub monitors: u32,
}

impl BackgroundTasks {
    pub fn total(&self) -> u32 {
        self.commands + self.helpers + self.monitors
    }

    fn add(&mut self, kind: TaskKind) {
        match kind {
            TaskKind::Command => self.commands += 1,
            TaskKind::Helper => self.helpers += 1,
            TaskKind::Monitor => self.monitors += 1,
        }
    }
}

/// What the files say about a launched task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Finished,
    /// Nothing readable (or the helper went quiet): not claimed either way.
    Unknown,
}

// ---- launch results -----------------------------------------------------------------

fn is_task_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The id at the start of `rest`, up to the first character that can't be in one.
fn leading_id(rest: &str) -> Option<String> {
    let id: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    is_task_id(&id).then_some(id)
}

/// A tool result without the Markdown code fence the adapter wraps shell output in.
fn unfenced(output: &str) -> &str {
    let t = output.trim_start();
    match t.strip_prefix("```") {
        Some(rest) => rest.split_once('\n').map_or("", |(_, body)| body),
        None => t,
    }
}

/// The path after `key` up to the end of its line, without a sentence's closing period.
fn path_after(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(key)?;
    let line = rest.lines().next()?.trim();
    // "Output is being written to: /x/tasks/b1.output. You will be notified …"
    let end = line.find(".output").map(|i| i + ".output".len())?;
    let path = &line[..end];
    path.starts_with('/').then(|| path.to_string())
}

/// A background command's launch: its id and output file.
pub fn parse_command_launch(output: &str) -> Option<(String, Option<String>)> {
    let body = unfenced(output);
    let rest = body
        .trim_start()
        .strip_prefix("Command running in background with ID:")?;
    let id = leading_id(rest)?;
    Some((id, path_after(body, "Output is being written to:")))
}

/// A background helper's launch ("Async agent launched successfully … agentId: <id>").
pub fn parse_helper_launch(output: &str) -> Option<(String, Option<String>)> {
    let body = output.trim_start();
    if !body.starts_with(crate::model::ASYNC_LAUNCH_PREFIX) {
        return None;
    }
    let (_, rest) = body.split_once("agentId:")?;
    let id = leading_id(rest)?;
    Some((id, path_after(body, "output_file:")))
}

/// "expires in 30m" → milliseconds (s, m, h).
fn parse_span_ms(text: &str) -> Option<i64> {
    let digits: String = text.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: i64 = digits.parse().ok()?;
    let unit = text[digits.len()..].chars().next()?;
    let ms = match unit {
        's' => 1000,
        'm' => 60 * 1000,
        'h' => 3600 * 1000,
        _ => return None,
    };
    Some(n.saturating_mul(ms))
}

/// A Monitor's launch: its id and how long it watches ("Monitor started (task <id>, expires in 30m …").
pub fn parse_monitor_launch(output: &str) -> Option<(String, Option<i64>)> {
    let rest = output.trim_start().strip_prefix("Monitor started (task")?;
    let id = leading_id(rest)?;
    let span = rest
        .split_once("expires in")
        .and_then(|(_, r)| parse_span_ms(r.trim_start()));
    Some((id, span))
}

fn launch_of(item: &TimelineItem) -> Option<TaskLaunch> {
    let ItemBody::ToolCall {
        output,
        status,
        subagent,
        parent_tool_call_id,
        ..
    } = &item.body
    else {
        return None;
    };
    // A helper's own calls are its business; a failed call launched nothing.
    if parent_tool_call_id.is_some() || *status == ToolStatus::Failed {
        return None;
    }
    let launch = |kind, task_id, output_file, expires_at| TaskLaunch {
        kind,
        task_id,
        output_file,
        launched_at: item.ts,
        expires_at,
    };
    if subagent.as_ref().is_some_and(|s| s.workflow.is_some()) {
        return None;
    }
    if let Some((id, file)) = parse_helper_launch(output) {
        return Some(launch(TaskKind::Helper, id, file, None));
    }
    if let Some((id, file)) = parse_command_launch(output) {
        return Some(launch(TaskKind::Command, id, file, None));
    }
    let (id, span) = parse_monitor_launch(output)?;
    let expires = item.ts + span.unwrap_or(MONITOR_DEFAULT_MS);
    Some(launch(TaskKind::Monitor, id, None, Some(expires)))
}

/// Whether `item`, a call after the launch, says the task `id` ended: Claude stopped it, or a
/// read of its output already showed the exit line.
fn ends_task(item: &TimelineItem, id: &str) -> bool {
    let ItemBody::ToolCall {
        title,
        output,
        command,
        status,
        ..
    } = &item.body
    else {
        return false;
    };
    if *status != ToolStatus::Completed {
        return false;
    }
    if title.starts_with("TaskStop")
        || title.starts_with("KillShell")
        || title.starts_with("KillBash")
    {
        return output.contains(id) || title.contains(id);
    }
    let named = title.contains(id) || command.as_deref().is_some_and(|c| c.contains(id));
    named && output.contains(EXIT_MARK)
}

/// The agent's background tasks among `items` that the timeline doesn't already show ended,
/// newest first: launched at or after `since` (when the agent's current process came up:
/// a restart ends what the old one ran) and within [`TASK_MAX_AGE_MS`] of `now_ms`.
pub fn launches<'a>(
    items: impl IntoIterator<Item = &'a TimelineItem>,
    since: i64,
    now_ms: i64,
) -> Vec<TaskLaunch> {
    launches_within(items, since, now_ms, TASK_MAX_AGE_MS, TASK_MAX)
}

/// Like [`launches`], however long ago they were launched and however many: what the agent's
/// current process may still be running (a dev server runs for days), for keeping the build
/// output it uses.
pub fn launches_of_any_age<'a>(
    items: impl IntoIterator<Item = &'a TimelineItem>,
    since: i64,
    now_ms: i64,
) -> Vec<TaskLaunch> {
    launches_within(items, since, now_ms, i64::MAX, usize::MAX)
}

fn launches_within<'a>(
    items: impl IntoIterator<Item = &'a TimelineItem>,
    since: i64,
    now_ms: i64,
    max_age_ms: i64,
    max: usize,
) -> Vec<TaskLaunch> {
    let mut items: Vec<&TimelineItem> = items.into_iter().collect();
    items.sort_by_key(|it| it.seq);
    let mut found: Vec<(usize, TimelineItem, TaskLaunch)> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if it.ts < since || now_ms.saturating_sub(it.ts) >= max_age_ms {
            continue;
        }
        if let Some(l) = launch_of(it) {
            found.push((i, (*it).clone(), l));
        }
    }
    let mut out = Vec::new();
    for (i, launch_item, l) in found.into_iter().rev() {
        if out.len() >= max {
            break;
        }
        if l.expires_at.is_some_and(|e| e <= now_ms) {
            continue;
        }
        let later = &items[i + 1..];
        if later.iter().any(|it| ends_task(it, &l.task_id)) {
            continue;
        }
        if l.kind == TaskKind::Helper && handed_back(&launch_item, later) {
            continue;
        }
        out.push(l);
    }
    out
}

/// `launches` found earlier, less those that have since aged out or expired (what
/// [`launches`] would now drop from the same timeline).
pub fn still_current(launches: &[TaskLaunch], now_ms: i64) -> Vec<TaskLaunch> {
    launches
        .iter()
        .filter(|l| {
            now_ms - l.launched_at < TASK_MAX_AGE_MS && l.expires_at.is_none_or(|e| e > now_ms)
        })
        .cloned()
        .collect()
}

/// A helper whose last call under its launch is `SubagentHandback` has reported: it is done
/// (unless a `SendMessage` to it came after, which sets it going again).
fn handed_back(launch: &TimelineItem, later: &[&TimelineItem]) -> bool {
    let ItemBody::ToolCall { tool_call_id, .. } = &launch.body else {
        return false;
    };
    let mut reported = false;
    for it in later {
        if let ItemBody::ToolCall {
            title,
            parent_tool_call_id,
            output,
            ..
        } = &it.body
        {
            if parent_tool_call_id.as_deref() == Some(tool_call_id) {
                reported = title.starts_with("SubagentHandback");
            } else if reported && title.starts_with("SendMessage") {
                if let ItemBody::ToolCall {
                    output: launch_out, ..
                } = &launch.body
                {
                    if parse_helper_launch(launch_out).is_some_and(|(id, _)| output.contains(&id)) {
                        reported = false;
                    }
                }
            }
        }
    }
    reported
}

// ---- files ----------------------------------------------------------------------------

/// `path` when it is `<…>/tasks/<id>.output` (absolute, no `..`), else None.
fn task_file(path: &str, id: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    let name_ok = p.file_name().and_then(|n| n.to_str()) == Some(&format!("{id}.output"));
    let dir_ok = p
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        == Some("tasks");
    (name_ok && dir_ok).then(|| p.to_path_buf())
}

/// Whether a command's output file ends with Claude Code's exit line. None: not a readable file.
fn exited(path: &Path) -> Option<bool> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut f = File::open(path).ok()?;
    let len = meta.len();
    f.seek(SeekFrom::Start(len.saturating_sub(EXIT_TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::new();
    f.take(EXIT_TAIL_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).contains(EXIT_MARK))
}

/// A helper's transcript, reached through its `tasks/<id>.output` link, when the link points at
/// `<root>/projects/<project>/<session>/subagents/agent-<id>.jsonl` for one of `roots`.
fn helper_transcript(link: &Path, id: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let target = link.canonicalize().ok()?;
    for root in roots {
        let Ok(projects) = root.join("projects").canonicalize() else {
            continue;
        };
        let Ok(rel) = target.strip_prefix(&projects) else {
            continue;
        };
        let names: Vec<&str> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(n) => n.to_str(),
                _ => None,
            })
            .collect();
        if names.len() == 4
            && rel.components().count() == 4
            && names[2] == "subagents"
            && names[3] == format!("agent-{id}.jsonl")
        {
            return Some(target);
        }
    }
    None
}

/// What the files say about `l`. `tasks_dir`: the session's tasks folder, when a launch named
/// it (a Monitor's result doesn't).
pub fn task_state(
    l: &TaskLaunch,
    roots: &[PathBuf],
    tasks_dir: Option<&Path>,
    now: SystemTime,
    now_ms: i64,
) -> TaskState {
    let named = l
        .output_file
        .as_deref()
        .and_then(|p| task_file(p, &l.task_id));
    match l.kind {
        TaskKind::Command => match named.as_deref().and_then(exited) {
            Some(true) => TaskState::Finished,
            Some(false) => TaskState::Running,
            None => TaskState::Unknown,
        },
        TaskKind::Monitor => {
            if l.expires_at.is_some_and(|e| e <= now_ms) {
                return TaskState::Finished;
            }
            let file = tasks_dir.map(|d| d.join(format!("{}.output", l.task_id)));
            match file.as_deref().and_then(exited) {
                Some(true) => TaskState::Finished,
                // Watching until it expires, as far as anything tells.
                _ => TaskState::Running,
            }
        }
        TaskKind::Helper => {
            let Some(path) = named.and_then(|link| helper_transcript(&link, &l.task_id, roots))
            else {
                return TaskState::Unknown;
            };
            let idle = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .map(|m| workflow::secs_since(now, m));
            let tail = workflow::read_tail_state(&path);
            match workflow::agent_status(&tail, None, idle) {
                WorkflowAgentStatus::Working => TaskState::Running,
                WorkflowAgentStatus::Finished | WorkflowAgentStatus::Failed => TaskState::Finished,
                WorkflowAgentStatus::Unknown => TaskState::Unknown,
            }
        }
    }
}

/// The session's tasks folder, from the newest launch that names a valid output file.
pub fn tasks_dir(launches: &[TaskLaunch]) -> Option<PathBuf> {
    launches.iter().find_map(|l| {
        let file = task_file(l.output_file.as_deref()?, &l.task_id)?;
        file.parent().map(Path::to_path_buf)
    })
}

/// The tasks among `launches` that the files say are still running.
pub fn running(launches: &[TaskLaunch], roots: &[PathBuf], now_ms: i64) -> BackgroundTasks {
    let dir = tasks_dir(launches);
    let now = SystemTime::now();
    let mut out = BackgroundTasks::default();
    for l in launches {
        if task_state(l, roots, dir.as_deref(), now, now_ms) == TaskState::Running {
            out.add(l.kind);
        }
    }
    out
}

// ---- wording --------------------------------------------------------------------------

fn count(n: u32, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// "1 command", "2 helpers", "1 command and 2 helpers". None when nothing runs. Same words as
/// the desktop's `tasksPhrase` (`lib/background.ts`).
pub fn tasks_phrase(t: &BackgroundTasks) -> Option<String> {
    let parts: Vec<String> = [
        (t.commands, "command"),
        (t.helpers, "helper"),
        (t.monitors, "monitor"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, one)| count(n, one))
    .collect();
    match parts.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [init @ .., last] => Some(format!("{} and {last}", init.join(", "))),
    }
}

/// "1 command is still running." / "1 command and 2 helpers are still running."
pub fn tasks_sentence(t: &BackgroundTasks) -> Option<String> {
    let phrase = tasks_phrase(t)?;
    let verb = if t.total() == 1 { "is" } else { "are" };
    Some(format!("{phrase} {verb} still running."))
}

/// The "turn ended" alert note with background tasks added to what the workflows say:
/// "Finished its turn. 1 command is still running." None when nothing is known to run.
pub fn turn_end_body(workflows: Option<String>, tasks: &BackgroundTasks) -> Option<String> {
    let Some(sentence) = tasks_sentence(tasks) else {
        return workflows;
    };
    Some(match workflows {
        Some(w) => format!("{w} {sentence}"),
        None => format!("{} {sentence}", workflow::TURN_ONLY_PREFIX),
    })
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
