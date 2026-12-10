//! "Tools & instructions": safe saving of `CLAUDE.md` / `AGENTS.md` (noticing edits made
//! elsewhere) and the skills Claude Code loads. The file logic, and its confinement to
//! the project root and the known skill folders, lives in `kvistcode_core::project_config`
//! and `kvistcode_core::skills`; these wrappers call the functions the headless server
//! shares (`commands::projects`). MCP servers use the settings and test commands.

use kvistcode_core::project_config::{InstructionDoc, InstructionSave};
use kvistcode_core::skill_prefs::SkillToggles;
use kvistcode_core::skills::{SkillDoc, SkillInfo};
use kvistcode_core::Core;
use kvistcode_remote::commands::projects as shared;
use tauri::State;

use crate::project_settings::{err, CmdResult};

/// Reads one instruction file fresh from disk (to reload after an outside edit).
#[tauri::command]
pub async fn instructions_read(
    core: State<'_, Core>,
    project: String,
    file: String,
) -> CmdResult<InstructionDoc> {
    shared::instructions_read(&core, &project, file)
        .await
        .map_err(err)
}

/// Saves `CLAUDE.md` / `AGENTS.md` unless it changed on disk since `expected_stamp` (the
/// stamp the editor loaded; none = the file didn't exist). On a change nothing is written
/// and the file as it is now comes back, so the editor can offer a reload or an overwrite
/// (`force`).
#[tauri::command]
pub async fn instructions_save(
    core: State<'_, Core>,
    project: String,
    file: String,
    content: String,
    expected_stamp: Option<String>,
    force: bool,
) -> CmdResult<InstructionSave> {
    shared::instructions_save(&core, &project, file, content, expected_stamp, force)
        .await
        .map_err(err)
}

/// Your skills, the project's (when given) and the installed plugins'.
#[tauri::command]
pub async fn skills_list(
    core: State<'_, Core>,
    project: Option<String>,
) -> CmdResult<Vec<SkillInfo>> {
    shared::skills_list(&core, project).await.map_err(err)
}

/// A skill's `SKILL.md`, by the id `skills_list` returned.
#[tauri::command]
pub async fn skills_read(
    core: State<'_, Core>,
    project: Option<String>,
    id: String,
) -> CmdResult<SkillDoc> {
    shared::skills_read(&core, project, id).await.map_err(err)
}

/// Creates a skill from a template, for you ("user") or for the project ("project").
#[tauri::command]
pub async fn skills_create(
    core: State<'_, Core>,
    project: Option<String>,
    scope: String,
    name: String,
    description: String,
) -> CmdResult<SkillInfo> {
    shared::skills_create(&core, project, scope, name, description)
        .await
        .map_err(err)
}

/// Which skills are switched off: everywhere, and in `project` when given.
#[tauri::command]
pub async fn skills_toggles(
    core: State<'_, Core>,
    project: Option<String>,
) -> CmdResult<SkillToggles> {
    shared::skills_toggles(&core, project).await.map_err(err)
}

/// Switches a skill (by the id `skills_list` returned) on or off, "global" (all projects,
/// your own skills) or "project". Only Kvistcode's own list changes: no skill file is
/// touched. Agents pick it up when they next start.
#[tauri::command]
pub async fn skills_set_enabled(
    core: State<'_, Core>,
    project: Option<String>,
    scope: String,
    id: String,
    enabled: bool,
) -> CmdResult<SkillToggles> {
    shared::skills_set_enabled(&core, project, &scope, id, enabled)
        .await
        .map_err(err)
}
