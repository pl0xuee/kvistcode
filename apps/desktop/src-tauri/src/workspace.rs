//! Workspace panel backend: shells and project scripts in an agent's own folder, and port
//! probes for the Preview tab. Thin wrappers over `kvistcode_remote::commands::streaming`.

use kvistcode_core::scripts::ProjectScript;
use kvistcode_core::Core;
use kvistcode_remote::commands::streaming as shared;
use tauri::State;

use crate::terminal::Terminals;

pub use shared::PortFamilies;

type CmdResult<T> = Result<T, String>;

/// Opens a terminal in the agent's folder: an interactive login shell, or, with
/// `script_id`, one of the project's detected scripts. Returns the terminal id.
#[tauri::command]
pub async fn workspace_terminal_open(
    core: State<'_, Core>,
    terminals: State<'_, Terminals>,
    agent_id: String,
    script_id: Option<String>,
) -> CmdResult<String> {
    shared::workspace_terminal_open(&core, &terminals, &agent_id, script_id.as_deref())
        .map_err(|e| format!("{e:#}"))
}

/// Reopens the agent's session in its provider's CLI ("Open in terminal"), as the agent's
/// account, in a new terminal in its folder. Returns the terminal id.
#[tauri::command]
pub async fn agent_resume_terminal(
    core: State<'_, Core>,
    terminals: State<'_, Terminals>,
    agent_id: String,
) -> CmdResult<String> {
    shared::agent_resume_terminal(&core, &terminals, &agent_id).map_err(|e| format!("{e:#}"))
}

/// Runnable commands detected in the agent's folder.
#[tauri::command]
pub async fn workspace_scripts(
    core: State<'_, Core>,
    agent_id: String,
) -> CmdResult<Vec<ProjectScript>> {
    shared::workspace_scripts(&core, &agent_id)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// Which of `ports` accept a TCP connection on loopback right now (at most 32 per call).
#[tauri::command]
pub async fn probe_ports(ports: Vec<u16>) -> Vec<u16> {
    shared::probe_ports(ports).await
}

/// Like `probe_ports`, but says which loopback families accept (at most 32 ports per call).
#[tauri::command]
pub async fn probe_loopback(ports: Vec<u16>) -> Vec<PortFamilies> {
    shared::probe_loopback(ports).await
}
