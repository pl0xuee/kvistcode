//! Chunk D: projects and their files. Recent and moved projects, new projects, folder
//! browsing on the server, @-mention files, the Files tab's reads, instructions, skills,
//! project permission rules and pictures.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use kvistcode_core::newproject::{self, NewProject};
use kvistcode_core::project_config::{
    self, InstructionDoc, InstructionSave, PermissionRules, ProjectConfig, SettingsFile,
    SettingsScope,
};
use kvistcode_core::skill_prefs::{self, Scope, SkillToggles};
use kvistcode_core::skills::{self, SkillDoc, SkillInfo};
use kvistcode_core::{providers, Attachment, Core, KvistcodeEvent, ProjectRefresh};
use serde::Deserialize;
use serde_json::Value;

use super::blocking;
use crate::folders;
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, Served};
use crate::invoke::{DeviceLevel, DeviceLevel::Full, DeviceLevel::Phone};
use crate::ApiError;
use axum::http::StatusCode;

// ---- projects ------------------------------------------------------------------

/// Git repositories under the home folder, for "New agent"'s suggestions.
pub async fn discover_projects(core: &Core) -> Result<Vec<String>> {
    core.discover_projects().await
}

/// Re-points projects whose folder moved; returns what it moved and what it couldn't find.
pub async fn refresh_projects(core: &Core) -> Result<ProjectRefresh> {
    core.refresh_projects().await
}

/// Moves a project to a folder the user picked. Returns how many agents moved.
pub async fn relocate_project(core: &Core, from: &str, to: &str) -> Result<usize> {
    core.relocate_project(from, to).await
}

/// Where new projects go by default (`~/Projects`); empty when the home folder is unknown.
pub fn default_projects_folder() -> String {
    newproject::default_parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Makes a new project folder (`<parent>/<name>`), a git repo with a first commit when
/// `git` is set. Never touches a folder that already has files in it.
pub async fn create_project(parent: &str, name: &str, git: bool) -> Result<NewProject> {
    newproject::create(parent, name, git).await
}

/// Whether `path` is a folder inside a git work tree (for launch preflight).
pub async fn is_git_repo(path: &str) -> bool {
    let path = providers::expand_home(path);
    kvistcode_core::git_work_tree(Path::new(&path)).await
}

/// The branches a new worktree agent in `path` can start from (None: not a git repository).
pub async fn project_branches(path: &str) -> Option<kvistcode_core::StartPoints> {
    let path = providers::expand_home(path);
    kvistcode_core::start_points(Path::new(&path)).await
}

// ---- files and pictures ----------------------------------------------------------

/// Project files for @-mentions, fuzzy-matched against `query`.
pub async fn list_files(core: &Core, agent_id: &str, query: &str) -> Result<Vec<String>> {
    core.list_files(agent_id, query).await
}

/// Relative file paths inside an agent's workspace for the lightweight Files tab.
pub async fn list_workspace_files(core: &Core, agent_id: &str) -> Result<Vec<String>> {
    core.list_workspace_files(agent_id).await
}

/// One file inside an agent's workspace for the lightweight Files tab.
pub async fn read_workspace_file(
    core: &Core,
    agent_id: String,
    path: String,
) -> Result<kvistcode_core::files::WorkspaceFile> {
    let core = core.clone();
    blocking(move || core.read_workspace_file(&agent_id, &path)).await
}

/// An image an agent referenced (screenshot, render), as base64 for inline display. The
/// core confines it to the agent's folders and the images its timeline mentions.
pub async fn read_image(core: &Core, agent_id: String, path: String) -> Result<Attachment> {
    let core = core.clone();
    blocking(move || core.read_image(&agent_id, &path)).await
}

/// A picture stored for a timeline item (by the file name in its `path`), as base64.
pub async fn read_picture(core: &Core, path: String) -> Result<Attachment> {
    let core = core.clone();
    blocking(move || core.read_picture(&path)).await
}

// ---- project settings, instructions and skills -------------------------------------

/// The canonical folder of `project`, which must be one Kvistcode already knows (a recent
/// project or an agent's project), so the UI can't point these commands at any folder.
pub fn known_project(core: &Core, project: &str) -> Result<PathBuf> {
    let wanted = providers::expand_home(project.trim());
    let root = project_config::resolve_root(&wanted)?;
    let mut known = core.settings()?.recent_projects;
    known.extend(core.agents()?.into_iter().map(|a| a.project_path));
    let is_known = known
        .iter()
        .any(|p| std::fs::canonicalize(providers::expand_home(p)).is_ok_and(|c| c == root));
    if is_known {
        Ok(root)
    } else {
        Err(anyhow!("That folder isn't one of your projects"))
    }
}

/// The project folder when one is given (it must be one of the user's projects).
fn optional_project(core: &Core, project: Option<String>) -> Result<Option<PathBuf>> {
    project
        .filter(|p| !p.trim().is_empty())
        .map(|p| known_project(core, &p))
        .transpose()
}

/// Everything the project-settings screen shows, in one read.
pub async fn project_config(core: &Core, project: &str) -> Result<ProjectConfig> {
    let root = known_project(core, project)?;
    blocking(move || project_config::load(&root, providers::home_dir().as_deref())).await
}

/// Replaces the allow / ask / deny lists in `.claude/settings.json` (shared) or
/// `.claude/settings.local.json` (local), keeping every other key in the file.
pub async fn project_save_rules(
    core: &Core,
    project: &str,
    scope: SettingsScope,
    rules: PermissionRules,
) -> Result<SettingsFile> {
    let root = known_project(core, project)?;
    blocking(move || project_config::write_rules(&root, scope, &rules)).await
}

/// Reads one instruction file fresh from disk (to reload after an outside edit).
pub async fn instructions_read(core: &Core, project: &str, file: String) -> Result<InstructionDoc> {
    let root = known_project(core, project)?;
    blocking(move || project_config::read_instruction(&root, &file)).await
}

/// Saves `CLAUDE.md` / `AGENTS.md` unless it changed on disk since `expected_stamp` (the
/// stamp the editor loaded; none = the file didn't exist). On a change nothing is written
/// and the file as it is now comes back, so the editor can offer a reload or an overwrite
/// (`force`).
pub async fn instructions_save(
    core: &Core,
    project: &str,
    file: String,
    content: String,
    expected_stamp: Option<String>,
    force: bool,
) -> Result<InstructionSave> {
    let root = known_project(core, project)?;
    blocking(move || {
        project_config::save_instruction_checked(
            &root,
            &file,
            &content,
            expected_stamp.as_deref(),
            force,
        )
    })
    .await
}

/// Your skills, the project's (when given) and the installed plugins'.
pub async fn skills_list(core: &Core, project: Option<String>) -> Result<Vec<SkillInfo>> {
    let root = optional_project(core, project)?;
    blocking(move || {
        Ok(skills::list(
            root.as_deref(),
            providers::home_dir().as_deref(),
        ))
    })
    .await
}

/// A skill's `SKILL.md`, by the id `skills_list` returned.
pub async fn skills_read(core: &Core, project: Option<String>, id: String) -> Result<SkillDoc> {
    let root = optional_project(core, project)?;
    blocking(move || skills::read(root.as_deref(), providers::home_dir().as_deref(), &id)).await
}

/// Creates a skill from a template, for you ("user") or for the project ("project").
pub async fn skills_create(
    core: &Core,
    project: Option<String>,
    scope: String,
    name: String,
    description: String,
) -> Result<SkillInfo> {
    let root = match scope.as_str() {
        "project" => optional_project(core, project)?
            .ok_or_else(|| anyhow!("Choose a project for this skill"))?,
        "user" => providers::home_dir().ok_or_else(|| anyhow!("Couldn't find your home folder"))?,
        _ => return Err(anyhow!("Skills can be created for you or for a project")),
    };
    blocking(move || skills::create(&root, &scope, &name, &description)).await
}

/// Which skills are switched off: everywhere, and in `project` when given.
pub async fn skills_toggles(core: &Core, project: Option<String>) -> Result<SkillToggles> {
    let root = optional_project(core, project)?;
    let dir = core.data_dir().to_path_buf();
    blocking(move || {
        let key = root.as_deref().map(skill_prefs::project_key);
        Ok(skill_prefs::load(&dir).toggles(key.as_deref()))
    })
    .await
}

/// Switches a skill (by the id `skills_list` returned) on or off, "global" (all projects,
/// your own skills) or "project". Only Kvistcode's own list changes: no skill file is
/// touched. Agents pick it up when they next start.
pub async fn skills_set_enabled(
    core: &Core,
    project: Option<String>,
    scope: &str,
    id: String,
    enabled: bool,
) -> Result<SkillToggles> {
    let scope = Scope::parse(scope)?;
    let root = optional_project(core, project)?;
    if scope == Scope::Project && root.is_none() {
        return Err(anyhow!("Choose a project first"));
    }
    let dir = core.data_dir().to_path_buf();
    blocking(move || {
        let listed = skills::list(root.as_deref(), providers::home_dir().as_deref());
        let key = root.as_deref().map(skill_prefs::project_key);
        skill_prefs::set_enabled(&dir, &listed, key.as_deref(), scope, &id, enabled)
    })
    .await
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
/// `list_dirs` / `create_dir` are web-only: the server's folder browser (the desktop app
/// uses the system's folder dialog), the same code as the phone app's `/api/folders`.
pub(crate) const SERVED: Served = &[
    ("discover_projects", Phone),
    ("refresh_projects", Phone),
    ("relocate_project", Phone),
    ("default_projects_folder", Phone),
    ("create_project", Phone),
    ("is_git_repo", Phone),
    ("project_branches", Phone),
    ("list_files", Phone),
    ("list_workspace_files", Phone),
    ("read_workspace_file", Phone),
    ("read_image", Phone),
    ("read_picture", Phone),
    ("project_config", Phone),
    ("project_save_rules", Full),
    ("instructions_read", Phone),
    ("instructions_save", Phone),
    ("skills_list", Phone),
    ("skills_read", Phone),
    ("skills_create", Phone),
    ("skills_toggles", Phone),
    ("skills_set_enabled", Phone),
    ("list_dirs", Phone),
    ("create_dir", Phone),
];

/// The served commands that may carry pictures (the large body limit). Also `instructions_save`:
/// an instructions file (CLAUDE.md, AGENTS.md) can be up to 1 MiB, past the normal limit once escaped as JSON.
pub(crate) const UPLOADS: &[&str] = &["instructions_save"];

#[derive(Deserialize)]
struct RelocateArgs {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct CreateProjectArgs {
    parent: String,
    name: String,
    git: bool,
}

#[derive(Deserialize)]
struct PathArg {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentQueryArgs {
    agent_id: String,
    query: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPathArgs {
    agent_id: String,
    path: String,
}

#[derive(Deserialize)]
struct ProjectArg {
    project: String,
}

#[derive(Deserialize)]
struct SaveRulesArgs {
    project: String,
    scope: SettingsScope,
    rules: PermissionRules,
}

#[derive(Deserialize)]
struct InstructionArgs {
    project: String,
    file: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstructionSaveArgs {
    project: String,
    file: String,
    content: String,
    expected_stamp: Option<String>,
    force: bool,
}

#[derive(Deserialize)]
struct OptionalProjectArg {
    project: Option<String>,
}

#[derive(Deserialize)]
struct SkillReadArgs {
    project: Option<String>,
    id: String,
}

#[derive(Deserialize)]
struct SkillCreateArgs {
    project: Option<String>,
    scope: String,
    name: String,
    description: String,
}

#[derive(Deserialize)]
struct SkillEnabledArgs {
    project: Option<String>,
    scope: String,
    id: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct ListDirsArgs {
    path: Option<String>,
    #[serde(default)]
    hidden: bool,
}

/// Hook commands are shell lines someone wrote; a token typed into one stays off devices
/// paired with phone access.
fn mask_config(mut config: ProjectConfig, level: DeviceLevel) -> ProjectConfig {
    if level != Full {
        for hook in config.settings.iter_mut().flat_map(|s| s.hooks.iter_mut()) {
            hook.command = kvistcode_core::redact::redact_secrets(&hook.command).into_owned();
        }
    }
    config
}

/// Where keys and logins are kept, relative to the home folder.
pub(crate) const CREDENTIAL_PATHS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".password-store",
    ".claude",
    ".claude.json",
    ".codex",
    ".gemini",
    ".grok",
    ".config/gh",
    ".config/gcloud",
    ".config/git/credentials",
    ".local/share/keyrings",
];

/// Kvistcode's own data folders, relative to the home folder (the desktop app's and the
/// server's default ones, which may not be this server's `--data-dir`).
pub(crate) const DATA_PATHS: &[&str] = &[
    ".local/share/dev.armada.app",
    ".local/share/kvistcode-server",
    "Library/Application Support/dev.armada.app",
    "Library/Application Support/kvistcode-server",
    "AppData/Roaming/dev.armada.app",
    "AppData/Roaming/kvistcode-server",
];

/// Kvistcode's own data folders in the home folder `home` ([`DATA_PATHS`]), and on Linux
/// also where `XDG_DATA_HOME` puts them instead.
pub(crate) fn data_paths(home: &Path) -> Vec<PathBuf> {
    let xdg =
        std::env::var_os("XDG_DATA_HOME").filter(|_| cfg!(not(any(windows, target_os = "macos"))));
    data_paths_in(home, xdg.map(PathBuf::from))
}

/// [`data_paths`] with `XDG_DATA_HOME` given (ignored unless a full path, as the apps do).
fn data_paths_in(home: &Path, xdg: Option<PathBuf>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = DATA_PATHS.iter().map(|rel| home.join(rel)).collect();
    if let Some(xdg) = xdg.filter(|x| x.is_absolute()) {
        paths.extend(["dev.armada.app", "kvistcode-server"].map(|name| xdg.join(name)));
    }
    paths
}

/// Whether a `phone` device is refused the Files tab of an agent working in `cwd` (and, with
/// `file`, that file in it). An agent's folder is the device's own choice, so it could
/// otherwise read the secrets it is shown masked: refused are the home folder itself, a data
/// folder or one holding it, anything in a data folder but its worktrees, and the places
/// keys and logins are kept. Paths are canonical.
fn phone_files_refused(
    cwd: &Path,
    file: Option<&Path>,
    data_dirs: &[PathBuf],
    home: Option<&Path>,
) -> bool {
    if home == Some(cwd) {
        return true;
    }
    let in_data = |p: &Path| {
        data_dirs
            .iter()
            .any(|d| p.starts_with(d) && !p.starts_with(d.join("worktrees")))
    };
    let credential = |p: &Path| {
        home.is_some_and(|h| {
            CREDENTIAL_PATHS.iter().any(|rel| {
                let at = h.join(rel);
                p.starts_with(at.canonicalize().unwrap_or(at))
            })
        })
    };
    data_dirs.iter().any(|d| d.starts_with(cwd))
        || in_data(cwd)
        || credential(cwd)
        || file.is_some_and(|f| in_data(f) || credential(f))
}

/// Refuses a `phone` device the Files tab of an agent whose folder is (or holds) where the
/// server keeps secrets, keys or logins (see [`phone_files_refused`]). Full devices may.
fn check_phone_files(call: &Call<'_>, agent_id: &str, rel: Option<&str>) -> Result<(), ApiError> {
    if call.level == Full {
        return Ok(());
    }
    let core = call.core();
    // An unknown agent or a missing file: the command's own error says so.
    let Some(cwd) = core
        .agent(agent_id)
        .ok()
        .and_then(|a| Path::new(&a.cwd).canonicalize().ok())
    else {
        return Ok(());
    };
    let home = providers::home_dir().and_then(|h| h.canonicalize().ok());
    let mut data_dirs: Vec<PathBuf> = core.data_dir().canonicalize().into_iter().collect();
    if let Some(h) = &home {
        data_dirs.extend(data_paths(h).iter().filter_map(|d| d.canonicalize().ok()));
    }
    let file = rel.and_then(|r| cwd.join(r).canonicalize().ok());
    if phone_files_refused(&cwd, file.as_deref(), &data_dirs, home.as_deref()) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Files in your home folder, Kvistcode's data folder or where keys are kept need a browser paired with full access: run `kvistcode-server --pair --full` and open its link.".into(),
        ));
    }
    Ok(())
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        "discover_projects" => to_json(discover_projects(&core).await?),
        "refresh_projects" => to_json(refresh_projects(&core).await?),
        "relocate_project" => {
            let a: RelocateArgs = args(a)?;
            to_json(relocate_project(&core, &a.from, &a.to).await?)
        }
        "default_projects_folder" => to_json(default_projects_folder()),
        "create_project" => {
            let a: CreateProjectArgs = args(a)?;
            // Phone level: the folders it makes follow `create_dir`'s rules (inside the home
            // folder, none hidden, none where keys or data are kept), as does an existing
            // empty folder it turns into a project. Full: anywhere, like the window.
            let parent = if call.level == Full {
                a.parent
            } else {
                let name = newproject::clean_name(&a.name)?;
                folders::creatable_project_parent(&core, &a.parent, &name).await?
            };
            to_json(create_project(&parent, &a.name, a.git).await?)
        }
        "is_git_repo" => {
            let a: PathArg = args(a)?;
            to_json(is_git_repo(&a.path).await)
        }
        "project_branches" => {
            let a: PathArg = args(a)?;
            to_json(project_branches(&a.path).await)
        }
        "list_files" => {
            let a: AgentQueryArgs = args(a)?;
            to_json(list_files(&core, &a.agent_id, &a.query).await?)
        }
        "list_workspace_files" => {
            let a: AgentArg = args(a)?;
            check_phone_files(call, &a.agent_id, None)?;
            to_json(list_workspace_files(&core, &a.agent_id).await?)
        }
        "read_workspace_file" => {
            let a: AgentPathArgs = args(a)?;
            check_phone_files(call, &a.agent_id, Some(&a.path))?;
            to_json(read_workspace_file(&core, a.agent_id, a.path).await?)
        }
        "read_image" => {
            let a: AgentPathArgs = args(a)?;
            to_json(read_image(&core, a.agent_id, a.path).await?)
        }
        "read_picture" => {
            let a: PathArg = args(a)?;
            to_json(read_picture(&core, a.path).await?)
        }
        "project_config" => {
            let a: ProjectArg = args(a)?;
            to_json(mask_config(
                project_config(&core, &a.project).await?,
                call.level,
            ))
        }
        "project_save_rules" => {
            let a: SaveRulesArgs = args(a)?;
            to_json(project_save_rules(&core, &a.project, a.scope, a.rules).await?)
        }
        "instructions_read" => {
            let a: InstructionArgs = args(a)?;
            to_json(instructions_read(&core, &a.project, a.file).await?)
        }
        "instructions_save" => {
            let a: InstructionSaveArgs = args(a)?;
            let saved = instructions_save(
                &core,
                &a.project,
                a.file,
                a.content,
                a.expected_stamp,
                a.force,
            )
            .await?;
            to_json(saved)
        }
        "skills_list" => {
            let a: OptionalProjectArg = args(a)?;
            to_json(skills_list(&core, a.project).await?)
        }
        "skills_read" => {
            let a: SkillReadArgs = args(a)?;
            to_json(skills_read(&core, a.project, a.id).await?)
        }
        "skills_create" => {
            let a: SkillCreateArgs = args(a)?;
            to_json(skills_create(&core, a.project, a.scope, a.name, a.description).await?)
        }
        "skills_toggles" => {
            let a: OptionalProjectArg = args(a)?;
            to_json(skills_toggles(&core, a.project).await?)
        }
        "skills_set_enabled" => {
            let a: SkillEnabledArgs = args(a)?;
            to_json(skills_set_enabled(&core, a.project, &a.scope, a.id, a.enabled).await?)
        }
        "list_dirs" => {
            let a: ListDirsArgs = args(a)?;
            folders::list_dirs(a.path, a.hidden).await
        }
        "create_dir" => {
            let a: PathArg = args(a)?;
            // Phone level: only inside the home folder, never hidden folders, none where keys
            // or data are kept. Full: anywhere the server user may write (projects can live
            // in /srv or /opt).
            folders::create_dir(&core, a.path, call.level != Full).await
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use crate::invoke_tests::Running;
    use crate::DeviceLevel;

    /// A project folder inside the server's temp dir, known to the core (a recent project).
    fn project(s: &Running) -> PathBuf {
        let dir = s.dir.join("proj");
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        crate::ops::remember_project(&s.core, &dir.to_string_lossy()).unwrap();
        dir
    }

    fn p(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn permission_rules_need_full_access_and_project_reads_need_a_known_project() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let root = project(&s);
        let rules = json!({
            "project": p(&root),
            "scope": "local",
            "rules": { "allow": ["Bash(ls)"], "ask": [], "deny": [] },
        });
        let (code, body) = s.invoke("project_save_rules", &phone, rules.clone()).await;
        assert_eq!(code, 403, "{body}");
        assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        assert!(!root.join(".claude/settings.local.json").exists());
        let (code, body) = s.invoke("project_save_rules", &full, rules).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["rules"]["allow"], json!(["Bash(ls)"]));

        let (code, body) = s
            .invoke("project_config", &phone, json!({ "project": p(&root) }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["root"], p(&root));

        // A folder that isn't one of the user's projects is refused.
        let other = s.dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let (code, body) = s
            .invoke("project_config", &phone, json!({ "project": p(&other) }))
            .await;
        assert_eq!(code, 400, "{body}");
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("isn't one of your projects"));

        // Share links never.
        let viewer = s.share();
        let (code, _) = s
            .invoke("project_config", &viewer, json!({ "project": p(&root) }))
            .await;
        assert_eq!(code, 403);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hook_commands_hide_tokens_from_phone_devices() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let root = project(&s);
        let token = "ghp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let hook = format!("curl -H 'X-Token: {token}' https://example.invalid");
        let settings = json!({
            "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": hook }] }] }
        });
        std::fs::write(root.join(".claude/settings.json"), settings.to_string()).unwrap();
        let args = json!({ "project": p(&root) });
        let (code, body) = s.invoke("project_config", &phone, args.clone()).await;
        assert_eq!(code, 200, "{body}");
        assert!(!body.to_string().contains(token), "{body}");
        assert_eq!(body["settings"][0]["hooks"].as_array().unwrap().len(), 1);
        let (_, body) = s.invoke("project_config", &full, args).await;
        assert!(
            body.to_string().contains(token),
            "full access sees the hook as written"
        );
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn instructions_and_project_skills_round_trip() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let root = project(&s);
        let save = |content: &str, stamp: Option<&str>| {
            json!({
                "project": p(&root), "file": "AGENTS.md", "content": content,
                "expectedStamp": stamp, "force": false,
            })
        };
        let (code, body) = s
            .invoke("instructions_save", &phone, save("Be brief.\n", None))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["saved"], true);
        let stamp = body["doc"]["stamp"].clone();
        let read = json!({ "project": p(&root), "file": "AGENTS.md" });
        let (_, body) = s.invoke("instructions_read", &phone, read).await;
        assert_eq!(body["content"], "Be brief.\n");
        // A stale stamp writes nothing and answers the file as it is.
        let (_, body) = s
            .invoke("instructions_save", &phone, save("x", Some("old")))
            .await;
        assert_eq!(body["saved"], false, "{body}");
        assert_eq!(body["doc"]["stamp"], stamp);
        // Only the two instruction files.
        let bad = json!({ "project": p(&root), "file": "../secret" });
        assert_eq!(s.invoke("instructions_read", &phone, bad).await.0, 400);

        let create = json!({
            "project": p(&root), "scope": "project", "name": "release", "description": "Ship it",
        });
        let (code, body) = s.invoke("skills_create", &phone, create).await;
        assert_eq!(code, 200, "{body}");
        assert!(root.join(".claude/skills/release/SKILL.md").is_file());
        let (code, body) = s
            .invoke("skills_toggles", &phone, json!({ "project": p(&root) }))
            .await;
        assert_eq!(code, 200, "{body}");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_projects_and_repo_checks() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s.invoke("default_projects_folder", &phone, json!({})).await;
        assert_eq!(code, 200);
        assert!(body.is_string());
        let parent = s.dir.join("projects");
        std::fs::create_dir_all(&parent).unwrap();
        let new = json!({ "parent": p(&parent), "name": "demo", "git": false });
        let (code, body) = s.invoke("create_project", &phone, new).await;
        assert_eq!(code, 200, "{body}");
        let demo = parent.join("demo");
        assert!(demo.is_dir());
        let (code, body) = s
            .invoke("is_git_repo", &phone, json!({ "path": p(&demo) }))
            .await;
        assert_eq!((code, body), (200, json!(false)));
        // Moving a project nobody uses moves no agent.
        let moved = json!({ "from": "/nowhere/old", "to": p(&demo) });
        let (code, body) = s.invoke("relocate_project", &phone, moved).await;
        assert_eq!((code, body), (200, json!(0)));
        let (code, body) = s.invoke("refresh_projects", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_and_pictures_need_a_real_agent_and_stay_confined() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        for (command, args) in [
            ("list_files", json!({ "agentId": "nope", "query": "" })),
            ("list_workspace_files", json!({ "agentId": "nope" })),
            (
                "read_workspace_file",
                json!({ "agentId": "nope", "path": "a.txt" }),
            ),
            (
                "read_image",
                json!({ "agentId": "nope", "path": "/etc/passwd" }),
            ),
        ] {
            let (code, body) = s.invoke(command, &phone, args).await;
            assert!((400..500).contains(&code), "{command}: {code} {body}");
        }
        // A stored picture is read by its bare file name only.
        let (code, body) = s
            .invoke(
                "read_picture",
                &phone,
                json!({ "path": "../../etc/passwd" }),
            )
            .await;
        assert!((400..500).contains(&code), "{code} {body}");
        // Argument names are the window's (camelCase).
        let snake = json!({ "agent_id": "x", "path": "y" });
        assert_eq!(s.invoke("read_image", &phone, snake).await.0, 400);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_folder_browser_lists_folders_and_creates_them() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let base = std::fs::canonicalize(&s.dir).unwrap().join("browse");
        std::fs::create_dir_all(base.join("repo/.git")).unwrap();
        std::fs::create_dir_all(base.join(".hidden")).unwrap();
        std::fs::write(base.join("file.txt"), "x").unwrap();
        let (code, body) = s
            .invoke("list_dirs", &phone, json!({ "path": p(&base) }))
            .await;
        assert_eq!(code, 200, "{body}");
        let names: Vec<&str> = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["repo"], "folders only, no hidden ones: {body}");
        assert_eq!(body["entries"][0]["isGitRepo"], true);
        let hidden = json!({ "path": p(&base), "hidden": true });
        let (_, body) = s.invoke("list_dirs", &phone, hidden).await;
        assert_eq!(body["entries"].as_array().unwrap().len(), 2, "{body}");
        let (code, body) = s
            .invoke("list_dirs", &phone, json!({ "path": "relative" }))
            .await;
        assert_eq!(code, 400, "{body}");

        let made = base.join("new").join("inner");
        let (code, body) = s
            .invoke("create_dir", &phone, json!({ "path": p(&made) }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(made.is_dir());
        assert_eq!(body["exists"], true);
        let file = json!({ "path": p(&base.join("file.txt")) });
        assert_eq!(s.invoke("create_dir", &phone, file).await.0, 400);
        let viewer = s.share();
        let listing = json!({ "path": p(&base) });
        assert_eq!(s.invoke("list_dirs", &viewer, listing).await.0, 403);
        s.stop().await;
    }

    #[test]
    fn phones_may_not_open_the_home_folder_data_folders_or_key_stores() {
        use super::phone_files_refused as refused;
        let home = Path::new("/h");
        let data = [PathBuf::from("/h/.local/share/kv")];
        let ok = |cwd: &str, file: Option<&str>| {
            !refused(Path::new(cwd), file.map(Path::new), &data, Some(home))
        };
        assert!(ok("/h/code/app", None));
        assert!(ok("/h/code/app", Some("/h/code/app/src/main.rs")));
        // Worktrees live in the data folder and are projects like any other.
        assert!(ok(
            "/h/.local/share/kv/worktrees/app-1",
            Some("/h/.local/share/kv/worktrees/app-1/README.md")
        ));
        assert!(!ok("/h", None), "the home folder");
        assert!(!ok(
            "/h/.local/share/kv",
            Some("/h/.local/share/kv/secrets.json")
        ));
        assert!(!ok("/h/.local", None), "holds the data folder");
        assert!(!ok("/", None));
        assert!(!ok("/h/.local/share/kv/profiles", None));
        assert!(!ok("/h/.ssh", Some("/h/.ssh/id_ed25519")));
        assert!(!ok("/h/.config", Some("/h/.config/gh/hosts.yml")));
        assert!(ok("/h/.config", Some("/h/.config/app/settings.toml")));
    }

    /// Both apps keep their data where `XDG_DATA_HOME` says, when it is set to a full path.
    #[test]
    fn data_folders_follow_xdg_data_home() {
        let home = std::env::temp_dir().join("h");
        let xdg = home.join("xdg");
        let defaults = super::data_paths_in(&home, None);
        assert!(defaults.contains(&home.join(".local/share/kvistcode-server")));
        let moved = super::data_paths_in(&home, Some(xdg.clone()));
        assert!(
            moved.contains(&xdg.join("kvistcode-server"))
                && moved.contains(&xdg.join("dev.armada.app"))
        );
        assert!(
            defaults.iter().all(|d| moved.contains(d)),
            "the defaults stay"
        );
        assert_eq!(super::data_paths_in(&home, Some("xdg".into())), defaults);
    }

    /// An agent's folder is the device's own choice: one in the data folder (where the server
    /// keeps secrets.json) or holding it doesn't open the secrets to a phone device.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn phones_cant_read_the_data_folder_through_the_files_tab() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let mock = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kvistcode-core/tests/mock_acp.py"
        );
        std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        let account = s
            .core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == kvistcode_core::Provider::Grok)
            .unwrap();
        let agent_in = |folder: &Path| kvistcode_core::CreateAgentRequest {
            provider: kvistcode_core::Provider::Grok,
            account_id: account.id.clone(),
            project_path: p(folder),
            prompt: String::new(),
            title: None,
            worktree: false,
            model: None,
            group_id: None,
            custom_agent_id: None,
            permission_mode: None,
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        };
        let data = s.core.data_dir().to_path_buf();
        std::fs::write(data.join("secrets.json"), r#"{"key":"sk-data-secret"}"#).unwrap();
        let in_data = s.core.create_agent(agent_in(&data)).await.unwrap();
        let above = s.core.create_agent(agent_in(&s.dir)).await.unwrap();
        let root = project(&s);
        std::fs::write(root.join("notes.md"), "hello").unwrap();
        let normal = s.core.create_agent(agent_in(&root)).await.unwrap();

        for (agent, path) in [
            (&in_data.id, "secrets.json"),
            (&above.id, "core/secrets.json"),
        ] {
            let read = json!({ "agentId": agent, "path": path });
            let (code, body) = s.invoke("read_workspace_file", &phone, read.clone()).await;
            assert_eq!(code, 403, "{body}");
            assert!(!body.to_string().contains("sk-data-secret"), "{body}");
            assert!(body["error"].as_str().unwrap().contains("--pair --full"));
            let list = json!({ "agentId": agent });
            assert_eq!(s.invoke("list_workspace_files", &phone, list).await.0, 403);
            // A full device may (it may read secrets anyway).
            let (code, body) = s.invoke("read_workspace_file", &full, read).await;
            assert_eq!(code, 200, "{body}");
        }
        // A normal project's Files tab works from a phone.
        let list = json!({ "agentId": normal.id });
        let (code, body) = s.invoke("list_workspace_files", &phone, list).await;
        assert_eq!(code, 200, "{body}");
        let read = json!({ "agentId": normal.id, "path": "notes.md" });
        let (code, body) = s.invoke("read_workspace_file", &phone, read).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["content"], "hello");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_makes_new_projects_only_where_it_may_make_folders() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let base = std::fs::canonicalize(&s.dir).unwrap();
        // A hidden folder it would make, as the parent or as the project: refused, nothing made.
        for (parent, name) in [
            (base.join(".ssh").join("authorized_keys"), "x"),
            (base.join("code").join(".hidden"), "x"),
            (base.join("code"), ".secret"),
        ] {
            let new = json!({ "parent": p(&parent), "name": name, "git": false });
            let (code, body) = s.invoke("create_project", &phone, new).await;
            assert_eq!(code, 400, "{parent:?} {name}: {body}");
            assert!(!parent.join(name).exists());
        }
        assert!(!base.join(".ssh/authorized_keys").exists() && !base.join("code").exists());
        // Outside the home (and temp) folder: refused. (On Windows `/x` isn't a full path;
        // there it goes on the temp folder's drive.)
        let drive = std::env::temp_dir()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        let outside = drive.join(format!("kvistcode-nope-{}", uuid::Uuid::new_v4().simple()));
        let new = json!({ "parent": p(&outside), "name": "x", "git": false });
        let (code, body) = s.invoke("create_project", &phone, new).await;
        assert_eq!(code, 403, "{body}");
        assert!(!outside.exists());
        // Nor where the server keeps its data (here not a default place): no new folder in it,
        // no project in an existing empty one, not through a link either.
        let data = std::fs::canonicalize(s.core.data_dir()).unwrap();
        std::fs::create_dir_all(data.join("empty")).unwrap();
        for (parent, name) in [(data.clone(), "x"), (data.clone(), "empty")] {
            let new = json!({ "parent": p(&parent), "name": name, "git": true });
            let (code, body) = s.invoke("create_project", &phone, new).await;
            assert_eq!(code, 403, "{name}: {body}");
        }
        assert!(!data.join("x").exists() && !data.join("empty").join(".git").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&data, base.join("data-link")).unwrap();
            let new = json!({ "parent": p(&base.join("data-link")), "name": "y", "git": false });
            let (code, body) = s.invoke("create_project", &phone, new).await;
            assert_eq!(code, 403, "{body}");
            assert!(!data.join("y").exists());
        }
        // `..` is resolved before the check, and the folder made is the one checked, even
        // through a link that leads elsewhere.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/", base.join("elsewhere")).unwrap();
            let name = format!("kv-{}", uuid::Uuid::new_v4().simple());
            let parent = base.join("elsewhere").join("..").join("made");
            let new = json!({ "parent": p(&parent), "name": name, "git": false });
            let (code, body) = s.invoke("create_project", &phone, new).await;
            assert_eq!(code, 200, "{body}");
            assert!(base.join("made").join(&name).is_dir());
            assert_eq!(body["path"], p(&base.join("made").join(&name)));
        }
        // A full device may put a project anywhere it may write.
        let parent = base.join("code").join(".hidden");
        let new = json!({ "parent": p(&parent), "name": "x", "git": false });
        let (code, body) = s.invoke("create_project", &full, new).await;
        assert_eq!(code, 200, "{body}");
        assert!(parent.join("x").is_dir());
        s.stop().await;
    }
}
