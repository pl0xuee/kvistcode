//! The desktop app's commands as plain functions over `Core`, shared by the Tauri shell
//! (`apps/desktop/src-tauri/src/commands.rs` keeps thin `#[tauri::command]` wrappers) and the
//! headless server's `POST /api/invoke/{command}` (see `invoke`). Names and argument names
//! mirror apps/desktop/src/lib/api.ts.
//!
//! Nothing here knows about a window or HTTP: transport concerns (who may call what, what
//! must be hidden before it leaves the machine) belong to the caller.

use std::path::PathBuf;

use anyhow::Result;
use kvistcode_core::{
    providers, Account, Agent, Attachment, Core, CreateAgentRequest, ProviderInfo, SearchResults,
    Settings, TimelineItem,
};
use serde::Serialize;
use tracing::warn;

use crate::ops::remember_project;

/// What the window loads at start (`get_state`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub agents: Vec<Agent>,
    pub accounts: Vec<Account>,
    pub providers: Vec<ProviderInfo>,
    pub settings: Settings,
    /// The revision of `settings` (see `update_settings`).
    pub settings_revision: u64,
    pub version: String,
    pub platform: &'static str,
}

/// What replaces a secret value in settings sent over the network. Phase 1's settings save
/// must keep the stored value wherever it gets this back.
pub const MASKED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

impl AppState {
    /// Hides what must not leave the machine: secret values in the settings, and passwords in
    /// local model server addresses. API keys never are in here (they stay in the keychain).
    pub fn mask_secrets(&mut self) {
        mask_settings(&mut self.settings);
        for account in &mut self.accounts {
            if let Some(local) = account.local.as_mut() {
                local.base_url =
                    kvistcode_core::redact::redact_secrets(&local.base_url).into_owned();
            }
        }
    }
}

/// Replaces every secret value in `settings` with [`MASKED`]: MCP server environment and
/// header values, custom agent environment values, alert webhook URLs and the ntfy topic URL.
/// Names (keys) stay, so the settings screen can still list them.
pub fn mask_settings(settings: &mut Settings) {
    let mask = |v: &mut String| {
        if !v.is_empty() {
            *v = MASKED.to_string();
        }
    };
    for server in &mut settings.mcp_servers {
        server.env.iter_mut().for_each(|kv| mask(&mut kv.value));
        server.headers.iter_mut().for_each(|kv| mask(&mut kv.value));
    }
    for agent in &mut settings.custom_agents {
        agent.env.iter_mut().for_each(|kv| mask(&mut kv.value));
    }
    for target in &mut settings.alert_targets {
        mask(&mut target.url);
    }
    if let Some(url) = settings.ntfy_url.as_mut() {
        mask(url);
    }
}

pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// The last `providers::detect()` result, detecting on first use. Concurrent callers wait for
/// the same detection instead of racing.
pub struct ProviderCache {
    data_dir: PathBuf,
    cache: tokio::sync::Mutex<Option<Vec<ProviderInfo>>>,
}

impl ProviderCache {
    pub fn new(data_dir: PathBuf) -> Self {
        ProviderCache {
            data_dir,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    /// Cached detection result, detecting on first use.
    pub async fn get(&self) -> Vec<ProviderInfo> {
        let mut cache = self.cache.lock().await;
        if let Some(p) = cache.as_ref() {
            return p.clone();
        }
        let detected = providers::detect(&self.data_dir).await;
        *cache = Some(detected.clone());
        detected
    }

    /// Re-runs detection (after installs, or when the user asks).
    pub async fn refresh(&self) -> Vec<ProviderInfo> {
        let mut cache = self.cache.lock().await;
        let detected = providers::detect(&self.data_dir).await;
        *cache = Some(detected.clone());
        detected
    }

    /// Takes a detection someone else ran (a `ProvidersChanged` event). Skipped while a
    /// detection holds the lock: that one is about to store a result as fresh.
    pub fn set(&self, providers: Vec<ProviderInfo>) {
        if let Ok(mut cache) = self.cache.try_lock() {
            *cache = Some(providers);
        }
    }
}

// ---- state -------------------------------------------------------------------

/// How long `get_state` waits for the provider check before answering without it.
const PROVIDERS_BOOT_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Everything the window loads at start. Detection runs every CLI's --version, which can be
/// slow: this doesn't wait for it past a short while (the host sends `ProvidersChanged` when
/// it ends). Unmasked: callers that send it off the machine call `AppState::mask_secrets`.
pub async fn get_state(core: &Core, providers: &ProviderCache, version: &str) -> Result<AppState> {
    let (settings, settings_revision) = core.settings_with_revision();
    Ok(AppState {
        agents: core.agents()?,
        accounts: core.accounts()?,
        providers: tokio::time::timeout(PROVIDERS_BOOT_WAIT, providers.get())
            .await
            .unwrap_or_default(),
        settings,
        settings_revision,
        version: version.to_string(),
        platform: platform(),
    })
}

/// Most items returned per page.
const MAX_PAGE: usize = 2000;

/// Runs blocking core work (database reads, file scans) off the async workers.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
}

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

/// Full-text search over every conversation, archived ones included, grouped by agent.
pub async fn search_conversations(core: &Core, query: String) -> Result<SearchResults> {
    let core = core.clone();
    blocking(move || core.search_conversations(&query)).await
}

// ---- agents ------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;
    use kvistcode_core::{AlertTarget, CustomAgent, KeyValue, McpServer};

    #[test]
    fn masking_hides_every_secret_value_but_keeps_the_names() {
        let kv = |k: &str, v: &str| KeyValue {
            name: k.into(),
            value: v.into(),
        };
        let mut s = Settings {
            ntfy_url: Some("https://ntfy.sh/my-private-topic".into()),
            ..Settings::default()
        };
        s.mcp_servers.push(McpServer {
            env: vec![kv("TOKEN", "sk-live-123"), kv("EMPTY", "")],
            headers: vec![kv("Authorization", "Bearer abc")],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.custom_agents.push(CustomAgent {
            env: vec![kv("API_KEY", "xyz")],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.alert_targets.push(AlertTarget {
            url: "https://hooks.slack.com/services/T/B/secret".into(),
            ..AlertTarget::default()
        });
        mask_settings(&mut s);
        let json = serde_json::to_string(&s).unwrap();
        for secret in [
            "sk-live-123",
            "Bearer abc",
            "xyz",
            "hooks.slack.com",
            "my-private-topic",
        ] {
            assert!(!json.contains(secret), "{secret} leaked: {json}");
        }
        assert_eq!(s.mcp_servers[0].env[0].name, "TOKEN");
        assert_eq!(s.mcp_servers[0].env[0].value, MASKED);
        assert_eq!(
            s.mcp_servers[0].env[1].value, "",
            "an empty value stays empty"
        );
        assert_eq!(s.custom_agents[0].env[0].name, "API_KEY");
    }
}
