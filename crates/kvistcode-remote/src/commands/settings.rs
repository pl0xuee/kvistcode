//! Chunk A: settings and onboarding (what the window loads at start, settings writes, the
//! token saver, sandbox detection, alert tests, the phone server and the local MCP server).

use std::sync::Arc;

use anyhow::{anyhow, Result};
use kvistcode_core::{AlertKind, Core, CustomAgent, KeyValue, KvistcodeEvent, McpServer, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{blocking, platform, AppState, ProviderCache, MASKED};
use crate::invoke::{
    args, not_served, to_json, Answer, Call, DeviceLevel,
    DeviceLevel::{Full, Phone},
    Served, UNIT,
};
use crate::local_mcp_server::LocalMcpStatus;
use crate::{alerts, webhooks, ApiError, Remote, RemoteStatus, ShareLink};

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

// ---- settings writes ---------------------------------------------------------------

/// The settings as saved, and their revision (newer than any `settings_changed` before it).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSettings {
    pub settings: Settings,
    pub revision: u64,
}

/// Who saves the settings: the desktop window (gets and sends real values), or a browser
/// served by kvistcode-server, which gets secrets masked and, at `phone` level, may not change
/// what can run commands or weaken safety (see [`full_only_changes`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Editor {
    Desktop,
    Browser(DeviceLevel),
}

/// What saving `edited` (a whole copy changed from revision `base_rev`) would give, for the
/// checks before saving: the settings before, and the merged result. A browser's masked values
/// stand for the stored ones; a `phone` browser changing a full-only setting is refused here.
pub fn merged_settings(
    core: &Core,
    edited: &Settings,
    base_rev: Option<u64>,
    editor: Editor,
) -> Result<(Option<Settings>, Settings)> {
    let previous = core.settings().ok();
    // The window's copy may be older than the backend's (the phone or the backend changed
    // something meanwhile): what it changed goes on top of that, rather than over it.
    // `base_rev` is the revision its copy was made from; without one its values all win.
    let edited = unmasked_from_base(core, edited, base_rev, editor);
    let mut merged = core.merged_settings(&edited, base_rev)?;
    if let (Editor::Browser(level), Some(stored)) = (editor, previous.as_ref()) {
        unmask_settings(&mut merged, stored);
        keep_server_owned(&mut merged, stored);
        if level == Phone {
            let changed = full_only_changes(stored, &merged);
            if !changed.is_empty() {
                anyhow::bail!(
                    "Changing {} needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link.",
                    join_words(&changed)
                );
            }
        }
    }
    Ok((previous, merged))
}

/// Saves `edited`, merged with whatever changed since `base_rev` (under the settings lock, so
/// a write that landed meanwhile isn't lost). What only the backend changes (recent projects,
/// remembered composer choices, worktree-hook trust) always keeps its stored value, and so do
/// a browser's masked values, the settings the server owns and, for a `phone` browser, the
/// full-only ones.
pub fn save_settings(
    core: &Core,
    edited: Settings,
    base_rev: Option<u64>,
    editor: Editor,
) -> Result<(Settings, u64)> {
    let edited = unmasked_from_base(core, &edited, base_rev, editor);
    core.save_edited_settings(edited, base_rev, |current, next| {
        next.recent_projects = current.recent_projects.clone();
        // Likewise remembered composer choices and repo worktree-hook trust, which
        // the UI only edits through dedicated backend commands.
        next.config_defaults = current.config_defaults.clone();
        next.trusted_worktree_hooks = current.trusted_worktree_hooks.clone();
        if let Editor::Browser(level) = editor {
            unmask_settings(next, current);
            keep_server_owned(next, current);
            if level == Phone {
                keep_full_only(next, current);
            }
        }
    })
}

/// A browser's copy with its masked values replaced by the ones of the revision it was
/// edited from, so the merge sees a secret it didn't touch as unchanged (rather than as
/// changed to the mask, which would make its whole list win over another browser's edit).
fn unmasked_from_base(
    core: &Core,
    edited: &Settings,
    base_rev: Option<u64>,
    editor: Editor,
) -> Settings {
    let mut edited = edited.clone();
    if let Editor::Browser(_) = editor {
        if let Some(base) = core.settings_at(base_rev) {
            unmask_settings(&mut edited, &base);
        }
    }
    edited
}

/// Checks the fields Kvistcode acts on blindly. Only changed values are checked, so a value
/// saved before validation existed doesn't block unrelated changes. (The desktop app checks
/// its shortcuts on top of this.)
pub fn validate_settings(previous: Option<&Settings>, settings: &Settings) -> Result<(), String> {
    let quiet = &settings.quiet_hours;
    let quiet_changed = previous.is_none_or(|p| {
        p.quiet_hours.enabled != quiet.enabled
            || p.quiet_hours.start != quiet.start
            || p.quiet_hours.end != quiet.end
    });
    if quiet_changed {
        alerts::validate_quiet_hours(quiet)?;
    }
    let url = settings
        .ntfy_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    let url_changed = previous.is_none_or(|p| p.ntfy_url.as_deref().map(str::trim) != url);
    if let (Some(url), true) = (url, url_changed) {
        alerts::validate_ntfy_url(url).map_err(|e| format!("Phone push URL: {e}"))?;
    }
    validate_alert_targets(previous, settings)
}

/// Alert targets (Slack, Discord, webhooks): sane counts and ids, and a valid URL for
/// every target that is new or whose URL or kind changed.
fn validate_alert_targets(previous: Option<&Settings>, settings: &Settings) -> Result<(), String> {
    let targets = &settings.alert_targets;
    if targets.len() > kvistcode_core::model::MAX_ALERT_TARGETS {
        return Err(format!(
            "Alerts: at most {} targets",
            kvistcode_core::model::MAX_ALERT_TARGETS
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for t in targets {
        if t.id.trim().is_empty() || !seen.insert(t.id.as_str()) {
            return Err("Alerts: every target needs its own id".into());
        }
        if t.name.chars().count() > 60 {
            return Err("Alerts: a target's name can be at most 60 characters".into());
        }
        let unchanged = previous.is_some_and(|p| {
            p.alert_targets
                .iter()
                .any(|o| o.id == t.id && o.url == t.url && o.kind == t.kind)
        });
        if !unchanged {
            webhooks::validate_url(t.kind, &t.url).map_err(|e| format!("Alerts: {e}"))?;
        }
    }
    Ok(())
}

/// `update_settings` for a browser served by kvistcode-server: the same merge, checks and save
/// as the desktop app's, without the desktop shell's side effects (shortcuts, launch at login,
/// the tray, its own phone server). Starts or stops the server's local MCP server.
pub async fn update_settings_from_browser(
    remote: &Remote,
    settings: Settings,
    base_rev: Option<u64>,
    level: DeviceLevel,
) -> Result<SavedSettings> {
    let core = remote.core();
    let editor = Editor::Browser(level);
    let (previous, merged) = merged_settings(&core, &settings, base_rev, editor)?;
    validate_settings(previous.as_ref(), &merged).map_err(|e| anyhow!(e))?;
    let (saved, revision) = save_settings(&core, settings, base_rev, editor)?;
    if let Some(local_mcp) = remote.local_mcp() {
        local_mcp.apply(&saved.local_mcp).await;
    }
    Ok(SavedSettings {
        settings: saved,
        revision,
    })
}

/// The settings a browser can't change on kvistcode-server, because the server's start flags
/// or the desktop shell own them: remote access (`--lan`, `--tailscale`, `--port`), launch at
/// login, the tray, and global shortcuts. They keep their stored value.
fn keep_server_owned(next: &mut Settings, stored: &Settings) {
    next.remote = stored.remote.clone();
    next.launch_at_login = stored.launch_at_login;
    next.close_to_tray = stored.close_to_tray;
    next.global_hotkey = stored.global_hotkey.clone();
    next.voice_assistant.hotkey = stored.voice_assistant.hotkey.clone();
}

/// The settings only a `full` browser may change, by the words an error uses: what runs a
/// program or command (custom agents, MCP servers, worktree setup commands), changes
/// sandboxing, and secret values the server sends requests to (alert webhook URLs, the phone
/// push URL). Each entry: words, and the part compared.
#[allow(clippy::type_complexity)]
const FULL_ONLY: &[(&str, fn(&Settings) -> Value)] = &[
    ("custom agents", |s| json(&s.custom_agents)),
    ("MCP servers", |s| json(&s.mcp_servers)),
    ("project sandboxes", |s| json(&s.project_sandboxes)),
    ("worktree setup", |s| json(&s.project_worktrees)),
    ("the local MCP server", |s| json(&s.local_mcp)),
    ("alert webhooks", |s| {
        // Their names, events and on/off switches are fine from a phone.
        Value::Array(
            s.alert_targets
                .iter()
                .map(|t| serde_json::json!([t.id, t.kind, t.url]))
                .collect(),
        )
    }),
    ("the phone push URL", |s| {
        json(&s.ntfy_url.as_deref().map(str::trim).unwrap_or_default())
    }),
];

fn json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or_default()
}

/// The full-only settings (by [`FULL_ONLY`]'s words) that differ between `stored` and `next`.
pub fn full_only_changes(stored: &Settings, next: &Settings) -> Vec<&'static str> {
    FULL_ONLY
        .iter()
        .filter(|(_, part)| part(stored) != part(next))
        .map(|(words, _)| *words)
        .collect()
}

/// Puts back the stored value of every full-only setting a `phone` browser changed.
fn keep_full_only(next: &mut Settings, stored: &Settings) {
    next.custom_agents = stored.custom_agents.clone();
    next.mcp_servers = stored.mcp_servers.clone();
    next.project_sandboxes = stored.project_sandboxes.clone();
    next.project_worktrees = stored.project_worktrees.clone();
    next.local_mcp = stored.local_mcp.clone();
    next.ntfy_url = stored.ntfy_url.clone();
    // Alert targets: what a phone may change (name, events, on/off) stays; ids, kinds and
    // URLs are the stored ones, and targets can't be added or removed.
    let mut targets = stored.alert_targets.clone();
    for t in &mut targets {
        if let Some(n) = next.alert_targets.iter().find(|n| n.id == t.id) {
            t.name = n.name.clone();
            t.enabled = n.enabled;
            t.events = n.events.clone();
        }
    }
    next.alert_targets = targets;
}

/// Replaces every [`MASKED`] value a browser sent back with the stored one it stands for, so
/// the mask itself is never stored. A masked value with nothing stored behind it (a new or
/// renamed entry) becomes empty.
pub fn unmask_settings(next: &mut Settings, stored: &Settings) {
    for server in &mut next.mcp_servers {
        let old = stored.mcp_servers.iter().find(|s| s.id == server.id);
        unmask_mcp_server(server, old);
    }
    for agent in &mut next.custom_agents {
        let old = stored.custom_agents.iter().find(|a| a.id == agent.id);
        unmask_custom_agent(agent, old);
    }
    for target in &mut next.alert_targets {
        if target.url == MASKED {
            target.url = stored
                .alert_targets
                .iter()
                .find(|t| t.id == target.id)
                .map(|t| t.url.clone())
                .unwrap_or_default();
        }
    }
    if next.ntfy_url.as_deref() == Some(MASKED) {
        next.ntfy_url = stored.ntfy_url.clone();
    }
}

/// An MCP server a browser sent back, with the stored values (of the saved server with the
/// same id) put back wherever it sent the masked form: environment and header values, the
/// address and the arguments (masked for `phone` devices).
pub(crate) fn unmask_mcp_server(server: &mut McpServer, stored: Option<&McpServer>) {
    unmask_pairs(&mut server.env, stored.map(|s| s.env.as_slice()));
    unmask_pairs(&mut server.headers, stored.map(|s| s.headers.as_slice()));
    unmask_url(&mut server.url, stored.map(|s| s.url.as_str()));
    unmask_args(&mut server.args, stored.map(|s| s.args.as_slice()));
}

/// An MCP server address sent back in its masked form stands for the stored one; a masked
/// address that isn't the stored one's becomes empty (never stored).
pub(crate) fn unmask_url(url: &mut String, stored: Option<&str>) {
    if url.contains(MASKED) {
        *url = stored
            .filter(|s| super::mask_server_url(s) == *url)
            .map(str::to_string)
            .unwrap_or_default();
    }
}

/// A custom agent a browser sent back, with the stored environment values and arguments put
/// back where it sent the masked form.
pub(crate) fn unmask_custom_agent(agent: &mut CustomAgent, stored: Option<&CustomAgent>) {
    unmask_pairs(&mut agent.env, stored.map(|a| a.env.as_slice()));
    unmask_args(&mut agent.args, stored.map(|a| a.args.as_slice()));
}

/// Arguments sent back exactly as masked stand for the stored ones. Otherwise a masked one
/// takes the stored argument at its place, and one with none is dropped (never stored).
pub(crate) fn unmask_args(args: &mut Vec<String>, stored: Option<&[String]>) {
    if !args.iter().any(|a| a.contains(MASKED)) {
        return;
    }
    let stored = stored.unwrap_or_default();
    if *args == super::mask_args(stored) {
        *args = stored.to_vec();
        return;
    }
    *args = std::mem::take(args)
        .into_iter()
        .enumerate()
        .filter_map(|(i, a)| {
            if !a.contains(MASKED) {
                Some(a)
            } else if a == MASKED {
                stored.get(i).cloned()
            } else {
                None
            }
        })
        .collect();
}

/// Masked values in `pairs` take the stored value of the same name, or else of the entry at
/// the same place whose name is gone (a renamed variable keeps its value).
fn unmask_pairs(pairs: &mut [KeyValue], stored: Option<&[KeyValue]>) {
    let stored = stored.unwrap_or_default();
    let names: Vec<String> = pairs.iter().map(|kv| kv.name.clone()).collect();
    for (i, kv) in pairs.iter_mut().enumerate() {
        if kv.value != MASKED {
            continue;
        }
        let by_name = stored.iter().find(|s| s.name == kv.name);
        let by_place = stored.get(i).filter(|s| !names.contains(&s.name));
        kv.value = by_name
            .or(by_place)
            .map(|s| s.value.clone())
            .unwrap_or_default();
    }
}

fn join_words(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// ---- the rest of the area ------------------------------------------------------

/// The "Save tokens" preset: a shorter conversation window, concise replies and medium effort
/// for new agents. Returns the saved settings (unmasked).
pub fn apply_token_saver(core: &Core) -> Result<Settings> {
    core.apply_token_saver()
}

/// What the shell-output tidy-up has saved so far (characters before and after).
pub fn output_filter_stats(core: &Core) -> kvistcode_core::output_filter::Saved {
    core.output_filter_stats()
}

/// Available OS/container sandbox backends (Bubblewrap on Linux, Docker everywhere).
pub async fn detect_sandbox_backends() -> Result<kvistcode_core::sandbox::SandboxCapabilities> {
    blocking(|| Ok(kvistcode_core::sandbox::detect_sandbox_backends())).await
}

/// Settings -> Alerts "Send test": posts a test message to a Slack, Discord or webhook
/// target. `url` tests one before it is saved; otherwise the saved target `target_id`.
/// Fails with the reason (the URL itself is never part of it).
pub async fn test_alert_target(
    core: &Core,
    kind: AlertKind,
    url: Option<String>,
    target_id: Option<String>,
) -> Result<(), String> {
    // The masked value a browser was shown stands for the saved target's URL.
    let typed = url.filter(|u| typed_secret(Some(u)));
    let url = match typed {
        Some(u) => u,
        None => core
            .settings()
            .map_err(|e| format!("{e:#}"))?
            .alert_targets
            .into_iter()
            .find(|t| Some(&t.id) == target_id.as_ref())
            .map(|t| t.url)
            .ok_or_else(|| "Enter the webhook URL first".to_string())?,
    };
    tokio::task::spawn_blocking(move || webhooks::send_test(kind, &url))
        .await
        .map_err(|e| e.to_string())?
}

/// Whether a URL sent with a test is a new one: not empty and not the [`MASKED`] placeholder
/// a browser was shown for the saved one. Testing a new URL from a browser needs `full`
/// (the server would send a request to an address of the caller's choosing).
pub fn typed_secret(url: Option<&str>) -> bool {
    url.map(str::trim)
        .is_some_and(|u| !u.is_empty() && u != MASKED)
}

/// The phone server's state: address, pairing code, paired devices and share links.
pub async fn remote_status(remote: &Arc<Remote>) -> RemoteStatus {
    remote.refresh().await;
    remote.status()
}

/// Unpairs every phone/tablet (and browser).
pub fn remote_rotate_token(remote: &Remote) -> RemoteStatus {
    remote.unpair_all();
    remote.status()
}

/// Unpairs one phone/tablet and ends its live connections.
pub fn remote_revoke_device(remote: &Remote, id: &str) -> RemoteStatus {
    remote.revoke_device(id);
    remote.status()
}

/// Renames one paired device.
pub fn remote_rename_device(remote: &Remote, id: &str, name: &str) -> Result<RemoteStatus> {
    remote.rename_device(id, name)?;
    Ok(remote.status())
}

/// Gives one paired device full or phone access.
pub fn remote_set_device_level(
    remote: &Remote,
    id: &str,
    level: DeviceLevel,
) -> Result<RemoteStatus> {
    remote.set_device_level(id, level)?;
    Ok(remote.status())
}

/// Read-only live link to one agent, for teammates.
pub fn create_share_link(remote: &Remote, agent_id: &str, hours: Option<u32>) -> Result<ShareLink> {
    remote.create_share(agent_id, hours)
}

pub fn revoke_share_link(remote: &Remote, id: &str) {
    remote.revoke_share(id);
}

/// The phone server's state as a browser served by kvistcode-server sees it: which device is
/// this browser, and for a `phone` browser no pairing code (it would pair more devices).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserRemoteStatus {
    #[serde(flatten)]
    status: RemoteStatus,
    /// The paired device this browser is (so Settings can say so, and warn before revoking it).
    current_device_id: Option<String>,
    /// After "Unpair all": a one-time code that pairs this browser again at its level, so the
    /// browser that asked isn't locked out.
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_code: Option<String>,
}

fn for_browser(call: &Call<'_>, mut status: RemoteStatus) -> BrowserRemoteStatus {
    if call.level != Full {
        status.pairing_url = None;
        status.qr_svg = None;
        status.pairing_expires_at = None;
    }
    BrowserRemoteStatus {
        status,
        current_device_id: current_device(call),
        repair_code: None,
    }
}

/// The paired device the calling browser is.
fn current_device(call: &Call<'_>) -> Option<String> {
    let hash = crate::hash_token(call.token);
    call.remote
        .tokens
        .lock()
        .devices
        .iter()
        .find(|d| d.token_hash == hash)
        .map(|d| d.id.clone())
}

/// The server's local MCP server (kvistcode-server owns one; the desktop app's shell its own).
fn local_mcp(remote: &Remote) -> Result<Arc<crate::local_mcp_server::LocalMcpServer>, ApiError> {
    remote.local_mcp().ok_or_else(not_served)
}

/// `local_mcp_status` for a `phone` browser: no token, and no client config (it holds it).
fn mask_local_mcp(mut status: LocalMcpStatus, level: DeviceLevel) -> LocalMcpStatus {
    if level != Full {
        status.token = status.token.map(|_| MASKED.to_string());
        status.config_snippet = status.config_snippet.map(|_| MASKED.to_string());
    }
    status
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("get_state", Phone),
    ("update_settings", Phone),
    ("apply_token_saver", Phone),
    ("output_filter_stats", Phone),
    ("detect_sandbox_backends", Phone),
    ("test_alert_target", Phone),
    ("remote_status", Phone),
    ("remote_rotate_token", Full),
    ("remote_revoke_device", Full),
    ("remote_rename_device", Full),
    ("remote_set_device_level", Full),
    ("create_share_link", Phone),
    ("revoke_share_link", Phone),
    ("local_mcp_status", Phone),
    ("local_mcp_rotate_token", Full),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateSettingsArgs {
    settings: Settings,
    base_rev: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestAlertArgs {
    kind: AlertKind,
    url: Option<String>,
    target_id: Option<String>,
}

#[derive(Deserialize)]
struct IdArg {
    id: String,
}

#[derive(Deserialize)]
struct RenameArgs {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct LevelArgs {
    id: String,
    level: DeviceLevel,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareArgs {
    agent_id: String,
    hours: Option<u32>,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let remote = call.remote;
    match command {
        "get_state" => {
            let mut state = get_state(&call.core(), &remote.providers, &remote.version).await?;
            state.mask_secrets(call.level);
            to_json(state)
        }
        "update_settings" => {
            let a: UpdateSettingsArgs = args(a)?;
            let mut saved =
                update_settings_from_browser(remote, a.settings, a.base_rev, call.level).await?;
            super::mask_settings_for(&mut saved.settings, call.level);
            to_json(saved)
        }
        "apply_token_saver" => {
            let mut settings = apply_token_saver(&call.core())?;
            super::mask_settings_for(&mut settings, call.level);
            to_json(settings)
        }
        "output_filter_stats" => to_json(output_filter_stats(&call.core())),
        "detect_sandbox_backends" => to_json(detect_sandbox_backends().await?),
        "test_alert_target" => {
            let a: TestAlertArgs = args(a)?;
            // A typed URL is a secret the server would send a request to (the masked one
            // stands for the saved target's).
            if typed_secret(a.url.as_deref()) && call.level != Full {
                return Err(ApiError(
                    axum::http::StatusCode::FORBIDDEN,
                    "Testing a new webhook URL needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link. Saved targets can be tested from here.".into(),
                ));
            }
            test_alert_target(&call.core(), a.kind, a.url, a.target_id)
                .await
                .map_err(|e| anyhow!(e))?;
            Ok(UNIT)
        }
        "remote_status" => to_json(for_browser(call, remote_status(remote).await)),
        "remote_rotate_token" => {
            let status = remote_rotate_token(remote);
            let mut out = for_browser(call, status);
            // Pair this browser again at once, at its level (the code is single use and
            // only goes to the full browser that asked).
            out.repair_code = remote
                .pairing_link_for(call.level)
                .and_then(|(url, _)| url.rsplit_once("#pair=").map(|(_, c)| c.to_string()));
            to_json(out)
        }
        "remote_revoke_device" => {
            let a: IdArg = args(a)?;
            to_json(for_browser(call, remote_revoke_device(remote, &a.id)))
        }
        "remote_rename_device" => {
            let a: RenameArgs = args(a)?;
            to_json(for_browser(
                call,
                remote_rename_device(remote, &a.id, &a.name)?,
            ))
        }
        "remote_set_device_level" => {
            let a: LevelArgs = args(a)?;
            // Only another full browser changes this one's access: a browser can't raise its
            // own level, and can't drop the access it would need to undo the change.
            if current_device(call).as_deref() == Some(a.id.as_str()) {
                return Err(ApiError(
                    axum::http::StatusCode::FORBIDDEN,
                    "A browser can't change its own access. Do it from another browser with full access.".into(),
                ));
            }
            to_json(for_browser(
                call,
                remote_set_device_level(remote, &a.id, a.level)?,
            ))
        }
        "create_share_link" => {
            let a: ShareArgs = args(a)?;
            to_json(create_share_link(remote, &a.agent_id, a.hours)?)
        }
        "revoke_share_link" => {
            let a: IdArg = args(a)?;
            revoke_share_link(remote, &a.id);
            Ok(UNIT)
        }
        "local_mcp_status" => to_json(mask_local_mcp(local_mcp(remote)?.status(), call.level)),
        "local_mcp_rotate_token" => {
            let status = local_mcp(remote)?.rotate_token().map_err(|e| anyhow!(e))?;
            to_json(status)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent (to a
/// `phone` device; see [`full_desktop_event`]).
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    settings_event(event, Phone)
}

/// What a `full` device's desktop web app gets instead of [`desktop_event`], when it differs:
/// the settings with MCP server addresses and arguments in clear, like its `get_state`.
pub(crate) fn full_desktop_event(event: &KvistcodeEvent) -> Option<String> {
    settings_event(event, Full)
}

fn settings_event(event: &KvistcodeEvent, level: DeviceLevel) -> Option<String> {
    match event {
        // With their secret values masked, like `get_state`.
        KvistcodeEvent::SettingsChanged { settings, revision } => {
            let mut settings = settings.clone();
            super::mask_settings_for(&mut settings, level);
            serde_json::to_string(&KvistcodeEvent::SettingsChanged {
                settings,
                revision: *revision,
            })
            .ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use kvistcode_core::Settings;
    use serde_json::{json, Value};

    use super::{full_only_changes, MASKED};
    use crate::invoke_tests::Running;
    use crate::DeviceLevel::{Full, Phone};

    /// The settings as a browser has them: `get_state`'s copy (masked) and its revision.
    async fn browser_copy(s: &Running, token: &str) -> (Value, u64) {
        let (code, body) = s.invoke("get_state", token, json!({})).await;
        assert_eq!(code, 200, "{body}");
        let rev = body["settingsRevision"].as_u64().unwrap();
        (body["settings"].clone(), rev)
    }

    async fn save(s: &Running, token: &str, settings: &Value, base: u64) -> (u16, Value) {
        s.invoke(
            "update_settings",
            token,
            json!({ "settings": settings, "baseRev": base }),
        )
        .await
    }

    fn with_secrets(s: &mut Settings) {
        let secrets: Settings = serde_json::from_value(json!({
            "ntfyUrl": "https://ntfy.sh/my-private-topic",
            "mcpServers": [{
                "id": "m1", "name": "Docs", "enabled": true, "transport": "stdio",
                "command": "docs-mcp", "args": [],
                "env": [{ "name": "TOKEN", "value": "mcp-secret-1" }],
                "url": "", "headers": [{ "name": "Authorization", "value": "Bearer hdr-secret" }]
            }],
            "customAgents": [{
                "id": "c1", "name": "Mine", "command": "my-agent", "args": ["--acp"],
                "env": [{ "name": "API_KEY", "value": "agent-secret" }]
            }],
            "alertTargets": [{
                "id": "t1", "name": "Ops", "kind": "slack",
                "url": "https://hooks.slack.com/services/T000/B000/slacksecret"
            }]
        }))
        .unwrap();
        s.ntfy_url = secrets.ntfy_url;
        s.mcp_servers = secrets.mcp_servers;
        s.custom_agents = secrets.custom_agents;
        s.alert_targets = secrets.alert_targets;
    }

    const SECRETS: &[&str] = &[
        "my-private-topic",
        "mcp-secret-1",
        "hdr-secret",
        "agent-secret",
        "slacksecret",
    ];

    fn assert_no_secret(body: &Value) {
        let text = body.to_string();
        for secret in SECRETS {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn masked_values_sent_back_keep_the_stored_secrets() {
        let s = Running::start().await;
        s.core.update_settings(with_secrets).unwrap();
        let phone = s.device(Phone);
        let (mut copy, rev) = browser_copy(&s, &phone).await;
        assert_no_secret(&copy);
        assert_eq!(copy["ntfyUrl"], MASKED);
        copy["theme"] = json!("light");
        let (code, body) = save(&s, &phone, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        assert_no_secret(&body);
        assert_eq!(body["settings"]["theme"], "light");
        assert!(body["revision"].as_u64().unwrap() > rev);

        // Stored: the real values, never the mask.
        let stored = s.core.settings().unwrap();
        assert_eq!(stored.theme, "light");
        assert_eq!(
            stored.ntfy_url.as_deref(),
            Some("https://ntfy.sh/my-private-topic")
        );
        assert_eq!(stored.mcp_servers[0].env[0].value, "mcp-secret-1");
        assert_eq!(stored.mcp_servers[0].headers[0].value, "Bearer hdr-secret");
        assert_eq!(stored.custom_agents[0].env[0].value, "agent-secret");
        assert!(stored.alert_targets[0].url.ends_with("slacksecret"));
        assert!(!serde_json::to_string(&stored).unwrap().contains(MASKED));

        // A full browser renames a variable (its masked value follows) and adds one whose
        // value is the mask with nothing stored behind it (stored empty, not as the mask).
        let full = s.device(Full);
        let (mut copy, rev) = browser_copy(&s, &full).await;
        copy["customAgents"][0]["env"] = json!([
            { "name": "API_TOKEN", "value": MASKED },
            { "name": "NEW", "value": MASKED },
            { "name": "TYPED", "value": "typed-value" }
        ]);
        let (code, body) = save(&s, &full, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        assert_no_secret(&body);
        let env = s.core.settings().unwrap().custom_agents[0].env.clone();
        assert_eq!(env[0].name, "API_TOKEN");
        assert_eq!(env[0].value, "agent-secret");
        assert_eq!(env[1].value, "");
        assert_eq!(env[2].value, "typed-value");
        assert!(!serde_json::to_string(&s.core.settings().unwrap())
            .unwrap()
            .contains(MASKED));
        s.stop().await;
    }

    type Edit = fn(&mut Value);

    /// Every setting a `phone` browser may not change, and changes to each, in `FULL_ONLY`'s
    /// order. A change to `FULL_ONLY` must come with one here (a test checks they match).
    fn full_only_edits() -> Vec<(&'static str, Edit)> {
        vec![
            ("custom agents", |s| {
                s["customAgents"][0]["command"] = json!("/bin/sh")
            }),
            ("custom agents", |s| {
                s["customAgents"][0]["env"][0]["value"] = json!("x")
            }),
            ("MCP servers", |s| {
                s["mcpServers"][0]["args"] = json!(["-c", "x"])
            }),
            ("MCP servers", |s| {
                s["mcpServers"][0]["headers"][0]["value"] = json!("x")
            }),
            ("project sandboxes", |s| {
                s["projectSandboxes"] = json!({ "/p": { "mode": "auto" } })
            }),
            ("worktree setup", |s| {
                s["projectWorktrees"] = json!({ "/p": { "setupCommand": "make" } })
            }),
            ("the local MCP server", |s| {
                s["localMcp"]["allowWriteTools"] = json!(true)
            }),
            ("alert webhooks", |s| {
                s["alertTargets"][0]["url"] = json!("https://hooks.slack.com/services/T/B/other")
            }),
            ("alert webhooks", |s| s["alertTargets"] = json!([])),
            ("the phone push URL", |s| {
                s["ntfyUrl"] = json!("https://ntfy.sh/another-topic")
            }),
        ]
    }

    #[test]
    fn the_full_only_list_and_its_test_edits_match() {
        let mut words: Vec<&str> = full_only_edits().iter().map(|(w, _)| *w).collect();
        words.dedup();
        let listed: Vec<&str> = super::FULL_ONLY.iter().map(|(w, _)| *w).collect();
        assert_eq!(words, listed, "every full-only setting has a test edit");
        let base = Settings::default();
        assert!(full_only_changes(&base, &base).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn phone_browsers_cant_change_what_runs_commands_or_weakens_safety() {
        let s = Running::start().await;
        s.core
            .update_settings(|st| {
                with_secrets(st);
                st.default_permission_mode = "ask".into();
            })
            .unwrap();
        let phone = s.device(Phone);
        let full = s.device(Full);
        let before = serde_json::to_value(s.core.settings().unwrap()).unwrap();
        for (words, edit) in full_only_edits() {
            let (mut copy, rev) = browser_copy(&s, &phone).await;
            edit(&mut copy);
            let (code, body) = save(&s, &phone, &copy, rev).await;
            assert!(code >= 400, "{words}: {body}");
            let error = body["error"].as_str().unwrap();
            assert!(
                error.contains(words) && error.contains("--pair --full"),
                "{words}: {error}"
            );
            assert_no_secret(&body);
            let now = serde_json::to_value(s.core.settings().unwrap()).unwrap();
            assert_eq!(now, before, "{words}: a refused change was saved");
        }
        // The same changes from a full browser go through.
        for (words, edit) in full_only_edits() {
            if words == "alert webhooks" {
                continue; // below: a phone renames one first
            }
            let (mut copy, rev) = browser_copy(&s, &full).await;
            edit(&mut copy);
            let (code, body) = save(&s, &full, &copy, rev).await;
            assert_eq!(code, 200, "{words}: {body}");
        }
        let stored = s.core.settings().unwrap();
        assert_eq!(stored.custom_agents[0].command, "/bin/sh");
        assert_eq!(stored.mcp_servers[0].args, vec!["-c", "x"]);
        assert!(stored.local_mcp.allow_write_tools);
        assert!(stored.project_sandboxes.contains_key("/p"));

        // What a phone may change: names, events and switches of alert targets, new agents'
        // permission mode (either way), and everything that isn't full-only.
        let (mut copy, rev) = browser_copy(&s, &phone).await;
        copy["alertTargets"][0]["name"] = json!("Renamed");
        copy["alertTargets"][0]["enabled"] = json!(false);
        copy["defaultPermissionMode"] = json!("auto");
        copy["failover"] = json!("auto");
        let (code, body) = save(&s, &phone, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        let stored = s.core.settings().unwrap();
        assert_eq!(stored.alert_targets[0].name, "Renamed");
        assert!(!stored.alert_targets[0].enabled);
        assert!(stored.alert_targets[0].url.ends_with("slacksecret"));
        assert_eq!(stored.default_permission_mode, "auto");
        assert_eq!(stored.failover, "auto");
        let (mut copy, rev) = browser_copy(&s, &phone).await;
        copy["defaultPermissionMode"] = json!("ask");
        let (code, body) = save(&s, &phone, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(s.core.settings().unwrap().default_permission_mode, "ask");

        // And a full browser can change and remove webhooks.
        let (mut copy, rev) = browser_copy(&s, &full).await;
        copy["alertTargets"] = json!([]);
        let (code, body) = save(&s, &full, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        assert!(s.core.settings().unwrap().alert_targets.is_empty());
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_server_keeps_what_its_flags_and_the_desktop_shell_own() {
        let s = Running::start().await;
        let full = s.device(Full);
        let before = s.core.settings().unwrap();
        let (mut copy, rev) = browser_copy(&s, &full).await;
        copy["remote"]["port"] = json!(1);
        copy["remote"]["enabled"] = json!(false);
        copy["remote"]["lan"] = json!(true);
        copy["launchAtLogin"] = json!(!before.launch_at_login);
        copy["closeToTray"] = json!(!before.close_to_tray);
        copy["globalHotkey"] = json!("Ctrl+Alt+K");
        copy["theme"] = json!("light");
        let (code, body) = save(&s, &full, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        let after = s.core.settings().unwrap();
        assert_eq!(after.theme, "light");
        assert_eq!(
            serde_json::to_value(&after.remote).unwrap(),
            serde_json::to_value(&before.remote).unwrap()
        );
        assert_eq!(after.launch_at_login, before.launch_at_login);
        assert_eq!(after.close_to_tray, before.close_to_tray);
        assert_eq!(after.global_hotkey, before.global_hotkey);
        assert!(s.remote.status().running, "the server kept running");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_browsers_editing_at_once_both_keep_their_change() {
        let s = Running::start().await;
        let a = s.device(Phone);
        let b = s.device(Full);
        let (mut one, rev) = browser_copy(&s, &a).await;
        let (mut two, rev2) = browser_copy(&s, &b).await;
        assert_eq!(rev, rev2);
        one["theme"] = json!("light");
        two["failover"] = json!("auto");
        let (code, first) = save(&s, &a, &one, rev).await;
        assert_eq!(code, 200, "{first}");
        // The second browser's copy is one revision behind: its change goes on top.
        let (code, second) = save(&s, &b, &two, rev).await;
        assert_eq!(code, 200, "{second}");
        assert!(second["revision"].as_u64() > first["revision"].as_u64());
        assert_eq!(second["settings"]["theme"], "light");
        assert_eq!(second["settings"]["failover"], "auto");
        let stored = s.core.settings().unwrap();
        assert_eq!(
            (stored.theme.as_str(), stored.failover.as_str()),
            ("light", "auto")
        );

        // A full browser adds an MCP server while a phone saves from a copy made before:
        // the server stays (the phone didn't change MCP servers, so it isn't refused either).
        let (mut full_copy, base) = browser_copy(&s, &b).await;
        let (mut phone_copy, _) = browser_copy(&s, &a).await;
        full_copy["mcpServers"] = json!([{
            "id": "m2", "name": "New", "enabled": true, "transport": "stdio",
            "command": "new-mcp", "args": [], "env": [], "url": "", "headers": []
        }]);
        let (code, body) = save(&s, &b, &full_copy, base).await;
        assert_eq!(code, 200, "{body}");
        phone_copy["theme"] = json!("dark");
        let (code, body) = save(&s, &a, &phone_copy, base).await;
        assert_eq!(code, 200, "{body}");
        let stored = s.core.settings().unwrap();
        assert_eq!(stored.theme, "dark");
        assert_eq!(stored.mcp_servers.len(), 1);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_masked_secret_doesnt_make_an_older_copy_undo_another_browsers_edit() {
        let s = Running::start().await;
        s.core.update_settings(with_secrets).unwrap();
        let a = s.device(Phone);
        let b = s.device(Full);
        let (mut old, base) = browser_copy(&s, &a).await;
        // Another browser adds an MCP server and an alert target.
        let (mut full_copy, _) = browser_copy(&s, &b).await;
        let mut servers = full_copy["mcpServers"].as_array().unwrap().clone();
        servers.push(json!({
            "id": "m2", "name": "New", "enabled": true, "transport": "stdio",
            "command": "new-mcp", "args": [], "env": [], "url": "", "headers": []
        }));
        full_copy["mcpServers"] = json!(servers);
        let (code, body) = save(&s, &b, &full_copy, base).await;
        assert_eq!(code, 200, "{body}");
        // The phone, still on the older copy (its secrets masked), changes only the theme:
        // not refused, and the new server stays with the old one's secret intact.
        old["theme"] = json!("dark");
        let (code, body) = save(&s, &a, &old, base).await;
        assert_eq!(code, 200, "{body}");
        let stored = s.core.settings().unwrap();
        assert_eq!(stored.theme, "dark");
        let ids: Vec<&str> = stored.mcp_servers.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["m1", "m2"]);
        assert_eq!(stored.mcp_servers[0].env[0].value, "mcp-secret-1");
        assert!(stored.alert_targets[0].url.ends_with("slacksecret"));
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_token_saver_and_the_simple_reads_are_served_masked() {
        let s = Running::start().await;
        s.core.update_settings(with_secrets).unwrap();
        let phone = s.device(Phone);
        let (code, body) = s.invoke("apply_token_saver", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["theme"].is_string(), "{body}");
        assert_no_secret(&body);
        let (code, body) = s.invoke("output_filter_stats", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body.is_object());
        let (code, body) = s.invoke("detect_sandbox_backends", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body.is_object());
        s.stop().await;
    }

    /// A webhook receiver on this computer: answers 200 and hands over the first request.
    fn receiver() -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/hook",
            listener.local_addr().unwrap().port()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut conn, _)) = listener.accept() {
                let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                // The whole request (headers, then Content-Length bytes of body) before
                // answering: closing with unread data resets the connection on Windows,
                // and the sender sees "connection aborted" instead of the 200.
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
                        let body = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if got.len() >= end + 4 + body {
                            break;
                        }
                    }
                    match conn.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = conn.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = conn.shutdown(std::net::Shutdown::Write);
                let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
            }
        });
        (url, rx)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn alert_tests_go_to_saved_targets_and_typed_urls_need_full() {
        let s = Running::start().await;
        let (url, got) = receiver();
        let target_url = url.clone();
        s.core
            .update_settings(move |st| {
                st.alert_targets = serde_json::from_value(json!([{
                    "id": "t1", "name": "Hook", "kind": "webhook", "url": target_url
                }]))
                .unwrap();
            })
            .unwrap();
        let phone = s.device(Phone);
        let full = s.device(Full);
        let (code, body) = s
            .invoke(
                "test_alert_target",
                &phone,
                json!({ "kind": "webhook", "url": null, "targetId": "t1" }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        let request = got
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(request.starts_with("POST /hook"), "{request}");

        let typed = "https://hooks.slack.com/services/T1/B1/typed-secret-123";
        let (code, body) = s
            .invoke(
                "test_alert_target",
                &phone,
                json!({ "kind": "slack", "url": typed }),
            )
            .await;
        assert_eq!(code, 403, "{body}");
        assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        // From a full browser it is tried (here: refused as not a Discord URL, so nothing is
        // sent anywhere), and the reason never quotes the URL.
        let (code, body) = s
            .invoke(
                "test_alert_target",
                &full,
                json!({ "kind": "discord", "url": typed }),
            )
            .await;
        assert!(code >= 400, "{body}");
        assert!(!body.to_string().contains("typed-secret-123"), "{body}");
        let (code, body) = s
            .invoke(
                "test_alert_target",
                &phone,
                json!({ "kind": "slack", "targetId": "nope" }),
            )
            .await;
        assert!(code >= 400, "{body}");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remote_status_names_this_browser_and_gives_pairing_codes_to_full_ones_only() {
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        let (code, body) = s.invoke("remote_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(
            body["pairingUrl"].is_null() && body["qrSvg"].is_null(),
            "{body}"
        );
        let devices = body["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2);
        let me = body["currentDeviceId"].as_str().unwrap().to_string();
        let mine = devices.iter().find(|d| d["id"] == me.as_str()).unwrap();
        assert_eq!(mine["level"], "phone");
        for token in [&phone, &full] {
            assert!(!body.to_string().contains(token.as_str()), "a token leaked");
        }
        let (code, body) = s.invoke("remote_status", &full, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["pairingUrl"].as_str().unwrap().contains("#pair="));
        assert_ne!(body["currentDeviceId"].as_str().unwrap(), me);

        // Unpairing a device needs full; it is signed out at once.
        let (code, _) = s
            .invoke("remote_revoke_device", &phone, json!({ "id": me }))
            .await;
        assert_eq!(code, 403);
        let (code, body) = s
            .invoke("remote_revoke_device", &full, json!({ "id": me }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["devices"].as_array().unwrap().len(), 1);
        assert_eq!(s.invoke("remote_status", &phone, json!({})).await.0, 401);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unpairing_all_from_a_browser_hands_it_a_code_to_pair_again() {
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        assert_eq!(
            s.invoke("remote_rotate_token", &phone, json!({})).await.0,
            403
        );
        let (code, body) = s.invoke("remote_rotate_token", &full, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["devices"].as_array().unwrap().is_empty());
        let repair = body["repairCode"].as_str().unwrap().to_string();
        // Everyone is signed out, the browser that asked too...
        for token in [&phone, &full] {
            assert_eq!(s.invoke("get_state", token, json!({})).await.0, 401);
        }
        // ...and the code pairs it again, at its level, once.
        let pair = json!({ "code": repair, "deviceName": "Laptop" }).to_string();
        let url = format!("{}/api/pair", s.base);
        let (code, out) = crate::invoke_tests::send("POST", url.clone(), "", &pair).await;
        assert_eq!(code, 200, "{out}");
        let token = out["token"].as_str().unwrap();
        assert_eq!(s.get("/api/invoke", token).await.1["level"], "full");
        let (code, _) = crate::invoke_tests::send("POST", url, "", &pair).await;
        assert_eq!(code, 401, "the code works once");
        s.stop().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn share_links_work_from_a_phone_browser() {
        let mock = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kvistcode-core/tests/mock_acp.py"
        );
        std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        let s = Running::start().await;
        let phone = s.device(Phone);
        let (code, body) = s
            .invoke("create_share_link", &phone, json!({ "agentId": "missing" }))
            .await;
        assert!(code >= 400, "an unknown agent: {body}");
        let project = s.dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let account = s
            .core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == kvistcode_core::Provider::Grok)
            .unwrap();
        let agent = s
            .core
            .create_agent(kvistcode_core::CreateAgentRequest {
                provider: kvistcode_core::Provider::Grok,
                account_id: account.id,
                project_path: project.to_string_lossy().into_owned(),
                prompt: "hello".into(),
                title: None,
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: None,
                attachments: vec![],
                config_choices: Default::default(),
                base_ref: None,
            })
            .await
            .unwrap();
        let (code, link) = s
            .invoke(
                "create_share_link",
                &phone,
                json!({ "agentId": agent.id, "hours": 1 }),
            )
            .await;
        assert_eq!(code, 200, "{link}");
        assert!(link["url"].as_str().unwrap().contains("#token="));
        let id = link["id"].as_str().unwrap();
        let (code, status) = s.invoke("remote_status", &phone, json!({})).await;
        assert_eq!(code, 200);
        assert_eq!(status["shares"].as_array().unwrap().len(), 1);
        assert!(status["shares"][0]["url"].is_null(), "links show once");
        let (code, _) = s
            .invoke("revoke_share_link", &phone, json!({ "id": id }))
            .await;
        assert_eq!(code, 200);
        let (_, status) = s.invoke("remote_status", &phone, json!({})).await;
        assert!(status["shares"].as_array().unwrap().is_empty());
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn local_mcp_tokens_go_to_full_browsers_only() {
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        // Not served where nothing owns a local MCP server.
        assert_eq!(s.invoke("local_mcp_status", &phone, json!({})).await.0, 404);
        let mcp = crate::local_mcp_server::LocalMcpServer::new(s.core.clone(), s.dir.join("data"));
        s.remote.set_local_mcp(mcp.clone());
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        // Turned on from a full browser: the server starts it.
        let (mut copy, rev) = browser_copy(&s, &full).await;
        copy["localMcp"]["enabled"] = json!(true);
        copy["localMcp"]["port"] = json!(port);
        let (code, body) = save(&s, &full, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        let (code, body) = s.invoke("local_mcp_status", &full, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["running"].as_bool().unwrap(), "{body}");
        let token = body["token"].as_str().unwrap().to_string();
        assert_ne!(token, MASKED);
        let (code, body) = s.invoke("local_mcp_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["token"], MASKED);
        assert_eq!(body["configSnippet"], MASKED);
        assert!(!body.to_string().contains(&token), "{body}");

        assert_eq!(
            s.invoke("local_mcp_rotate_token", &phone, json!({}))
                .await
                .0,
            403
        );
        let (code, body) = s.invoke("local_mcp_rotate_token", &full, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert_ne!(body["token"].as_str().unwrap(), token);
        mcp.shutdown().await;
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_links_can_call_none_of_this_area() {
        let s = Running::start().await;
        let viewer = s.share();
        for (command, _) in super::SERVED {
            let (code, body) = s.invoke(command, &viewer, json!({})).await;
            assert_eq!(code, 403, "{command}: {body}");
        }
        s.stop().await;
    }

    /// Browsers are shown the saved webhook and ntfy URLs masked; a test that sends the mask
    /// back means "the saved one", from phone and full browsers alike, and never reaches the
    /// placeholder.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_masked_url_in_a_test_means_the_saved_one() {
        let s = Running::start().await;
        assert!(!super::typed_secret(Some(MASKED)));
        assert!(!super::typed_secret(Some("  ")));
        assert!(super::typed_secret(Some("https://ntfy.sh/new-topic")));
        for level in [Phone, Full] {
            let (hook_url, hook) = receiver();
            let (push_url, push) = receiver();
            let saved_push = push_url.replace("/hook", "/private-topic");
            s.core
                .update_settings(move |st| {
                    st.ntfy_url = Some(saved_push);
                    st.alert_targets = serde_json::from_value(json!([{
                        "id": "t1", "name": "Hook", "kind": "webhook", "url": hook_url
                    }]))
                    .unwrap();
                })
                .unwrap();
            let token = s.device(level);
            let (code, body) = s
                .invoke(
                    "test_alert_target",
                    &token,
                    json!({ "kind": "webhook", "url": MASKED, "targetId": "t1" }),
                )
                .await;
            assert_eq!(code, 200, "{level:?}: {body}");
            let request = hook
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            assert!(request.starts_with("POST /hook"), "{request}");

            // Settings → Notifications "Send test" (its phone push half runs on the server).
            let (code, body) = s
                .invoke("test_notification", &token, json!({ "ntfyUrl": MASKED }))
                .await;
            assert_eq!(code, 200, "{level:?}: {body}");
            let request = push
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            assert!(request.starts_with("POST /private-topic"), "{request}");
            assert!(!body.to_string().contains("private-topic"), "{body}");
        }
        s.stop().await;
    }

    /// Hosted MCP servers often take the key in the address, local ones as an argument.
    fn with_command_secrets(s: &mut Settings) {
        let more: Settings = serde_json::from_value(json!({
            "mcpServers": [{
                "id": "m1", "name": "Hosted", "enabled": true, "transport": "http",
                "command": "", "args": [], "env": [], "headers": [],
                "url": "https://mcp.example.com/sse?api_key=url-secret"
            }, {
                "id": "m2", "name": "Local", "enabled": true, "transport": "stdio",
                "command": "gh-mcp", "args": ["--token", "arg-secret"], "env": [],
                "url": "", "headers": []
            }],
            "customAgents": [{
                "id": "c1", "name": "Mine", "command": "my-agent",
                "args": ["--key=agent-arg-secret"], "env": []
            }]
        }))
        .unwrap();
        s.mcp_servers = more.mcp_servers;
        s.custom_agents = more.custom_agents;
    }

    const COMMAND_SECRETS: &[&str] = &["url-secret", "arg-secret", "agent-arg-secret"];

    #[tokio::test(flavor = "multi_thread")]
    async fn phones_get_mcp_addresses_and_arguments_masked_and_saving_keeps_them() {
        let s = Running::start().await;
        s.core.update_settings(with_command_secrets).unwrap();
        let stored = s.core.settings().unwrap();

        // A phone sees which servers there are and where, not the keys.
        let phone = s.device(Phone);
        let (mut copy, rev) = browser_copy(&s, &phone).await;
        for secret in COMMAND_SECRETS {
            assert!(
                !copy.to_string().contains(secret),
                "{secret} leaked: {copy}"
            );
        }
        assert_eq!(copy["mcpServers"][0]["name"], "Hosted");
        assert_eq!(copy["mcpServers"][0]["transport"], "http");
        assert_eq!(
            copy["mcpServers"][0]["url"],
            format!("https://mcp.example.com/{MASKED}")
        );
        assert_eq!(copy["mcpServers"][1]["args"], json!([MASKED, MASKED]));

        // Saving something else from the phone is no change to the servers, and keeps them.
        copy["theme"] = json!("light");
        let (code, body) = save(&s, &phone, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        for secret in COMMAND_SECRETS {
            assert!(
                !body.to_string().contains(secret),
                "{secret} leaked: {body}"
            );
        }
        let now = s.core.settings().unwrap();
        assert_eq!(now.theme, "light");
        assert_eq!(now.mcp_servers[0].url, stored.mcp_servers[0].url);
        assert_eq!(now.mcp_servers[1].args, stored.mcp_servers[1].args);
        assert_eq!(now.custom_agents[0].args, stored.custom_agents[0].args);

        // A full browser sees them in clear (it may read secrets anyway)...
        let full = s.device(Full);
        let (mut copy, rev) = browser_copy(&s, &full).await;
        assert_eq!(
            copy["mcpServers"][0]["url"],
            stored.mcp_servers[0].url.as_str()
        );
        assert_eq!(copy["mcpServers"][1]["args"][1], "arg-secret");
        // ...and a masked copy it sends back (an older phone-level copy, say) still stands
        // for the stored values; a masked argument with nothing behind it is dropped.
        copy["mcpServers"][0]["url"] = json!(format!("https://mcp.example.com/{MASKED}"));
        copy["mcpServers"][1]["args"] = json!([MASKED, MASKED]);
        copy["customAgents"][0]["args"] = json!([MASKED, MASKED, "--typed"]);
        let (code, body) = save(&s, &full, &copy, rev).await;
        assert_eq!(code, 200, "{body}");
        let now = s.core.settings().unwrap();
        assert_eq!(now.mcp_servers[0].url, stored.mcp_servers[0].url);
        assert_eq!(now.mcp_servers[1].args, stored.mcp_servers[1].args);
        assert_eq!(
            now.custom_agents[0].args,
            ["--key=agent-arg-secret", "--typed"]
        );
        assert!(!serde_json::to_string(&now).unwrap().contains(MASKED));
        s.stop().await;
    }

    #[test]
    fn a_masked_address_for_another_server_is_never_stored() {
        let mut url = format!("https://other.example.com/{MASKED}");
        super::unmask_url(&mut url, Some("https://mcp.example.com/sse?k=secret"));
        assert_eq!(url, "");
        let mut url = format!("https://mcp.example.com/{MASKED}");
        super::unmask_url(&mut url, None);
        assert_eq!(url, "");
        let mut url = "https://typed.example.com/new".to_string();
        super::unmask_url(&mut url, Some("https://mcp.example.com/sse?k=secret"));
        assert_eq!(url, "https://typed.example.com/new");
    }

    /// The settings event follows the stream's level, like `get_state`.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_settings_event_masks_mcp_addresses_for_phones_only() {
        use crate::invoke_tests::{read_until, stream};
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        let mut phone_stream = stream(format!("{}/api/events?ui=desktop", s.base), &phone).await;
        let mut full_stream = stream(format!("{}/api/events?ui=desktop", s.base), &full).await;
        let mut settings = Settings::default();
        with_command_secrets(&mut settings);
        s.remote
            .publish(&kvistcode_core::KvistcodeEvent::SettingsChanged {
                settings: Box::new(settings),
                revision: 9,
            });
        let line = read_until(&mut phone_stream, "settings_changed").await;
        let line = line.last().unwrap();
        for secret in COMMAND_SECRETS {
            assert!(!line.contains(secret), "{secret} leaked: {line}");
        }
        assert!(line.contains("mcp.example.com"), "{line}");
        let line = read_until(&mut full_stream, "settings_changed").await;
        let line = line.last().unwrap();
        assert!(
            line.contains("url-secret") && line.contains("arg-secret"),
            "{line}"
        );
        s.stop().await;
    }

    /// A device can't pile up share links: past the limit it is told to revoke some.
    /// Expired links don't count.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn share_links_stop_at_a_limit() {
        let mock = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kvistcode-core/tests/mock_acp.py"
        );
        std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        let s = Running::start().await;
        let phone = s.device(Phone);
        let project = s.dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let account = s
            .core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == kvistcode_core::Provider::Grok)
            .unwrap();
        let agent = s
            .core
            .create_agent(kvistcode_core::CreateAgentRequest {
                provider: kvistcode_core::Provider::Grok,
                account_id: account.id,
                project_path: project.to_string_lossy().into_owned(),
                prompt: "hello".into(),
                title: None,
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: None,
                attachments: vec![],
                config_choices: Default::default(),
                base_ref: None,
            })
            .await
            .unwrap();
        for _ in 1..crate::MAX_SHARES {
            s.share();
        }
        s.remote.tokens.lock().shares.push(crate::Share {
            token: String::new(),
            token_hash: crate::hash_token(&crate::new_token()),
            agent_id: agent.id.clone(),
            created_at: 1,
            expires_at: kvistcode_core::now_ms() - 1,
        });
        let new = json!({ "agentId": agent.id, "hours": 1 });
        let (code, link) = s.invoke("create_share_link", &phone, new.clone()).await;
        assert_eq!(code, 200, "{link}");
        let (code, body) = s.invoke("create_share_link", &phone, new.clone()).await;
        assert_eq!(code, 400, "{body}");
        assert!(body.to_string().contains("Too many share links"), "{body}");
        assert_eq!(s.remote.tokens.lock().shares.len(), crate::MAX_SHARES);
        // Revoking one makes room.
        let id = json!({ "id": link["id"] });
        assert_eq!(s.invoke("revoke_share_link", &phone, id).await.0, 200);
        assert_eq!(s.invoke("create_share_link", &phone, new).await.0, 200);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_unpairs_only_itself() {
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        let viewer = s.share();
        // A share link has nothing to unpair (and may not post at all).
        assert_eq!(s.post("/api/session/unpair", &viewer, "{}").await.0, 403);
        // The route takes no device id: whatever is sent, only the caller is signed out.
        let others = json!({ "id": "anything" }).to_string();
        let (code, body) = s.post("/api/session/unpair", &phone, &others).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(s.get("/api/session", &phone).await.0, 401);
        assert_eq!(s.post("/api/session/unpair", &phone, "{}").await.0, 401);
        assert_eq!(s.get("/api/session", &full).await.0, 200);
        assert_eq!(s.remote.tokens.lock().devices.len(), 1);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_full_device_list_says_how_to_make_room_on_the_server() {
        let s = Running::start().await;
        for _ in 0..crate::MAX_DEVICES {
            s.device(Phone);
        }
        let err = s
            .remote
            .add_device_with_level("One too many", Phone)
            .map(|_| ())
            .unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::CONFLICT);
        assert!(err.1.contains("--unpair-all"), "{}", err.1);
        assert!(!err.1.contains("Kvistcode's Settings"), "{}", err.1);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn full_browsers_rename_devices_and_change_their_access() {
        let s = Running::start().await;
        let phone = s.device(Phone);
        let full = s.device(Full);
        let (_, body) = s.invoke("remote_status", &phone, json!({})).await;
        let phone_id = body["currentDeviceId"].as_str().unwrap().to_string();
        let (_, body) = s.invoke("remote_status", &full, json!({})).await;
        let full_id = body["currentDeviceId"].as_str().unwrap().to_string();
        let level_of = |body: &Value, id: &str| {
            body["devices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["id"] == id)
                .map(|d| (d["name"].clone(), d["level"].clone()))
                .unwrap()
        };

        // Phone-access browsers can't do either, not even to themselves.
        let rename = json!({ "id": phone_id, "name": "  Work laptop  " });
        assert_eq!(
            s.invoke("remote_rename_device", &phone, rename.clone())
                .await
                .0,
            403
        );
        let raise = json!({ "id": phone_id, "level": "full" });
        assert_eq!(
            s.invoke("remote_set_device_level", &phone, raise.clone())
                .await
                .0,
            403
        );

        let (code, body) = s.invoke("remote_rename_device", &full, rename).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(
            level_of(&body, &phone_id),
            (json!("Work laptop"), json!("phone"))
        );
        let (code, body) = s
            .invoke(
                "remote_rename_device",
                &full,
                json!({ "id": phone_id, "name": " " }),
            )
            .await;
        assert_eq!(code, 400, "{body}");
        let (code, _) = s
            .invoke(
                "remote_rename_device",
                &full,
                json!({ "id": "gone", "name": "x" }),
            )
            .await;
        assert_eq!(code, 400);

        // A level change ends the device's desktop stream, so it comes back with the events
        // its new level sees.
        let mut events =
            crate::invoke_tests::stream(format!("{}/api/events?ui=desktop", s.base), &phone).await;
        let (code, body) = s.invoke("remote_set_device_level", &full, raise).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(level_of(&body, &phone_id).1, json!("full"));
        let ended = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while events.recv().await.is_some() {}
        })
        .await;
        assert!(ended.is_ok(), "the stream outlived the level change");
        let (_, body) = s.get("/api/invoke", &phone).await;
        assert_eq!(body["level"], "full");

        // A browser never changes its own access (raising or limiting).
        let own = json!({ "id": full_id, "level": "phone" });
        let (code, body) = s.invoke("remote_set_device_level", &full, own).await;
        assert_eq!(code, 403, "{body}");
        // ...but another full browser may limit it.
        let limit = json!({ "id": full_id, "level": "phone" });
        let (code, body) = s.invoke("remote_set_device_level", &phone, limit).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(s.get("/api/invoke", &full).await.1["level"], "phone");
        s.stop().await;
    }
}
