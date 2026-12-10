//! Tauri commands for inbound event triggers. The engine (polling, webhook listener) lives in
//! `kvistcode_remote::triggers` and the commands in `kvistcode_remote::commands::automation`,
//! shared with the headless server.

use kvistcode_core::triggers::Trigger;
use kvistcode_core::{Agent, Core};
use kvistcode_remote::commands::automation as shared;
use kvistcode_remote::triggers::{TriggersView, WebhookInfo, WebhookStatus};
use tauri::State;

pub use kvistcode_remote::triggers::start;

fn msg(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[tauri::command]
pub async fn list_triggers(core: State<'_, Core>) -> Result<TriggersView, String> {
    Ok(shared::list_triggers(&core))
}

#[tauri::command]
pub async fn save_trigger(core: State<'_, Core>, trigger: Trigger) -> Result<Trigger, String> {
    shared::save_trigger(&core, trigger).map_err(msg)
}

#[tauri::command]
pub async fn delete_trigger(core: State<'_, Core>, trigger_id: String) -> Result<(), String> {
    shared::delete_trigger(&core, &trigger_id);
    Ok(())
}

#[tauri::command]
pub async fn test_trigger(core: State<'_, Core>, trigger_id: String) -> Result<Agent, String> {
    shared::test_trigger(&core, &trigger_id).await.map_err(msg)
}

#[tauri::command]
pub async fn set_trigger_webhook(
    core: State<'_, Core>,
    enabled: bool,
    port: Option<u16>,
) -> Result<WebhookStatus, String> {
    shared::set_trigger_webhook(&core, enabled, port)
        .await
        .map_err(msg)
}

/// The listener's address on this computer (the desktop app takes webhooks there only).
#[tauri::command]
pub async fn trigger_webhook_info(
    core: State<'_, Core>,
    trigger_id: String,
) -> Result<WebhookInfo, String> {
    shared::trigger_webhook_info(&core, &trigger_id, None).map_err(msg)
}

#[tauri::command]
pub async fn regenerate_trigger_webhook(
    core: State<'_, Core>,
    trigger_id: String,
) -> Result<Trigger, String> {
    shared::regenerate_trigger_webhook(&core, &trigger_id).map_err(msg)
}
