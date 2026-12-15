//! Local model servers: detection, model lists and Ollama downloads. The commands are
//! shared with the web app (`kvistcode_remote::commands::accounts`); downloads stream over
//! a Tauri channel and stay here.

use kvistcode_core::hardware::Hardware;
use kvistcode_core::local_health::{LocalHealth, SpeedResult};
use kvistcode_core::local_prefs::LocalPrefs;
use kvistcode_core::{Core, LocalKind, LocalProbe, PullProgress};
use kvistcode_remote::commands::accounts as shared;
use tauri::ipc::Channel;
use tauri::State;

use crate::commands::CmdResult;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Probes the default Ollama and LM Studio addresses, and Omarchy's models.
#[tauri::command]
pub async fn detect_local_servers() -> CmdResult<Vec<LocalProbe>> {
    shared::detect_local_servers().await.map_err(err)
}

/// Probes one server (an address typed in the Add dialog; `api_key` is its optional token).
#[tauri::command]
pub async fn probe_local_server(
    kind: LocalKind,
    base_url: String,
    api_key: Option<String>,
) -> CmdResult<LocalProbe> {
    shared::probe_local_server(kind, base_url, api_key)
        .await
        .map_err(err)
}

/// Probes the server of an existing local account (live model list).
#[tauri::command]
pub async fn probe_local_account(
    core: State<'_, Core>,
    account_id: String,
) -> CmdResult<LocalProbe> {
    shared::probe_local_account(&core, &account_id)
        .await
        .map_err(err)
}

/// Downloads a model into Ollama, streaming progress. Resolves when it finishes,
/// fails or is cancelled via `cancel_local_pull`.
#[tauri::command]
pub async fn pull_local_model(
    base_url: String,
    model: String,
    pull_id: String,
    on_progress: Channel<PullProgress>,
) -> CmdResult<()> {
    kvistcode_remote::commands::streaming::pull_local_model(base_url, model, pull_id, move |p| {
        let _ = on_progress.send(p);
    })
    .await
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub fn cancel_local_pull(pull_id: String) {
    kvistcode_remote::commands::streaming::cancel_local_pull(&pull_id);
}

/// RAM, GPU and free disk space on this computer.
#[tauri::command]
pub async fn local_hardware() -> CmdResult<Hardware> {
    shared::local_hardware().await.map_err(err)
}

/// Health, loaded models and fix instructions for a local account's server.
#[tauri::command]
pub async fn local_health_account(
    core: State<'_, Core>,
    account_id: String,
) -> CmdResult<LocalHealth> {
    shared::local_health_account(&core, &account_id)
        .await
        .map_err(err)
}

/// Generates a few tokens to measure how fast a model runs.
#[tauri::command]
pub async fn local_speed_test(
    core: State<'_, Core>,
    account_id: String,
    model: String,
) -> CmdResult<SpeedResult> {
    shared::local_speed_test(&core, &account_id, model)
        .await
        .map_err(err)
}

/// Frees the memory of a loaded model.
#[tauri::command]
pub async fn local_unload_model(
    core: State<'_, Core>,
    account_id: String,
    model: String,
) -> CmdResult<()> {
    shared::local_unload_model(&core, &account_id, model)
        .await
        .map_err(err)
}

/// Deletes an Ollama model (and the larger-window copies Kvistcode made of it).
#[tauri::command]
pub async fn local_delete_model(
    core: State<'_, Core>,
    account_id: String,
    model: String,
) -> CmdResult<()> {
    shared::local_delete_model(&core, &account_id, model)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn get_local_prefs(core: State<'_, Core>) -> CmdResult<LocalPrefs> {
    Ok(shared::get_local_prefs(&core))
}

#[tauri::command]
pub async fn set_local_prefs(core: State<'_, Core>, prefs: LocalPrefs) -> CmdResult<()> {
    shared::set_local_prefs(&core, &prefs).map_err(err)
}
