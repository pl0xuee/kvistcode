//! Chunk F: automation and history. Schedules, triggers, conversation search, sessions
//! started in a terminal, diagnostics and the board.

pub mod diagnostics;

use std::sync::atomic::Ordering;

use anyhow::{anyhow, bail, Result};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use kvistcode_core::board::BoardCard;
use kvistcode_core::external_sessions::{ExternalSession, ImportRequest};
use kvistcode_core::triggers::{Trigger, TriggerSource};
use kvistcode_core::{Agent, Core, KvistcodeEvent, Provider, Schedule, SearchResults};
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use super::{blocking, MASKED};
use crate::invoke::DeviceLevel::{Full, Phone};
use crate::invoke::{args, not_served, to_json, Answer, Call, DeviceLevel, Served, UNIT};
use crate::ops::remember_project;
use crate::triggers::{engine, TriggersView, WebhookInfo, WebhookStatus};
use crate::{Ctx, Remote};

/// Full-text search over every conversation, archived ones included, grouped by agent.
pub async fn search_conversations(core: &Core, query: String) -> Result<SearchResults> {
    let core = core.clone();
    blocking(move || core.search_conversations(&query)).await
}

// ---- schedules -------------------------------------------------------------------

pub fn list_schedules(core: &Core) -> Result<Vec<Schedule>> {
    core.schedules()
}

pub fn save_schedule(core: &Core, schedule: Schedule) -> Result<Schedule> {
    core.save_schedule(schedule)
}

pub fn delete_schedule(core: &Core, schedule_id: &str) -> Result<()> {
    core.delete_schedule(schedule_id)
}

pub async fn run_schedule(core: &Core, schedule_id: &str) -> Result<Agent> {
    core.run_schedule(schedule_id).await
}

// ---- event triggers (the engine lives in `crate::triggers`) -----------------------

pub fn list_triggers(core: &Core) -> TriggersView {
    engine(core).view()
}

pub fn save_trigger(core: &Core, trigger: Trigger) -> Result<Trigger> {
    let account = core.account(&trigger.account_id)?;
    if account.provider != trigger.provider {
        bail!("That account belongs to a different provider");
    }
    if trigger.provider == Provider::Custom && trigger.custom_agent_id.is_none() {
        bail!("Choose a custom agent");
    }
    let eng = engine(core);
    let saved = eng.store.save(trigger)?;
    eng.wake.notify_one();
    Ok(saved)
}

pub fn delete_trigger(core: &Core, trigger_id: &str) {
    let eng = engine(core);
    eng.store.delete(trigger_id);
    eng.wake.notify_one();
}

/// The Test button: a made-up event, run now whether or not the trigger is enabled.
pub async fn test_trigger(core: &Core, trigger_id: &str) -> Result<Agent> {
    engine(core).test(trigger_id).await
}

/// Turns the webhook listener on or off (and moves it to `port`).
pub async fn set_trigger_webhook(
    core: &Core,
    enabled: bool,
    port: Option<u16>,
) -> Result<WebhookStatus> {
    let eng = engine(core);
    // Same loopback address: the listener that starts first would take the other's port.
    if enabled {
        let settings = core.settings()?;
        let p = port.unwrap_or(eng.store.webhook_config().1);
        if p == settings.remote.port {
            bail!("Port {p} is the remote control port; choose another for webhooks");
        }
        if settings.local_mcp.enabled && p == settings.local_mcp.port {
            bail!("Port {p} is the local MCP server's port; choose another for webhooks");
        }
    }
    eng.store.set_webhook_config(enabled, port)?;
    // A port that is taken shows up in the status, not as a failed save.
    let _ = eng.apply_listener().await;
    Ok(eng.view().webhook)
}

/// What the user pastes into the sending service. `reachable_at`: the address senders reach
/// this server at (see `hook_base`); `None` for the listener on this computer.
pub fn trigger_webhook_info(
    core: &Core,
    trigger_id: &str,
    reachable_at: Option<&str>,
) -> Result<WebhookInfo> {
    let eng = engine(core);
    let t = eng
        .store
        .get(trigger_id)
        .filter(|t| t.source == TriggerSource::Webhook)
        .ok_or_else(|| anyhow!("Trigger not found"))?;
    let secret = eng
        .store
        .secret(&t.id)
        .ok_or_else(|| anyhow!("The webhook secret is missing; regenerate it"))?;
    let url = match reachable_at {
        Some(base) => format!("{}/hook/{}", base.trim_end_matches('/'), t.path_token),
        None => {
            let (_, port) = eng.store.webhook_config();
            format!("http://127.0.0.1:{port}/hook/{}", t.path_token)
        }
    };
    Ok(WebhookInfo {
        url,
        secret,
        auth: t.auth,
    })
}

/// New URL token and secret for a webhook trigger (the old ones stop working).
pub fn regenerate_trigger_webhook(core: &Core, trigger_id: &str) -> Result<Trigger> {
    engine(core).store.regenerate_webhook(trigger_id)
}

// ---- the project board -------------------------------------------------------------

pub fn board_cards(core: &Core, project_path: &str) -> Result<Vec<BoardCard>> {
    core.board_cards(project_path)
}

pub fn add_board_card(
    core: &Core,
    project_path: &str,
    title: &str,
    notes: &str,
) -> Result<BoardCard> {
    core.add_board_card(project_path, title, notes)
}

pub fn update_board_card(core: &Core, id: &str, title: &str, notes: &str) -> Result<()> {
    core.update_board_card(id, title, notes)
}

pub fn delete_board_card(core: &Core, id: &str) -> Result<()> {
    core.delete_board_card(id)
}

// ---- sessions started in a terminal ------------------------------------------------

/// Terminal sessions (Claude Code, Codex) started in this project, newest first.
pub async fn list_external_sessions(
    core: &Core,
    provider: Provider,
    project_path: String,
) -> Result<Vec<ExternalSession>> {
    let core = core.clone();
    blocking(move || Ok(core.list_external_sessions(provider, &project_path))).await
}

/// Starts an agent that continues a session from a terminal.
pub async fn import_external_session(core: &Core, req: ImportRequest) -> Result<Agent> {
    let agent = core.import_external_session(req).await?;
    if let Err(e) = remember_project(core, &agent.project_path) {
        warn!("could not update recent projects: {e:#}");
    }
    Ok(agent)
}

// ---- webhooks at the server's own address ------------------------------------------

/// Where webhook senders reach the headless server when it listens beyond this computer: its
/// LAN address, or its Tailscale URL. `None` in the desktop app and for a server on this
/// computer only (senders then use the listener on 127.0.0.1, through a tunnel).
fn hook_base(remote: &Remote) -> Option<String> {
    let running = remote
        .running
        .lock()
        .as_ref()
        .map(|r| (r.addr, r.settings.tailscale, r.tls.is_some()));
    reachable_base(remote.headless.load(Ordering::SeqCst), running, || {
        remote.tailscale_url()
    })
}

/// [`hook_base`] for a server that runs at `running` (its address, whether Tailscale is on,
/// and whether it speaks HTTPS): the Tailscale URL once ready, a non-loopback address, or
/// nothing.
fn reachable_base(
    headless: bool,
    running: Option<(std::net::SocketAddr, bool, bool)>,
    tailscale_url: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if !headless {
        return None;
    }
    let (addr, tailscale, tls) = running?;
    if tailscale {
        return tailscale_url();
    }
    // With HTTPS on, the server refuses plain HTTP posts.
    let scheme = if tls { "https" } else { "http" };
    (!addr.ip().is_loopback()).then(|| format!("{scheme}://{addr}"))
}

/// `POST /hook/{token}` on the headless server's own port, so a webhook URL works at the
/// address the server is reached at (LAN or Tailscale). The same checks as the listener (URL
/// token, then signature or bearer secret, dedupe, daily cap), and only while the user has
/// the webhook listener turned on. Never in the desktop app: its listener stays on 127.0.0.1.
/// Outside the API guard: `crate::triggers::hook` reads the body itself, with a size cap and
/// a short timeout, and only after the checks here (nothing is read for a 404).
pub(crate) fn hook_route() -> axum::routing::MethodRouter<Ctx> {
    axum::routing::post(server_hook)
}

async fn server_hook(
    State(c): State<Ctx>,
    UrlPath(token): UrlPath<String>,
    req: axum::extract::Request,
) -> (StatusCode, &'static str) {
    if !c.remote.headless.load(Ordering::SeqCst) {
        return (StatusCode::NOT_FOUND, "not found");
    }
    let eng = engine(&c.remote.core());
    if !eng.store.webhook_config().0 {
        return (StatusCode::NOT_FOUND, "not found");
    }
    crate::triggers::hook(State(eng), UrlPath(token), req).await
}

// ---- storage (Settings → Storage) -----------------------------------------------

/// What agents' worktrees and Kvistcode's own data take, and how full the disk is.
pub async fn storage_report(core: &Core) -> Result<kvistcode_core::storage::StorageReport> {
    core.storage_report().await
}

/// Removes build output from the given agents' worktrees (every idle agent's when None).
pub async fn clean_build_files(
    core: &Core,
    agent_ids: Option<Vec<String>>,
) -> Result<kvistcode_core::storage::CleanResult> {
    core.clean_build_files(agent_ids).await
}

/// Removes the temp files of every agent that isn't running.
pub async fn clear_temp_files(core: &Core) -> Result<kvistcode_core::storage::CleanResult> {
    core.clear_temp_files().await
}

/// Deletes a worktree folder no agent uses. Bytes freed.
pub async fn remove_leftover_worktree(core: &Core, path: &str) -> Result<u64> {
    core.remove_leftover_worktree(path).await
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("search_conversations", Phone),
    ("list_schedules", Phone),
    ("save_schedule", Phone),
    ("delete_schedule", Phone),
    ("run_schedule", Phone),
    ("list_triggers", Phone),
    ("save_trigger", Phone),
    ("delete_trigger", Phone),
    ("test_trigger", Phone),
    ("set_trigger_webhook", Full),
    ("trigger_webhook_info", Full),
    ("regenerate_trigger_webhook", Full),
    ("board_cards", Phone),
    ("add_board_card", Phone),
    ("update_board_card", Phone),
    ("delete_board_card", Phone),
    ("list_external_sessions", Phone),
    ("import_external_session", Phone),
    ("diagnostics", Phone),
    ("server_status", Phone),
    ("storage_report", Full),
    ("clean_build_files", Full),
    ("clear_temp_files", Full),
    ("remove_leftover_worktree", Full),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CleanArgs {
    #[serde(default)]
    agent_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct LeftoverArgs {
    path: String,
}

#[derive(Deserialize)]
struct ScheduleArgs {
    schedule: Schedule,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleIdArgs {
    schedule_id: String,
}

#[derive(Deserialize)]
struct TriggerArgs {
    trigger: Trigger,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TriggerIdArgs {
    trigger_id: String,
}

#[derive(Deserialize)]
struct WebhookArgs {
    enabled: bool,
    port: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectArgs {
    project_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddCardArgs {
    project_path: String,
    title: String,
    notes: String,
}

#[derive(Deserialize)]
struct CardArgs {
    id: String,
    title: String,
    notes: String,
}

#[derive(Deserialize)]
struct CardIdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalArgs {
    provider: Provider,
    project_path: String,
}

#[derive(Deserialize)]
struct ImportArgs {
    req: ImportRequest,
}

/// A trigger's URL token is part of its webhook address: `phone` devices never see it.
fn mask_trigger(level: DeviceLevel, t: &mut Trigger) {
    if level != Full && !t.path_token.is_empty() {
        t.path_token = MASKED.to_string();
    }
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        "search_conversations" => {
            let a: SearchArgs = args(a)?;
            to_json(search_conversations(&core, a.query).await?)
        }
        "storage_report" => to_json(storage_report(&core).await?),
        "clean_build_files" => {
            let a: CleanArgs = args(a)?;
            to_json(clean_build_files(&core, a.agent_ids).await?)
        }
        "clear_temp_files" => to_json(clear_temp_files(&core).await?),
        "remove_leftover_worktree" => {
            let a: LeftoverArgs = args(a)?;
            to_json(remove_leftover_worktree(&core, &a.path).await?)
        }
        "list_schedules" => to_json(list_schedules(&core)?),
        "save_schedule" => {
            let a: ScheduleArgs = args(a)?;
            to_json(save_schedule(&core, a.schedule)?)
        }
        "delete_schedule" => {
            let a: ScheduleIdArgs = args(a)?;
            delete_schedule(&core, &a.schedule_id)?;
            Ok(UNIT)
        }
        "run_schedule" => {
            let a: ScheduleIdArgs = args(a)?;
            to_json(run_schedule(&core, &a.schedule_id).await?)
        }
        "list_triggers" => {
            let mut view = list_triggers(&core);
            view.triggers
                .iter_mut()
                .for_each(|t| mask_trigger(call.level, t));
            view.webhook.reachable_at = hook_base(call.remote);
            to_json(view)
        }
        "save_trigger" => {
            let a: TriggerArgs = args(a)?;
            let mut saved = save_trigger(&core, a.trigger)?;
            mask_trigger(call.level, &mut saved);
            to_json(saved)
        }
        "delete_trigger" => {
            let a: TriggerIdArgs = args(a)?;
            delete_trigger(&core, &a.trigger_id);
            Ok(UNIT)
        }
        "test_trigger" => {
            let a: TriggerIdArgs = args(a)?;
            to_json(test_trigger(&core, &a.trigger_id).await?)
        }
        "set_trigger_webhook" => {
            let a: WebhookArgs = args(a)?;
            let mut status = set_trigger_webhook(&core, a.enabled, a.port).await?;
            status.reachable_at = hook_base(call.remote);
            to_json(status)
        }
        "trigger_webhook_info" => {
            let a: TriggerIdArgs = args(a)?;
            let base = hook_base(call.remote);
            to_json(trigger_webhook_info(&core, &a.trigger_id, base.as_deref())?)
        }
        "regenerate_trigger_webhook" => {
            let a: TriggerIdArgs = args(a)?;
            to_json(regenerate_trigger_webhook(&core, &a.trigger_id)?)
        }
        "board_cards" => {
            let a: ProjectArgs = args(a)?;
            to_json(board_cards(&core, &a.project_path)?)
        }
        "add_board_card" => {
            let a: AddCardArgs = args(a)?;
            to_json(add_board_card(&core, &a.project_path, &a.title, &a.notes)?)
        }
        "update_board_card" => {
            let a: CardArgs = args(a)?;
            update_board_card(&core, &a.id, &a.title, &a.notes)?;
            Ok(UNIT)
        }
        "delete_board_card" => {
            let a: CardIdArgs = args(a)?;
            delete_board_card(&core, &a.id)?;
            Ok(UNIT)
        }
        "list_external_sessions" => {
            let a: ExternalArgs = args(a)?;
            to_json(list_external_sessions(&core, a.provider, a.project_path).await?)
        }
        "import_external_session" => {
            let a: ImportArgs = args(a)?;
            to_json(import_external_session(&core, a.req).await?)
        }
        "diagnostics" => {
            let remote = call.remote;
            let providers = remote.providers.get().await;
            let headless = remote.headless.load(Ordering::SeqCst);
            let mut host = "Runs as: kvistcode-server (headless, no window)".to_string();
            if headless {
                let status = blocking({
                    let remote = remote.clone();
                    move || Ok(remote.server_status())
                })
                .await?;
                host.push('\n');
                host.push_str(status.render(false, kvistcode_core::now_ms()).trim_end());
            }
            to_json(
                diagnostics::report_for(&core, providers, &remote.version, host, headless).await?,
            )
        }
        "server_status" => {
            let remote = call.remote;
            if !remote.headless.load(Ordering::SeqCst) {
                return Err(crate::ApiError(
                    StatusCode::NOT_FOUND,
                    "Only kvistcode-server has a server status.".into(),
                ));
            }
            let remote = remote.clone();
            to_json(blocking(move || Ok(remote.server_status())).await?)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::ScheduleUpdated { .. } | KvistcodeEvent::ScheduleRemoved { .. } => {
            serde_json::to_string(event).ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::invoke_tests::Running;
    use crate::DeviceLevel;

    #[tokio::test(flavor = "multi_thread")]
    async fn search_is_served_to_phone_devices_and_reads_its_arguments() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s
            .invoke("search_conversations", &phone, json!({ "query": "hello" }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(body["groups"].as_array().is_some_and(|g| g.is_empty()));
        let (code, _) = s.invoke("search_conversations", &phone, json!({})).await;
        assert_eq!(code, 400, "the query is required");
        s.stop().await;
    }

    /// A Claude account and a project folder inside the test's own temp dir.
    async fn account_and_project(s: &Running) -> (String, String) {
        let account = s
            .core
            .create_account(kvistcode_core::CreateAccountRequest {
                provider: kvistcode_core::Provider::Claude,
                name: "Work".into(),
                color: "#4FC3F7".into(),
                auth_kind: kvistcode_core::AuthKind::Default,
                api_key: None,
                local: None,
            })
            .await
            .unwrap();
        let project = s.dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        (account.id, project.to_string_lossy().into_owned())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn full_only_commands_refuse_phones_and_share_links_get_nothing() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let share = s.share();
        for command in [
            "set_trigger_webhook",
            "trigger_webhook_info",
            "regenerate_trigger_webhook",
        ] {
            let (code, body) = s.invoke(command, &phone, json!({ "triggerId": "x" })).await;
            assert_eq!(code, 403, "{command}: {body}");
            assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        }
        for command in [
            "list_schedules",
            "list_triggers",
            "board_cards",
            "diagnostics",
            "list_external_sessions",
        ] {
            let (code, _) = s.invoke(command, &share, json!({})).await;
            assert_eq!(code, 403, "a read-only link can't call {command}");
        }
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn schedules_work_and_phones_may_turn_on_auto_approval() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let (account_id, project) = account_and_project(&s).await;
        let schedule = |id: &str, mode: Value| {
            json!({ "schedule": {
                "id": id, "name": "Nightly", "enabled": true, "provider": "claude",
                "accountId": account_id, "projectPath": project, "prompt": "Check the build",
                "worktree": false, "time": "09:30", "days": [], "lastRunAt": null,
                "lastAgentId": null, "permissionMode": mode,
            }})
        };

        // A phone may turn auto-approval on, like any agent mode.
        let (code, body) = s
            .invoke("save_schedule", &phone, schedule("", json!("ask")))
            .await;
        assert_eq!(code, 200, "{body}");
        let asking = body["id"].as_str().unwrap().to_string();
        let (code, body) = s
            .invoke("save_schedule", &phone, schedule(&asking, json!("auto")))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["permissionMode"], "auto");
        let (code, body) = s
            .invoke("save_schedule", &phone, schedule(&asking, json!("ask")))
            .await;
        assert_eq!(code, 200, "{body}");

        let (code, body) = s
            .invoke("save_schedule", &phone, schedule("", json!("auto")))
            .await;
        assert_eq!(code, 200, "{body}");
        let auto = body["id"].as_str().unwrap().to_string();
        // And repoint an auto one at another folder and prompt.
        let elsewhere = s.dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let mut moved = schedule(&auto, json!("auto"));
        moved["schedule"]["projectPath"] = json!(elsewhere.to_string_lossy());
        moved["schedule"]["prompt"] = json!("Clean up");
        let (code, body) = s.invoke("save_schedule", &phone, moved).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(
            (&body["permissionMode"], &body["prompt"]),
            (&json!("auto"), &json!("Clean up"))
        );
        let (code, body) = s
            .invoke("save_schedule", &full, schedule(&auto, json!("auto")))
            .await;
        assert_eq!(code, 200, "{body}");

        let (code, body) = s.invoke("list_schedules", &phone, json!({})).await;
        assert_eq!(code, 200);
        assert_eq!(body.as_array().unwrap().len(), 2, "{body}");
        let (code, body) = s
            .invoke("run_schedule", &phone, json!({ "scheduleId": "missing" }))
            .await;
        assert!(code >= 400 && body["error"].is_string(), "{code} {body}");
        let (code, _) = s
            .invoke("delete_schedule", &phone, json!({ "scheduleId": asking }))
            .await;
        assert_eq!(code, 200);
        let (_, body) = s.invoke("list_schedules", &phone, json!({})).await;
        assert_eq!(body.as_array().unwrap().len(), 1);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_board_works_from_a_phone() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (_, project) = account_and_project(&s).await;
        let (code, card) = s
            .invoke(
                "add_board_card",
                &phone,
                json!({ "projectPath": project, "title": "Fix login", "notes": "the 2FA step" }),
            )
            .await;
        assert_eq!(code, 200, "{card}");
        let id = card["id"].as_str().unwrap().to_string();
        let (code, _) = s
            .invoke(
                "update_board_card",
                &phone,
                json!({ "id": id, "title": "Fix login now", "notes": "" }),
            )
            .await;
        assert_eq!(code, 200);
        let (_, cards) = s
            .invoke("board_cards", &phone, json!({ "projectPath": project }))
            .await;
        assert_eq!(cards[0]["title"], "Fix login now", "{cards}");
        let (code, _) = s
            .invoke("delete_board_card", &phone, json!({ "id": id }))
            .await;
        assert_eq!(code, 200);
        let (_, cards) = s
            .invoke("board_cards", &phone, json!({ "projectPath": project }))
            .await;
        assert_eq!(cards, json!([]));
        let (code, _) = s.invoke("board_cards", &phone, json!({})).await;
        assert_eq!(code, 400, "the project is required");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn external_sessions_read_their_arguments() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        // Only Claude Code and Codex keep sessions in the home folder: these never read it.
        let (code, body) = s
            .invoke(
                "list_external_sessions",
                &phone,
                json!({ "provider": "grok", "projectPath": "/nowhere" }),
            )
            .await;
        assert_eq!((code, body), (200, json!([])));
        let req = |provider: &str, session: &str| {
            json!({ "req": { "provider": provider, "accountId": "a", "projectPath": "/nowhere",
                "sessionId": session } })
        };
        let (code, body) = s
            .invoke("import_external_session", &phone, req("grok", "abc"))
            .await;
        assert_eq!(code, 400, "{body}");
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("Only Claude Code and Codex"));
        let (code, body) = s
            .invoke(
                "import_external_session",
                &phone,
                req("claude", "../../etc"),
            )
            .await;
        assert_eq!(code, 400, "{body}");
        let (code, _) = s
            .invoke(
                "list_external_sessions",
                &phone,
                json!({ "provider": "grok" }),
            )
            .await;
        assert_eq!(code, 400, "the project is required");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn diagnostics_leave_out_tokens_keys_and_pairing_data() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let pairing = uuid::Uuid::new_v4().simple().to_string();
        let anthropic = format!("sk-ant-api03-{}", "Q".repeat(40));
        s.core
            .update_settings(|st| {
                st.ntfy_url = Some("https://ntfy.sh/my-private-topic".into());
                st.alert_targets.push(kvistcode_core::AlertTarget {
                    url: "https://hooks.slack.com/services/T0/B0/slacksecret".into(),
                    ..Default::default()
                });
            })
            .unwrap();
        let logs = s.core.data_dir().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("kvistcode.log.2026-01-01"),
            format!(
                "INFO pair this browser: http://192.168.1.4:47821/#pair={pairing}\n\
                 INFO device {phone} and {full} connected\n\
                 WARN Authorization: Bearer {full}\n\
                 WARN key {anthropic}\n\
                 INFO webhook http://127.0.0.1:47830/hook/shorthooktoken accepted\n\
                 INFO agent started\n"
            ),
        )
        .unwrap();
        let (code, body) = s.invoke("diagnostics", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        let report = body.as_str().unwrap();
        assert!(report.starts_with("# Kvistcode diagnostics"), "{report}");
        assert!(report.contains("kvistcode-server (headless"), "{report}");
        assert!(
            report.contains("INFO agent started"),
            "the log is in: {report}"
        );
        for secret in [
            pairing.as_str(),
            phone.as_str(),
            full.as_str(),
            anthropic.as_str(),
            "shorthooktoken",
            "my-private-topic",
            "slacksecret",
            "hooks.slack.com",
        ] {
            assert!(!report.contains(secret), "{secret} leaked: {report}");
        }
        s.stop().await;
    }

    /// Triggers share one engine per process (`crate::triggers::engine`), bound to the first
    /// core that asks: everything that goes through it is in this one test.
    #[tokio::test(flavor = "multi_thread")]
    async fn triggers_mask_their_url_token_for_phones_and_take_webhooks_at_the_server() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let (account_id, project) = account_and_project(&s).await;
        let trigger = |id: &str, without_asking: bool| {
            json!({ "trigger": {
                "id": id, "name": "Alerts", "enabled": true, "source": "webhook",
                "provider": "claude", "accountId": account_id, "projectPath": project,
                "prompt": "Look into {{event}}", "worktree": false, "auth": "bearer",
                "runWithoutAsking": without_asking, "dailyCap": 5, "pathToken": "chosen",
            }})
        };

        let (code, saved) = s.invoke("save_trigger", &phone, trigger("", false)).await;
        assert_eq!(code, 200, "{saved}");
        assert_eq!(
            saved["pathToken"],
            super::MASKED,
            "phones never see the URL token"
        );
        let id = saved["id"].as_str().unwrap().to_string();
        // A phone may turn on running without asking, and repoint such a trigger.
        let (code, body) = s.invoke("save_trigger", &phone, trigger(&id, true)).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["runWithoutAsking"], true);
        let mut moved = trigger(&id, true);
        moved["trigger"]["prompt"] = json!("Fix {{event}}");
        let (code, body) = s.invoke("save_trigger", &phone, moved).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(
            (&body["runWithoutAsking"], &body["prompt"]),
            (&json!(true), &json!("Fix {{event}}"))
        );
        let (code, body) = s.invoke("save_trigger", &full, trigger(&id, true)).await;
        assert_eq!(code, 200, "{body}");

        let (code, view) = s.invoke("list_triggers", &phone, json!({})).await;
        assert_eq!(code, 200, "{view}");
        assert_eq!(view["triggers"][0]["pathToken"], super::MASKED);
        assert!(view["webhook"].get("reachableAt").is_none(), "{view}");
        assert_eq!(view["hidden"], 0, "no trigger from a newer version: {view}");
        let (_, view) = s.invoke("list_triggers", &full, json!({})).await;
        let token = view["triggers"][0]["pathToken"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(token.len() > 16 && token != "chosen" && token != super::MASKED);
        let (code, body) = s
            .invoke("test_trigger", &phone, json!({ "triggerId": "missing" }))
            .await;
        assert!(code >= 400 && body["error"].is_string(), "{code} {body}");

        // On this computer only: the listener's address, on 127.0.0.1.
        let (code, info) = s
            .invoke("trigger_webhook_info", &full, json!({ "triggerId": id }))
            .await;
        assert_eq!(code, 200, "{info}");
        let url = info["url"].as_str().unwrap();
        assert!(url.starts_with("http://127.0.0.1:") && url.ends_with(&format!("/hook/{token}")));
        let secret = info["secret"].as_str().unwrap().to_string();
        assert!(!secret.is_empty());

        // At the server's own port: never in the desktop app, only with the listener on.
        let hook = format!("{}/hook/{token}", s.base);
        s.remote.set_headless(false);
        let (code, _) = crate::invoke_tests::send("POST", hook.clone(), &secret, "{}").await;
        assert_eq!(code, 404, "not the headless server");
        s.remote.set_headless(true);
        let (code, _) = crate::invoke_tests::send("POST", hook.clone(), &secret, "{}").await;
        assert_eq!(code, 404, "the listener is off");
        let (code, status) = s
            .invoke(
                "set_trigger_webhook",
                &full,
                json!({ "enabled": true, "port": null }),
            )
            .await;
        assert_eq!(code, 200, "{status}");
        assert_eq!(status["enabled"], true);
        let (code, _) = crate::invoke_tests::send("POST", hook.clone(), "wrong", "{}").await;
        assert!(
            code == 401 || code == 403,
            "a wrong secret is refused: {code}"
        );
        let (code, _) = crate::invoke_tests::send(
            "POST",
            format!("{}/hook/not-a-token", s.base),
            &secret,
            "{}",
        )
        .await;
        assert_eq!(code, 404);
        // The folder is gone, so the agent it starts fails before anything runs.
        std::fs::remove_dir_all(&project).unwrap();
        let (code, _) =
            crate::invoke_tests::send("POST", hook.clone(), &secret, r#"{"text":"disk full"}"#)
                .await;
        assert_eq!(code, 202, "accepted at the server's address");

        // New ones: the old URL stops working.
        let (code, body) = s
            .invoke(
                "regenerate_trigger_webhook",
                &full,
                json!({ "triggerId": id }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert_ne!(body["pathToken"].as_str().unwrap(), token);
        let (code, _) = crate::invoke_tests::send("POST", hook, &secret, "{}").await;
        assert_eq!(code, 404);
        let (code, _) = s
            .invoke(
                "set_trigger_webhook",
                &full,
                json!({ "enabled": false, "port": null }),
            )
            .await;
        assert_eq!(code, 200);
        let (code, _) = s
            .invoke("delete_trigger", &phone, json!({ "triggerId": id }))
            .await;
        assert_eq!(code, 200);
        let (_, view) = s.invoke("list_triggers", &phone, json!({})).await;
        assert_eq!(view["triggers"], json!([]));
        s.stop().await;
    }

    #[test]
    fn webhooks_use_the_servers_address_beyond_this_computer() {
        use super::reachable_base;
        let lan: std::net::SocketAddr = "192.168.1.4:47821".parse().unwrap();
        let local: std::net::SocketAddr = "127.0.0.1:47821".parse().unwrap();
        let ts = || Some("https://box.tail1234.ts.net".to_string());
        assert_eq!(
            reachable_base(true, Some((lan, false, false)), ts).as_deref(),
            Some("http://192.168.1.4:47821")
        );
        assert_eq!(
            reachable_base(true, Some((local, true, false)), ts).as_deref(),
            Some("https://box.tail1234.ts.net")
        );
        assert_eq!(
            reachable_base(true, Some((local, true, false)), || None),
            None
        );
        assert_eq!(reachable_base(true, Some((local, false, false)), ts), None);
        assert_eq!(reachable_base(true, None, ts), None);
        assert_eq!(
            reachable_base(false, Some((lan, false, false)), ts),
            None,
            "the desktop app keeps its listener on 127.0.0.1"
        );
    }

    #[test]
    fn webhooks_use_https_when_the_server_speaks_it() {
        use super::reachable_base;
        let lan: std::net::SocketAddr = "192.168.1.4:47821".parse().unwrap();
        let ts = || Some("https://box.tail1234.ts.net".to_string());
        assert_eq!(
            reachable_base(true, Some((lan, false, true)), ts).as_deref(),
            Some("https://192.168.1.4:47821"),
            "a --lan --https server refuses plain HTTP posts"
        );
        assert_eq!(
            reachable_base(true, Some((lan, true, true)), ts).as_deref(),
            Some("https://box.tail1234.ts.net")
        );
    }

    /// The hook route is outside the API guard: it must answer without waiting for a body
    /// that never comes (a slow drip would hold a connection slot).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_hook_route_answers_without_waiting_for_the_body() {
        use std::io::{Read, Write};
        let s = Running::start().await;
        let addr = s.base.trim_start_matches("http://").to_string();
        let got = tokio::task::spawn_blocking(move || {
            let mut c = std::net::TcpStream::connect(&addr).unwrap();
            c.set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            write!(
                c,
                "POST /hook/whatever HTTP/1.1\r\nHost: {addr}\r\n\
                 Content-Type: application/json\r\nContent-Length: 60000\r\n\r\n{{"
            )
            .unwrap();
            let mut buf = [0u8; 256];
            let n = c.read(&mut buf).unwrap_or(0);
            String::from_utf8_lossy(&buf[..n]).into_owned()
        })
        .await
        .unwrap();
        assert!(got.starts_with("HTTP/1.1 404"), "{got:?}");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_server_status_counts_devices_and_stays_out_of_the_desktop_app() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let _full = s.device(DeviceLevel::Full);
        s.remote.set_server_run(crate::server_status::ServerRun {
            started_at: kvistcode_core::now_ms() - 90_000,
            last_restart: "Update from 1.0.0".into(),
        });
        let (code, status) = s.invoke("server_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{status}");
        assert_eq!(status["fullDevices"], 1);
        assert_eq!(status["phoneDevices"], 1);
        assert_eq!(status["lastRestart"], "Update from 1.0.0");
        assert!(status["uptimeSecs"].as_u64().unwrap() >= 90);
        // No updater (as with --no-tool-updates): updates read as off.
        assert!(status["autoUpdate"].is_null());
        // Diagnostics carry the same block, without the address.
        let (_, report) = s.invoke("diagnostics", &phone, json!({})).await;
        let report = report.as_str().unwrap();
        assert!(
            report.contains("Last start:   Update from 1.0.0"),
            "{report}"
        );
        assert!(!report.contains("Address:"), "{report}");
        let (code, _) = s.invoke("server_status", &s.share(), json!({})).await;
        assert_eq!(code, 403, "not for a read-only link");
        s.remote.set_headless(false);
        let (code, _) = s.invoke("server_status", &phone, json!({})).await;
        assert_eq!(code, 404, "the desktop app has no server status");
        s.stop().await;
    }
}
