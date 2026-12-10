//! "Copy diagnostics": the report is built by `kvistcode_remote::commands::automation::
//! diagnostics` (shared with the headless server); this adds the web view line and saving it.

use kvistcode_core::Core;
use kvistcode_remote::commands::automation::diagnostics as shared;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

use crate::commands::CmdResult;
use crate::state::Shell;
use crate::AppHandle;

async fn build(app: &AppHandle, core: &Core, shell: &Shell) -> CmdResult<String> {
    let version = app.package_info().version.to_string();
    let webview = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
    let engine = if cfg!(target_os = "windows") {
        "WebView2"
    } else if cfg!(target_os = "macos") {
        "WKWebView"
    } else {
        "WebKitGTK"
    };
    shared::report(
        core,
        shell.providers().await,
        &version,
        format!("{engine}: {webview}"),
    )
    .await
    .map_err(|e| e.to_string())
}

/// The diagnostics report, ready to paste into a bug report.
#[tauri::command]
pub async fn diagnostics(
    app: AppHandle,
    core: State<'_, Core>,
    shell: State<'_, Shell>,
) -> CmdResult<String> {
    build(&app, &core, &shell).await
}

/// Writes the report to the Downloads folder (or the data dir), reveals it and returns
/// its path.
#[tauri::command]
pub async fn save_diagnostics(
    app: AppHandle,
    core: State<'_, Core>,
    shell: State<'_, Shell>,
) -> CmdResult<String> {
    let report = build(&app, &core, &shell).await?;
    let dir = dirs::download_dir()
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| shell.data_dir.clone());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!("kvistcode-diagnostics-{stamp}.txt"));
    std::fs::write(&path, report).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    let _ = app.opener().reveal_item_in_dir(&path);
    Ok(path.to_string_lossy().into_owned())
}
