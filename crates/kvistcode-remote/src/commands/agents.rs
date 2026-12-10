//! Chunk B: agents. Their timeline and detail, creating and prompting them, the queue,
//! permissions and questions, config, fork and handoff, helpers, side questions, budgets and
//! auto-review.

use std::collections::BTreeMap;
use std::future::Future;

use anyhow::Result;
use axum::http::StatusCode;
use kvistcode_core::auto_review::AutoReviewConfig;
use kvistcode_core::budget::{BudgetChoice, BudgetStatus};
use kvistcode_core::config_memory::skips_asking;
use kvistcode_core::{
    Agent, Attachment, Core, CreateAgentRequest, ForkAgentRequest, KvistcodeEvent, Provider,
    Settings, SideChatEntry, TimelineItem,
};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use super::{blocking, mask_settings_for};
use crate::invoke::DeviceLevel::Phone;
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, DeviceLevel, Served, UNIT};
use crate::ops::remember_project;
use crate::{check_images, clean_group_id, ApiError};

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

/// "Don't auto-resume this one": the agent stays stopped at its usage limit for the user.
pub fn cancel_limit_resume(core: &Core, agent_id: &str) -> Result<Agent> {
    core.cancel_limit_resume(agent_id)
}

pub fn acknowledge_agent(core: &Core, agent_id: &str) -> Result<()> {
    core.acknowledge_agent(agent_id)
}

/// Starts a helper agent for `parent_id` right away (the main agent is busy).
pub async fn spawn_helper(
    core: &Core,
    parent_id: &str,
    prompt: &str,
    attachments: Vec<Attachment>,
) -> Result<Agent> {
    core.spawn_helper(parent_id, prompt, attachments).await
}

/// Runs a helper's sync with its main agent now.
pub async fn sync_helper(core: &Core, helper_id: &str) -> Result<Agent> {
    core.sync_helper(helper_id).await
}

/// Conflict fallback: the main agent is asked to integrate the helper's changes.
pub async fn ask_main_to_merge(core: &Core, helper_id: &str) -> Result<()> {
    core.ask_main_to_merge(helper_id).await
}

/// Mode, model, effort: whatever options the agent advertises.
pub async fn set_agent_config(
    core: &Core,
    agent_id: &str,
    option_id: &str,
    value: &str,
) -> Result<()> {
    core.set_agent_config(agent_id, option_id, value).await
}

/// Sets the model and effort a Claude agent's helpers run on (None: follow the settings).
pub fn set_agent_subagents(
    core: &Core,
    agent_id: &str,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Agent> {
    core.set_agent_subagents(agent_id, model, effort)
}

/// Composer choices remembered per provider identity, by option.
pub type ConfigDefaults = BTreeMap<String, BTreeMap<String, String>>;

/// Composer choices remembered per provider identity (for new agents).
pub fn config_defaults(core: &Core) -> ConfigDefaults {
    core.config_defaults()
}

/// Forgets remembered composer choices: one provider identity, or all.
pub fn clear_config_defaults(
    core: &Core,
    key: Option<&str>,
    clear_agents: Option<bool>,
) -> Result<ConfigDefaults> {
    core.clear_config_defaults(key, clear_agents.unwrap_or(false))
}

/// Sets what new agents of one provider identity start with (an empty value forgets that option).
pub fn set_config_defaults(
    core: &Core,
    key: &str,
    values: BTreeMap<String, String>,
) -> Result<ConfigDefaults> {
    core.set_config_defaults(key, values)
}

pub async fn handoff_agent(
    core: &Core,
    agent_id: &str,
    provider: Provider,
    account_id: &str,
    instruction: &str,
    custom_agent_id: Option<&str>,
) -> Result<Agent> {
    core.handoff_agent(agent_id, provider, account_id, instruction, custom_agent_id)
        .await
}

pub async fn fork_agent(
    core: &Core,
    agent_id: &str,
    checkpoint_id: Option<&str>,
    req: ForkAgentRequest,
) -> Result<Agent> {
    core.fork_agent(agent_id, checkpoint_id, req).await
}

/// A read-only side question (`/btw`) that never stops or queues behind the main turn.
pub async fn ask_side_question(
    core: &Core,
    agent_id: &str,
    question: &str,
) -> Result<SideChatEntry> {
    core.ask_side_question(agent_id, question).await
}

/// Today's spend (since local midnight) against the daily limits.
pub fn budget_status(core: &Core) -> BudgetStatus {
    core.budget_status()
}

/// Answers an agent held at a spending limit: raise the limit that was hit, continue for one
/// more turn, or stop. Returns the settings (a raised project or daily limit is stored there),
/// unmasked: callers that send them off the machine mask them.
pub async fn budget_resolve(core: &Core, agent_id: &str, choice: BudgetChoice) -> Result<Settings> {
    core.budget_resolve(agent_id, choice).await
}

/// Sets or clears a per-agent automatic cross-provider review override.
pub fn set_agent_auto_review(
    core: &Core,
    agent_id: &str,
    config: Option<AutoReviewConfig>,
) -> Result<Agent> {
    core.set_agent_auto_review(agent_id, config)
}

/// Starts (or re-runs) a cross-provider review pass for an agent.
pub async fn run_auto_review(core: &Core, agent_id: &str) -> Result<Agent> {
    core.run_auto_review(agent_id).await
}

/// Dismisses one finding from an agent's auto-review state.
pub fn dismiss_auto_review_finding(core: &Core, agent_id: &str, finding_id: &str) -> Result<Agent> {
    core.dismiss_auto_review_finding(agent_id, finding_id)
}

/// Sends chosen auto-review findings (or all when `finding_ids` is empty) back to the agent.
pub async fn send_auto_review_findings(
    core: &Core,
    agent_id: &str,
    finding_ids: Vec<String>,
) -> Result<Agent> {
    core.send_auto_review_findings(agent_id, finding_ids).await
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
    ("cancel_limit_resume", Phone),
    ("acknowledge_agent", Phone),
    ("spawn_helper", Phone),
    ("sync_helper", Phone),
    ("ask_main_to_merge", Phone),
    // Phone, but a mode that skips asking only from full devices (`check_mode`).
    ("set_agent_config", Phone),
    ("set_agent_subagents", Phone),
    ("config_defaults", Phone),
    ("clear_config_defaults", Phone),
    // Phone, with the same rule as `set_agent_config` for modes.
    ("set_config_defaults", Phone),
    ("handoff_agent", Phone),
    ("fork_agent", Phone),
    ("ask_side_question", Phone),
    ("budget_status", Phone),
    // Answers the settings, masked.
    ("budget_resolve", Phone),
    ("set_agent_auto_review", Phone),
    ("run_auto_review", Phone),
    ("dismiss_auto_review_finding", Phone),
    ("send_auto_review_findings", Phone),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &["create_agent", "send_prompt", "spawn_helper"];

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnHelperArgs {
    parent_id: String,
    prompt: String,
    #[serde(default)]
    attachments: Vec<Attachment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperArg {
    helper_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigArgs {
    agent_id: String,
    option_id: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentsArgs {
    agent_id: String,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearDefaultsArgs {
    key: Option<String>,
    clear_agents: Option<bool>,
}

#[derive(Deserialize)]
struct SetDefaultsArgs {
    key: String,
    values: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoffArgs {
    agent_id: String,
    provider: Provider,
    account_id: String,
    instruction: String,
    custom_agent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForkArgs {
    agent_id: String,
    checkpoint_id: Option<String>,
    req: ForkAgentRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SideQuestionArgs {
    agent_id: String,
    question: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BudgetResolveArgs {
    agent_id: String,
    choice: BudgetChoice,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoReviewArgs {
    agent_id: String,
    config: Option<AutoReviewConfig>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindingArgs {
    agent_id: String,
    finding_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindingsArgs {
    agent_id: String,
    finding_ids: Vec<String>,
}

/// What a browser paired with phone access is told when it picks a mode that lets an agent act
/// without asking. The web app shows it as is.
pub(crate) const MODE_NEEDS_FULL: &str = "Only a browser paired with full access can pick a mode that runs without asking. Run `kvistcode-server --pair --full` on the server and open its link to pair this browser again.";

fn mode_needs_full() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, MODE_NEEDS_FULL.into())
}

/// Full devices may pick any mode; others only one that still asks (or plans), on any of the
/// agent's permission controls (see `config_memory::skips_asking`).
fn check_mode(
    level: DeviceLevel,
    agent: &Agent,
    option_id: &str,
    value: &str,
) -> Result<(), ApiError> {
    if level == DeviceLevel::Full {
        return Ok(());
    }
    let option = agent.config_options.iter().find(|o| o.id == option_id);
    if skips_asking(option, option_id, value) {
        return Err(mode_needs_full());
    }
    Ok(())
}

/// The same rule for remembered defaults (the core never stores a permission choice there, but a
/// phone-level browser is told so instead of having it dropped quietly).
fn check_default_modes(
    level: DeviceLevel,
    values: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    if level == DeviceLevel::Full {
        return Ok(());
    }
    if values
        .iter()
        .any(|(option, value)| !value.trim().is_empty() && skips_asking(None, option, value))
    {
        return Err(mode_needs_full());
    }
    Ok(())
}

/// A new agent from a phone-level browser: never Full access, and Run without asking only when
/// that is the default a full device chose in Settings.
fn check_launch_mode(level: DeviceLevel, core: &Core, mode: Option<&str>) -> Result<(), ApiError> {
    if level == DeviceLevel::Full {
        return Ok(());
    }
    match mode {
        None | Some("ask") => Ok(()),
        Some(mode) if mode != "full" && core.settings()?.default_permission_mode == mode => Ok(()),
        Some(_) => Err(mode_needs_full()),
    }
}

/// Runs `work` at most once per idempotency key, with the phone routes' `once` (the same store,
/// keys scoped to `scope`). The web app sends the key beside the command's arguments
/// (`idempotencyKey`) and retries with it after a dropped connection: the retry gets the first
/// answer instead of a second agent or prompt (or a 409 while the first still runs).
async fn once_per_key<F>(call: &Call<'_>, scope: &str, a: &Value, work: F) -> Answer
where
    F: Future<Output = Answer> + Send + 'static,
{
    let key = a
        .get("idempotencyKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty() && k.len() <= 128)
        .map(|k| format!("invoke:{scope}:{k}"));
    let response = crate::once(call.remote, key, async move {
        let value = work.await?;
        Ok((StatusCode::OK, value.to_string()))
    })
    .await?;
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if body.is_empty() {
        return Ok(UNIT);
    }
    serde_json::from_slice(&body)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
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
            let CreateArgs { mut req } = args(a.clone())?;
            // The same limits as the phone app's `POST /api/agents`.
            check_images(&req.attachments)?;
            check_launch_mode(call.level, &core, req.permission_mode.as_deref())?;
            req.group_id = clean_group_id(req.group_id);
            once_per_key(call, "create_agent", &a, async move {
                to_json(create_agent(&core, req).await?)
            })
            .await
        }
        "send_prompt" => {
            let p: PromptArgs = args(a.clone())?;
            check_images(p.attachments.as_deref().unwrap_or_default())?;
            let scope = format!("send_prompt:{}", p.agent_id);
            once_per_key(call, &scope, &a, async move {
                send_prompt(&core, &p.agent_id, &p.text, p.attachments, p.deliver).await?;
                Ok(UNIT)
            })
            .await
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
        "cancel_limit_resume" => {
            let a: AgentArg = args(a)?;
            to_json(cancel_limit_resume(&core, &a.agent_id)?)
        }
        "acknowledge_agent" => {
            let a: AgentArg = args(a)?;
            acknowledge_agent(&core, &a.agent_id)?;
            Ok(UNIT)
        }
        "spawn_helper" => {
            let h: SpawnHelperArgs = args(a.clone())?;
            check_images(&h.attachments)?;
            let scope = format!("spawn_helper:{}", h.parent_id);
            once_per_key(call, &scope, &a, async move {
                to_json(spawn_helper(&core, &h.parent_id, &h.prompt, h.attachments).await?)
            })
            .await
        }
        "sync_helper" => {
            let a: HelperArg = args(a)?;
            to_json(sync_helper(&core, &a.helper_id).await?)
        }
        "ask_main_to_merge" => {
            let a: HelperArg = args(a)?;
            ask_main_to_merge(&core, &a.helper_id).await?;
            Ok(UNIT)
        }
        "set_agent_config" => {
            let a: ConfigArgs = args(a)?;
            check_mode(
                call.level,
                &core.agent(&a.agent_id)?,
                &a.option_id,
                &a.value,
            )?;
            set_agent_config(&core, &a.agent_id, &a.option_id, &a.value).await?;
            Ok(UNIT)
        }
        "set_agent_subagents" => {
            let a: SubagentsArgs = args(a)?;
            to_json(set_agent_subagents(&core, &a.agent_id, a.model, a.effort)?)
        }
        "config_defaults" => to_json(config_defaults(&core)),
        "clear_config_defaults" => {
            let a: ClearDefaultsArgs = args(a)?;
            to_json(clear_config_defaults(
                &core,
                a.key.as_deref(),
                a.clear_agents,
            )?)
        }
        "set_config_defaults" => {
            let a: SetDefaultsArgs = args(a)?;
            check_default_modes(call.level, &a.values)?;
            to_json(set_config_defaults(&core, &a.key, a.values)?)
        }
        "handoff_agent" => {
            let h: HandoffArgs = args(a.clone())?;
            let scope = format!("handoff_agent:{}", h.agent_id);
            once_per_key(call, &scope, &a, async move {
                to_json(
                    handoff_agent(
                        &core,
                        &h.agent_id,
                        h.provider,
                        &h.account_id,
                        &h.instruction,
                        h.custom_agent_id.as_deref(),
                    )
                    .await?,
                )
            })
            .await
        }
        "fork_agent" => {
            let f: ForkArgs = args(a.clone())?;
            let scope = format!("fork_agent:{}", f.agent_id);
            once_per_key(call, &scope, &a, async move {
                to_json(fork_agent(&core, &f.agent_id, f.checkpoint_id.as_deref(), f.req).await?)
            })
            .await
        }
        "ask_side_question" => {
            let a: SideQuestionArgs = args(a)?;
            to_json(ask_side_question(&core, &a.agent_id, &a.question).await?)
        }
        "budget_status" => to_json(budget_status(&core)),
        "budget_resolve" => {
            let a: BudgetResolveArgs = args(a)?;
            let mut settings = budget_resolve(&core, &a.agent_id, a.choice).await?;
            mask_settings_for(&mut settings, call.level);
            to_json(settings)
        }
        "set_agent_auto_review" => {
            let a: AutoReviewArgs = args(a)?;
            to_json(set_agent_auto_review(&core, &a.agent_id, a.config)?)
        }
        "run_auto_review" => {
            let a: AgentArg = args(a)?;
            to_json(run_auto_review(&core, &a.agent_id).await?)
        }
        "dismiss_auto_review_finding" => {
            let a: FindingArgs = args(a)?;
            to_json(dismiss_auto_review_finding(
                &core,
                &a.agent_id,
                &a.finding_id,
            )?)
        }
        "send_auto_review_findings" => {
            let a: FindingsArgs = args(a)?;
            to_json(send_auto_review_findings(&core, &a.agent_id, a.finding_ids).await?)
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::invoke_tests::Running;
    use crate::DeviceLevel;

    #[tokio::test(flavor = "multi_thread")]
    async fn remembered_defaults_take_no_permission_choice_from_phone_devices() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);

        let (code, body) = s
            .invoke(
                "set_config_defaults",
                &phone,
                json!({ "key": "claude", "values": { "model": "sonnet", "effort": "low" } }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["claude"]["model"], "sonnet");

        for values in [
            json!({ "mode": "bypassPermissions" }),
            json!({ "approval": "on-request" }),
            json!({ "model": "sonnet", "sandbox": "danger-full-access" }),
        ] {
            let (code, body) = s
                .invoke(
                    "set_config_defaults",
                    &phone,
                    json!({ "key": "codex", "values": values }),
                )
                .await;
            assert_eq!(code, 403, "{values}: {body}");
            assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        }
        // Forgetting is fine, and a full device may send anything (the core still drops it).
        let (code, _) = s
            .invoke(
                "set_config_defaults",
                &phone,
                json!({ "key": "claude", "values": { "mode": "" } }),
            )
            .await;
        assert_eq!(code, 200);
        let (code, body) = s
            .invoke(
                "set_config_defaults",
                &full,
                json!({ "key": "claude", "values": { "mode": "bypassPermissions" } }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(body["claude"].get("mode").is_none(), "{body}");

        let (code, body) = s.invoke("config_defaults", &phone, json!({})).await;
        assert_eq!((code, &body["claude"]["effort"]), (200, &json!("low")));
        let (code, body) = s
            .invoke(
                "clear_config_defaults",
                &phone,
                json!({ "key": "claude", "clearAgents": true }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(body.get("claude").is_none());
        let (code, _) = s.invoke("set_config_defaults", &phone, json!({})).await;
        assert_eq!(code, 400, "key and values are required");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn agent_commands_read_their_arguments_and_refuse_share_links() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s.invoke("budget_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["day"].is_string());
        for (command, args) in [
            ("cancel_limit_resume", json!({ "agentId": "nope" })),
            ("acknowledge_agent", json!({ "agentId": "nope" })),
            ("sync_helper", json!({ "helperId": "nope" })),
            ("ask_main_to_merge", json!({ "helperId": "nope" })),
            (
                "set_agent_config",
                json!({ "agentId": "nope", "optionId": "mode", "value": "ask" }),
            ),
            (
                "set_agent_subagents",
                json!({ "agentId": "nope", "model": null, "effort": null }),
            ),
            (
                "fork_agent",
                json!({ "agentId": "nope", "checkpointId": null, "req": {} }),
            ),
            (
                "handoff_agent",
                json!({ "agentId": "nope", "provider": "codex", "accountId": "x", "instruction": "go" }),
            ),
            (
                "ask_side_question",
                json!({ "agentId": "nope", "question": "why?" }),
            ),
            (
                "budget_resolve",
                json!({ "agentId": "nope", "choice": { "action": "stop" } }),
            ),
            ("run_auto_review", json!({ "agentId": "nope" })),
            (
                "dismiss_auto_review_finding",
                json!({ "agentId": "nope", "findingId": "f" }),
            ),
            (
                "send_auto_review_findings",
                json!({ "agentId": "nope", "findingIds": [] }),
            ),
            (
                "set_agent_auto_review",
                json!({ "agentId": "nope", "config": null }),
            ),
            (
                "spawn_helper",
                json!({ "parentId": "nope", "prompt": "hi", "attachments": [] }),
            ),
        ] {
            let (code, body) = s.invoke(command, &phone, args.clone()).await;
            assert!(
                code == 404 || code == 400,
                "{command} {args}: {code} {body}"
            );
            assert!(body["error"].is_string(), "{command}: {body}");
            let (code, _) = s.invoke(command, &phone, json!({})).await;
            assert_eq!(code, 400, "{command} needs its arguments");
        }
        let (code, _) = s
            .invoke(
                "spawn_helper",
                &phone,
                json!({ "parentId": "a", "prompt": "hi", "attachments": [
                    { "name": "a.txt", "mimeType": "text/plain", "data": "" }
                ] }),
            )
            .await;
        assert_eq!(code, 400, "only images can be attached");
        let viewer = s.share();
        let (code, _) = s.invoke("budget_status", &viewer, json!({})).await;
        assert_eq!(code, 403, "share links never");
        s.stop().await;
    }

    /// A Grok agent on the ACP mock (modes "ask" and "auto").
    #[cfg(unix)]
    async fn mock_agent(s: &Running, token: &str, key: Option<&str>) -> serde_json::Value {
        let mock = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kvistcode-core/tests/mock_acp.py"
        );
        std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        let project = s.dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let account = s
            .core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == kvistcode_core::Provider::Grok)
            .unwrap();
        let mut args = json!({ "req": {
            "provider": "grok",
            "accountId": account.id,
            "projectPath": project.to_string_lossy(),
            "prompt": "",
            "worktree": false,
            "attachments": [],
        }});
        if let Some(key) = key {
            args["idempotencyKey"] = json!(key);
        }
        let (code, body) = s.invoke("create_agent", token, args).await;
        assert_eq!(code, 200, "{body}");
        body
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn modes_that_skip_asking_need_a_full_device() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let agent = mock_agent(&s, &phone, None).await;
        let id = agent["id"].as_str().unwrap().to_string();
        let has_modes = || {
            s.core
                .agent(&id)
                .is_ok_and(|a| a.config_options.iter().any(|o| o.id == "mode"))
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !has_modes() {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the agent never listed its modes");

        let mode = |value: &str| json!({ "agentId": id, "optionId": "mode", "value": value });
        let (code, body) = s.invoke("set_agent_config", &phone, mode("auto")).await;
        assert_eq!(code, 403, "{body}");
        assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        let (code, body) = s.invoke("set_agent_config", &phone, mode("ask")).await;
        assert_eq!(code, 200, "{body}");
        let (code, body) = s.invoke("set_agent_config", &full, mode("auto")).await;
        assert_eq!(code, 200, "{body}");

        // Launching: never Full access from a phone-level browser.
        let mut req = json!({
            "provider": "grok",
            "accountId": agent["accountId"],
            "projectPath": agent["projectPath"],
            "prompt": "",
            "worktree": false,
            "attachments": [],
            "permissionMode": "full",
        });
        let (code, body) = s
            .invoke("create_agent", &phone, json!({ "req": req.clone() }))
            .await;
        assert_eq!(code, 403, "{body}");
        req["permissionMode"] = json!("ask");
        let (code, body) = s
            .invoke("create_agent", &phone, json!({ "req": req }))
            .await;
        assert_eq!(code, 200, "{body}");

        // budget_resolve answers the settings, masked.
        s.core
            .update_settings(|st| st.ntfy_url = Some("https://ntfy.sh/my-private-topic".into()))
            .unwrap();
        let (code, body) = s
            .invoke(
                "budget_resolve",
                &phone,
                json!({ "agentId": id, "choice": { "action": "stop" } }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(!body.to_string().contains("my-private-topic"), "{body}");
        assert_eq!(body["ntfyUrl"], crate::commands::MASKED);
        s.stop().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_retried_create_or_prompt_runs_once() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let first = mock_agent(&s, &phone, Some("k1")).await;
        let again = mock_agent(&s, &phone, Some("k1")).await;
        assert_eq!(
            first["id"], again["id"],
            "a retried create is not a second agent"
        );
        let other = mock_agent(&s, &phone, Some("k2")).await;
        assert_ne!(first["id"], other["id"]);
        assert_eq!(s.core.agents().unwrap().len(), 2);

        let id = first["id"].as_str().unwrap().to_string();
        let marker = "MARKER-only-once";
        let count = || {
            let items = serde_json::to_string(&s.core.items(&id).unwrap()).unwrap();
            // Queued behind the running turn, or in the timeline (the title also quotes it).
            let queue = serde_json::to_string(&s.core.agent(&id).unwrap().queue).unwrap();
            items.matches(marker).count() + queue.matches(marker).count()
        };
        let prompt = json!({
            "agentId": id,
            "text": marker,
            "deliver": false,
            "idempotencyKey": "p1",
        });
        for _ in 0..2 {
            let (code, body) = s.invoke("send_prompt", &phone, prompt.clone()).await;
            assert_eq!(code, 200, "{body}");
        }
        assert_eq!(count(), 1);
        // Without a key nothing is deduplicated (the desktop window never sends one).
        let (code, _) = s
            .invoke(
                "send_prompt",
                &phone,
                json!({ "agentId": id, "text": marker, "deliver": false }),
            )
            .await;
        assert_eq!(code, 200);
        assert_eq!(count(), 2);
        s.stop().await;
    }
}
