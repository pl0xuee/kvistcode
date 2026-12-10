//! Project settings: the instruction files, permission rules, hooks, slash commands and
//! skills Claude Code / Codex already read from a project. The file logic (and its
//! confinement to the project root) lives in `kvistcode_core::project_config`; these
//! wrappers call the functions the headless server shares (`commands::projects`).

use kvistcode_core::project_config::{PermissionRules, ProjectConfig, SettingsFile, SettingsScope};
use kvistcode_core::Core;
use kvistcode_remote::commands::projects as shared;
use tauri::State;

pub(crate) type CmdResult<T> = Result<T, String>;

pub(crate) fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Everything the project-settings screen shows, in one read.
#[tauri::command]
pub async fn project_config(core: State<'_, Core>, project: String) -> CmdResult<ProjectConfig> {
    shared::project_config(&core, &project).await.map_err(err)
}

/// Replaces the allow / ask / deny lists in `.claude/settings.json` (shared) or
/// `.claude/settings.local.json` (local), keeping every other key in the file.
#[tauri::command]
pub async fn project_save_rules(
    core: State<'_, Core>,
    project: String,
    scope: SettingsScope,
    rules: PermissionRules,
) -> CmdResult<SettingsFile> {
    shared::project_save_rules(&core, &project, scope, rules)
        .await
        .map_err(err)
}
