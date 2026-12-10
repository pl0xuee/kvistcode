//! The Preview pane's reverse proxy: thin Tauri commands over
//! `kvistcode_remote::commands::streaming::preview_proxy` (shared with the headless server).

use tauri::State;

pub use kvistcode_remote::commands::streaming::preview_proxy::{PreviewProxies, ProxyInfo};

type CmdResult<T> = Result<T, String>;

/// Starts (or reuses) the agent's proxy for a dev server on this machine.
#[tauri::command]
pub async fn preview_proxy_start(
    proxies: State<'_, PreviewProxies>,
    agent_id: String,
    target: String,
) -> CmdResult<ProxyInfo> {
    proxies.start(&agent_id, &target).await
}

/// Stops the agent's proxy; with `token`, only if it is still that session.
#[tauri::command]
pub async fn preview_proxy_stop(
    proxies: State<'_, PreviewProxies>,
    agent_id: String,
    token: Option<String>,
) -> CmdResult<()> {
    proxies.stop(&agent_id, token.as_deref());
    Ok(())
}
