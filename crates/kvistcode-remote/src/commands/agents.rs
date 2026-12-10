//! Chunk B: agents. Their timeline and detail, creating and prompting them, the queue,
//! permissions and questions, config, fork and handoff, helpers, side questions, budgets and
//! auto-review.

use anyhow::Result;
use kvistcode_core::{Agent, Attachment, Core, CreateAgentRequest, KvistcodeEvent, TimelineItem};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use super::blocking;
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, DeviceLevel::Phone};
use crate::invoke::{Served, UNIT};
use crate::ops::remember_project;
use crate::{check_images, clean_group_id};

/// Most items returned per page.
const MAX_PAGE: usize = 2000;

/// An agent's timeline: everything, or with `limit`, the last `limit` items before
/// `before_seq` (oldest first) for tail-first loading.
pub async fn list_items(
    core: &Core,
    agent_id: String,
    before_seq: Option<i64>,
    limit: Option<usize>,
) -> Result<Vec<TimelineItem>> {
    let core = core.clone();
    blocking(move || match limit {
        Some(limit) => core.items_page(&agent_id, before_seq, limit.clamp(1, MAX_PAGE)),
        None => core.items(&agent_id),
    })
    .await
}

/// How a Claude "Workflow" run is going, read from its transcript folder. Takes only the
/// ids: the folder comes from the stored tool call and is validated in the core.
pub async fn workflow_progress(
    core: &Core,
    agent_id: String,
    tool_call_id: String,
) -> Result<kvistcode_core::workflow::WorkflowProgress> {
    let core = core.clone();
    blocking(move || core.workflow_progress(&agent_id, &tool_call_id)).await
}

/// Background commands, helpers and monitors still running after the agent's turn ended.
pub async fn background_tasks(
    core: &Core,
    agent_id: String,
) -> Result<kvistcode_core::background::BackgroundTasks> {
    let core = core.clone();
    blocking(move || core.background_tasks(&agent_id)).await
}

pub async fn create_agent(core: &Core, req: CreateAgentRequest) -> Result<Agent> {
    let agent = core.create_agent(req).await?;
    // The agent's path: `~` already expanded.
    if let Err(e) = remember_project(core, &agent.project_path) {
        warn!("could not update recent projects: {e:#}");
    }
    Ok(agent)
}

/// `deliver`: while the agent works, hand the message to the running turn (see
/// `Core::deliver_prompt`) instead of queueing it behind the turn.
pub async fn send_prompt(
    core: &Core,
    agent_id: &str,
    text: &str,
    attachments: Option<Vec<Attachment>>,
    deliver: Option<bool>,
) -> Result<()> {
    let attachments = attachments.unwrap_or_default();
    if deliver.unwrap_or(false) {
        core.deliver_prompt(agent_id, text, attachments).await
    } else {
        core.send_prompt(agent_id, text, attachments).await
    }
}

pub async fn cancel_turn(core: &Core, agent_id: &str) -> Result<()> {
    core.cancel_turn(agent_id).await
}

pub fn remove_queued(
    core: &Core,
    agent_id: &str,
    queued_id: &str,
) -> Result<Option<kvistcode_core::RemovedPrompt>> {
    core.remove_queued(agent_id, queued_id)
}

pub async fn send_queued_now(
    core: &Core,
    agent_id: &str,
    queued_id: &str,
    interrupt: Option<bool>,
) -> Result<()> {
    core.send_queued_now(agent_id, queued_id, interrupt.unwrap_or(false))
        .await
}

/// Unpauses the queue and runs its next message if the agent is idle.
pub async fn resume_queue(core: &Core, agent_id: &str) -> Result<()> {
    core.resume_queue(agent_id).await
}

/// Drops every queued message; returns how many were removed.
pub fn clear_queue(core: &Core, agent_id: &str) -> Result<usize> {
    core.clear_queue(agent_id)
}

pub async fn respond_permission(
    core: &Core,
    agent_id: &str,
    request_id: &str,
    option_id: &str,
) -> Result<()> {
    core.respond_permission(agent_id, request_id, option_id)
        .await
}

/// Answers a question an agent asked; `answers: None` skips it.
pub async fn answer_question(
    core: &Core,
    agent_id: &str,
    request_id: &str,
    answers: Option<serde_json::Map<String, serde_json::Value>>,
) -> Result<()> {
    core.answer_question(agent_id, request_id, answers).await
}

pub async fn resume_agent(core: &Core, agent_id: &str, auto_continue: bool) -> Result<()> {
    core.resume_agent(agent_id, auto_continue).await
}

pub async fn stop_agent(core: &Core, agent_id: &str) -> Result<()> {
    core.stop_agent(agent_id).await
}

/// With `remove_worktree`, fails with an error starting with "Unsaved work:" when the
/// worktree has uncommitted changes or unmerged commits; `force: true` discards them.
pub async fn delete_agent(
    core: &Core,
    agent_id: &str,
    remove_worktree: bool,
    force: Option<bool>,
) -> Result<()> {
    core.delete_agent(agent_id, remove_worktree, force.unwrap_or(false))
        .await
}

pub fn rename_agent(core: &Core, agent_id: &str, title: &str) -> Result<()> {
    core.rename_agent(agent_id, title)
}

pub fn archive_agent(core: &Core, agent_id: &str, archived: bool) -> Result<()> {
    core.archive_agent(agent_id, archived)
}

pub fn mark_read(core: &Core, agent_id: &str) -> Result<()> {
    core.mark_read(agent_id)
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("list_items", Phone),
    ("workflow_progress", Phone),
    ("background_tasks", Phone),
    ("create_agent", Phone),
    ("send_prompt", Phone),
    ("cancel_turn", Phone),
    ("remove_queued", Phone),
    ("send_queued_now", Phone),
    ("resume_queue", Phone),
    ("clear_queue", Phone),
    ("respond_permission", Phone),
    ("answer_question", Phone),
    ("resume_agent", Phone),
    ("stop_agent", Phone),
    ("delete_agent", Phone),
    ("rename_agent", Phone),
    ("archive_agent", Phone),
    ("mark_read", Phone),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &["create_agent", "send_prompt"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListItemsArgs {
    agent_id: String,
    before_seq: Option<i64>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowArgs {
    agent_id: String,
    tool_call_id: String,
}

#[derive(Deserialize)]
struct CreateArgs {
    req: CreateAgentRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptArgs {
    agent_id: String,
    text: String,
    attachments: Option<Vec<Attachment>>,
    deliver: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuedArgs {
    agent_id: String,
    queued_id: String,
    interrupt: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionArgs {
    agent_id: String,
    request_id: String,
    option_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuestionArgs {
    agent_id: String,
    request_id: String,
    answers: Option<serde_json::Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResumeArgs {
    agent_id: String,
    auto_continue: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteArgs {
    agent_id: String,
    remove_worktree: bool,
    force: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameArgs {
    agent_id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveArgs {
    agent_id: String,
    archived: bool,
}

/// Runs one of [`SERVED`]. Each arm only reads the arguments and calls the shared function;
/// anything the window may do that a browser must not stays out of the arms.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        "list_items" => {
            let a: ListItemsArgs = args(a)?;
            to_json(list_items(&core, a.agent_id, a.before_seq, a.limit).await?)
        }
        "workflow_progress" => {
            let a: WorkflowArgs = args(a)?;
            to_json(workflow_progress(&core, a.agent_id, a.tool_call_id).await?)
        }
        "background_tasks" => {
            let a: AgentArg = args(a)?;
            to_json(background_tasks(&core, a.agent_id).await?)
        }
        "create_agent" => {
            let CreateArgs { mut req } = args(a)?;
            // The same limits as the phone app's `POST /api/agents`.
            check_images(&req.attachments)?;
            req.group_id = clean_group_id(req.group_id);
            to_json(create_agent(&core, req).await?)
        }
        "send_prompt" => {
            let a: PromptArgs = args(a)?;
            check_images(a.attachments.as_deref().unwrap_or_default())?;
            send_prompt(&core, &a.agent_id, &a.text, a.attachments, a.deliver).await?;
            Ok(UNIT)
        }
        "cancel_turn" => {
            let a: AgentArg = args(a)?;
            cancel_turn(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "remove_queued" => {
            let a: QueuedArgs = args(a)?;
            to_json(remove_queued(&core, &a.agent_id, &a.queued_id)?)
        }
        "send_queued_now" => {
            let a: QueuedArgs = args(a)?;
            send_queued_now(&core, &a.agent_id, &a.queued_id, a.interrupt).await?;
            Ok(UNIT)
        }
        "resume_queue" => {
            let a: AgentArg = args(a)?;
            resume_queue(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "clear_queue" => {
            let a: AgentArg = args(a)?;
            to_json(clear_queue(&core, &a.agent_id)?)
        }
        "respond_permission" => {
            let a: PermissionArgs = args(a)?;
            respond_permission(&core, &a.agent_id, &a.request_id, &a.option_id).await?;
            Ok(UNIT)
        }
        "answer_question" => {
            let a: QuestionArgs = args(a)?;
            answer_question(&core, &a.agent_id, &a.request_id, a.answers).await?;
            Ok(UNIT)
        }
        "resume_agent" => {
            let a: ResumeArgs = args(a)?;
            resume_agent(&core, &a.agent_id, a.auto_continue).await?;
            Ok(UNIT)
        }
        "stop_agent" => {
            let a: AgentArg = args(a)?;
            stop_agent(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "delete_agent" => {
            let a: DeleteArgs = args(a)?;
            delete_agent(&core, &a.agent_id, a.remove_worktree, a.force).await?;
            Ok(UNIT)
        }
        "rename_agent" => {
            let a: RenameArgs = args(a)?;
            rename_agent(&core, &a.agent_id, &a.title)?;
            Ok(UNIT)
        }
        "archive_agent" => {
            let a: ArchiveArgs = args(a)?;
            archive_agent(&core, &a.agent_id, a.archived)?;
            Ok(UNIT)
        }
        "mark_read" => {
            let a: AgentArg = args(a)?;
            mark_read(&core, &a.agent_id)?;
            Ok(UNIT)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::SideChatUpdated { .. } => serde_json::to_string(event).ok(),
        _ => None,
    }
}
