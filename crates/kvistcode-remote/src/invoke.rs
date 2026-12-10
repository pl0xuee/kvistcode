//! `POST /api/invoke/{command}`: the desktop app's commands over HTTP, for the desktop web
//! app the headless server serves (apps/desktop built with `--mode server`). The body is the
//! same JSON object the window passes to Tauri's `invoke`; the answer is the command's result
//! as JSON (`null` for none), or `{"error": ...}`.
//!
//! Deny by default: only the commands in [`SERVED`] exist here, each with the device level it
//! needs. Share links (viewers) can't call any of them, not even reads. Errors are redacted
//! (`ApiError`), and results that could carry secrets are masked before they leave
//! (`AppState::mask_secrets`). `GET /api/invoke` tells the web app what it may call.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use kvistcode_core::{Attachment, CreateAgentRequest};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::commands;
use crate::{check_images, clean_group_id, ApiError, Ctx, Remote, Scope};

/// What a paired device may do with the desktop web app. Chosen when pairing:
/// `kvistcode-server --pair` makes a `phone` device, `--pair --full` a `full` one.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeviceLevel {
    /// What the phone app can do: run and answer agents, nothing that changes how this
    /// machine runs programs.
    #[default]
    Phone,
    /// Everything the desktop app can do, including commands that run programs of the
    /// user's choosing or change secrets (none of those are served yet).
    Full,
}

use DeviceLevel::{Full, Phone};

/// Every command served, and the level it needs. A command not listed here is a 404,
/// whatever the desktop app registers. Keep in sync with `scripts/web_commands.tsv`
/// (`scripts/check_contract.py` compares them).
pub(crate) const SERVED: &[(&str, DeviceLevel)] = &[
    ("get_state", Phone),
    ("take_pending_navigation", Phone),
    ("list_items", Phone),
    ("workflow_progress", Phone),
    ("background_tasks", Phone),
    ("search_conversations", Phone),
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

/// The commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &["create_agent", "send_prompt"];

/// A stand-in for the full-only commands Phase 1 adds, so the refusal path is tested now.
#[cfg(test)]
const TEST_ONLY: &[(&str, DeviceLevel)] = &[("test_full_only", Full)];

fn required_level(command: &str) -> Option<DeviceLevel> {
    let found = SERVED.iter().find(|(name, _)| *name == command);
    #[cfg(test)]
    let found = found.or_else(|| TEST_ONLY.iter().find(|(name, _)| *name == command));
    found.map(|(_, level)| *level)
}

fn not_served() -> ApiError {
    ApiError(
        StatusCode::NOT_FOUND,
        "That isn't available in the web app yet.".into(),
    )
}

/// The paired device behind a request, refusing share links.
fn device(c: &Ctx, peer: &SocketAddr, headers: &HeaderMap) -> Result<DeviceLevel, ApiError> {
    let (scope, token) = c.remote.authorize(c.epoch, peer.ip(), headers)?;
    if let Scope::Viewer(_) = scope {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "This is a read-only link.".into(),
        ));
    }
    Ok(c.remote.device_level(&token).unwrap_or_default())
}

/// `GET /api/invoke`: this device's level and every served command with the level it needs.
pub(crate) async fn list(
    State(c): State<Ctx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let level = device(&c, &peer, &headers)?;
    let commands: serde_json::Map<String, Value> = SERVED
        .iter()
        .map(|(name, level)| (name.to_string(), json!(level)))
        .collect();
    Ok(Json(json!({ "level": level, "commands": commands })))
}

/// `POST /api/invoke/{command}`.
pub(crate) async fn invoke(
    State(c): State<Ctx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(command): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let level = device(&c, &peer, &headers)?;
    let required = required_level(&command).ok_or_else(not_served)?;
    if required == Full && level != Full {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "This needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link.".into(),
        ));
    }
    let args: Value = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "The arguments aren't JSON.".into()))?
    };
    if !args.is_object() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "The arguments must be a JSON object.".into(),
        ));
    }
    dispatch(&c.remote, &command, args).await.map(Json)
}

/// Reads a command's arguments (camelCase keys, as Tauri passes them).
fn args<T: DeserializeOwned>(v: Value) -> Result<T, ApiError> {
    serde_json::from_value(v).map_err(|e| {
        // serde may quote the offending value: it could be anything the client sent.
        let msg =
            kvistcode_core::redact::redact_secrets(&format!("Invalid arguments: {e}")).into_owned();
        ApiError(StatusCode::BAD_REQUEST, msg)
    })
}

fn to_json<T: Serialize>(v: T) -> Result<Value, ApiError> {
    serde_json::to_value(v).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

const UNIT: Value = Value::Null;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentArg {
    agent_id: String,
}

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
struct SearchArgs {
    query: String,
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

/// Runs a served command. Each arm only parses arguments and calls the shared function;
/// anything the window may do that a browser must not stays out of the arms.
async fn dispatch(remote: &Arc<Remote>, command: &str, a: Value) -> Result<Value, ApiError> {
    let core = remote.core();
    match command {
        "get_state" => {
            let mut state = commands::get_state(&core, &remote.providers, &remote.version).await?;
            state.mask_secrets();
            to_json(state)
        }
        // Where a cold start of the desktop app asked to go: never anywhere here.
        "take_pending_navigation" => Ok(Value::Null),
        "list_items" => {
            let a: ListItemsArgs = args(a)?;
            to_json(commands::list_items(&core, a.agent_id, a.before_seq, a.limit).await?)
        }
        "workflow_progress" => {
            let a: WorkflowArgs = args(a)?;
            to_json(commands::workflow_progress(&core, a.agent_id, a.tool_call_id).await?)
        }
        "background_tasks" => {
            let a: AgentArg = args(a)?;
            to_json(commands::background_tasks(&core, a.agent_id).await?)
        }
        "search_conversations" => {
            let a: SearchArgs = args(a)?;
            to_json(commands::search_conversations(&core, a.query).await?)
        }
        "create_agent" => {
            let CreateArgs { mut req } = args(a)?;
            // The same limits as the phone app's `POST /api/agents`.
            check_images(&req.attachments)?;
            req.group_id = clean_group_id(req.group_id);
            to_json(commands::create_agent(&core, req).await?)
        }
        "send_prompt" => {
            let a: PromptArgs = args(a)?;
            check_images(a.attachments.as_deref().unwrap_or_default())?;
            commands::send_prompt(&core, &a.agent_id, &a.text, a.attachments, a.deliver).await?;
            Ok(UNIT)
        }
        "cancel_turn" => {
            let a: AgentArg = args(a)?;
            commands::cancel_turn(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "remove_queued" => {
            let a: QueuedArgs = args(a)?;
            to_json(commands::remove_queued(&core, &a.agent_id, &a.queued_id)?)
        }
        "send_queued_now" => {
            let a: QueuedArgs = args(a)?;
            commands::send_queued_now(&core, &a.agent_id, &a.queued_id, a.interrupt).await?;
            Ok(UNIT)
        }
        "resume_queue" => {
            let a: AgentArg = args(a)?;
            commands::resume_queue(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "clear_queue" => {
            let a: AgentArg = args(a)?;
            to_json(commands::clear_queue(&core, &a.agent_id)?)
        }
        "respond_permission" => {
            let a: PermissionArgs = args(a)?;
            commands::respond_permission(&core, &a.agent_id, &a.request_id, &a.option_id).await?;
            Ok(UNIT)
        }
        "answer_question" => {
            let a: QuestionArgs = args(a)?;
            commands::answer_question(&core, &a.agent_id, &a.request_id, a.answers).await?;
            Ok(UNIT)
        }
        "resume_agent" => {
            let a: ResumeArgs = args(a)?;
            commands::resume_agent(&core, &a.agent_id, a.auto_continue).await?;
            Ok(UNIT)
        }
        "stop_agent" => {
            let a: AgentArg = args(a)?;
            commands::stop_agent(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "delete_agent" => {
            let a: DeleteArgs = args(a)?;
            commands::delete_agent(&core, &a.agent_id, a.remove_worktree, a.force).await?;
            Ok(UNIT)
        }
        "rename_agent" => {
            let a: RenameArgs = args(a)?;
            commands::rename_agent(&core, &a.agent_id, &a.title)?;
            Ok(UNIT)
        }
        "archive_agent" => {
            let a: ArchiveArgs = args(a)?;
            commands::archive_agent(&core, &a.agent_id, a.archived)?;
            Ok(UNIT)
        }
        "mark_read" => {
            let a: AgentArg = args(a)?;
            commands::mark_read(&core, &a.agent_id)?;
            Ok(UNIT)
        }
        #[cfg(test)]
        "test_full_only" => Ok(json!("ran")),
        _ => Err(not_served()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_served_command_is_listed_once() {
        let mut names: Vec<&str> = SERVED.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "a command is listed twice");
        for upload in UPLOADS {
            assert!(
                names.contains(upload),
                "{upload} takes uploads but isn't served"
            );
        }
    }

    #[test]
    fn device_levels_read_and_default() {
        assert_eq!(DeviceLevel::default(), Phone);
        assert_eq!(serde_json::to_value(Full).unwrap(), json!("full"));
        assert_eq!(
            serde_json::from_value::<DeviceLevel>(json!("phone")).unwrap(),
            Phone
        );
    }
}
