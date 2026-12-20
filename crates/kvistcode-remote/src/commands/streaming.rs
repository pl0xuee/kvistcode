//! Chunk G: live and powerful things. Terminals (and their output events), the preview
//! proxy and port probes, commands that stream progress (Tauri channels), worktree hook
//! approval, and full-only commands that write files or run commands of the user's choosing
//! (saving workspace files, testing custom agents and MCP servers).
//!
//! Terminals, previews and downloads live as long as the process, one set for it: the desktop
//! app's window and its phone server share them, as do the headless server's browsers.

pub mod preview_proxy;
mod sibling_ports;
pub mod terminal;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use kvistcode_core::files::WorkspaceFileSave;
use kvistcode_core::scripts::{self, ProjectScript};
use kvistcode_core::worktree_hooks::ResolvedWorktreeHooks;
use kvistcode_core::{
    accounts, external_sessions, local, Account, Agent, Core, CustomAgent, KvistcodeEvent,
    McpServer, PullProgress,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::blocking;
use super::settings::{unmask_custom_agent, unmask_mcp_server};
use crate::invoke::DeviceLevel::{self, Full, Phone};
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, Served, UNIT};
use preview_proxy::{Mounts, ProxyInfo};
use terminal::{SpawnSpec, Terminals};

static TERMINALS: LazyLock<Terminals> = LazyLock::new(Terminals::default);
static PREVIEWS: LazyLock<Mounts> = LazyLock::new(Mounts::default);

/// Downloads in flight, by the id the UI gave them.
static PULLS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Terminals a browser opened, with the device that opened them (its token's hash): they end
/// when that device is unpaired, like its previews.
static OPENED_BY: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The process's terminals (the desktop app manages a clone of this as its Tauri state).
pub fn terminals() -> &'static Terminals {
    &TERMINALS
}

/// Notes that the device with token hash `device` opened terminal `id`.
fn opened_by(id: &str, device: String) {
    let mut map = OPENED_BY.lock();
    map.retain(|id, _| TERMINALS.is_open(id));
    map.insert(id.to_string(), device);
}

/// Ends the terminals opened by the paired devices whose token hash `gone` picks.
pub(crate) fn kill_terminals_opened_by(core: &Core, gone: impl Fn(&str) -> bool) {
    let ids: Vec<String> = {
        let mut map = OPENED_BY.lock();
        let ids: Vec<String> = map
            .iter()
            .filter(|(_, device)| gone(device))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            map.remove(id);
        }
        ids
    };
    for id in ids {
        // Already ended by itself: nothing to do.
        let _ = TERMINALS.kill(core, &id);
    }
}

/// The previews served on the headless server's own origin (`/preview/<cap>/`).
pub fn previews() -> &'static Mounts {
    &PREVIEWS
}

/// At exit: ends every terminal and preview (blocks for about a second at most).
pub fn shutdown() {
    PREVIEWS.stop_all();
    TERMINALS.kill_all();
}

// ---- terminals and scripts ----------------------------------------------------------

/// The agent's folder (its worktree if it has one); it must still exist.
fn agent_dir(core: &Core, agent_id: &str) -> Result<PathBuf> {
    let agent = core.agent(agent_id)?;
    let dir = PathBuf::from(&agent.cwd);
    if !dir.is_dir() {
        return Err(anyhow!("{} no longer exists", agent.cwd));
    }
    Ok(dir)
}

/// The user's login shell, plus the arguments that run `command` (or an interactive
/// session when `None`) as a login shell so PATH setup in the profile applies.
fn shell_invocation(command: Option<&str>) -> (OsString, Vec<OsString>) {
    #[cfg(windows)]
    {
        let program = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
        let args = command
            .map(|c| vec!["/C".into(), c.into()])
            .unwrap_or_default();
        (program, args)
    }
    #[cfg(not(windows))]
    {
        let program = std::env::var_os("SHELL")
            .filter(|s| std::path::Path::new(s).is_absolute() && std::path::Path::new(s).is_file())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut args: Vec<OsString> = vec!["-l".into()];
        if let Some(c) = command {
            args.push("-c".into());
            args.push(c.into());
        }
        (program, args)
    }
}

/// The variables a terminal's shell drops and sets: the same hygiene as the agents, so no
/// AppImage runtime leaks into it.
fn shell_env() -> (Vec<String>, Vec<(String, String)>) {
    let mut env_remove = Vec::new();
    let mut env = Vec::new();
    for (name, value) in kvistcode_core::childenv::appimage_env_changes(std::env::vars_os()) {
        let name = name.to_string_lossy().into_owned();
        match value {
            Some(v) => env.push((name, v.to_string_lossy().into_owned())),
            None => env_remove.push(name),
        }
    }
    (env_remove, env)
}

/// Opens a terminal in the agent's folder: an interactive login shell, or, with
/// `script_id`, one of the project's detected scripts. Returns the terminal id.
pub fn workspace_terminal_open(
    core: &Core,
    terminals: &Terminals,
    agent_id: &str,
    script_id: Option<&str>,
) -> Result<String> {
    let dir = agent_dir(core, agent_id)?;
    let command = match script_id {
        Some(id) => Some(
            scripts::find_script(&dir, id)
                .ok_or_else(|| anyhow!("That script isn't in this project any more"))?
                .command,
        ),
        None => None,
    };
    let (program, args) = shell_invocation(command.as_deref());
    let (env_remove, env) = shell_env();
    // The folder's build output stays while a script runs (a dev server, a build), and while
    // a shell runs a command; a shell waiting at its prompt uses nothing.
    let id_slot = Arc::new(std::sync::OnceLock::<String>::new());
    let hold = if command.is_some() {
        core.hold_folder(&dir)
    } else {
        let (terminals, id_slot) = (terminals.clone(), id_slot.clone());
        core.hold_folder_while(&dir, move || {
            id_slot.get().is_none_or(|id| terminals.runs_a_command(id))
        })
    };
    let spec = SpawnSpec {
        program,
        args,
        env_remove,
        env,
        cwd: Some(dir),
    };
    let id = terminals.spawn(core.clone(), spec, move |_| drop(hold))?;
    let _ = id_slot.set(id.clone());
    Ok(id)
}

/// What "Open in terminal" runs: the agent's own session reopened in its provider's CLI,
/// signed in as the agent's account (its profile folder; for a dedicated account, none of the
/// provider keys the user exported). Refused while a turn runs, which the CLI would fork.
fn resume_spec(agent: &Agent, account: &Account, dir: PathBuf) -> Result<SpawnSpec> {
    if agent.status.is_busy() {
        return Err(anyhow!(
            "The agent is working. Open it in a terminal once it has finished."
        ));
    }
    let command = agent
        .session_id
        .as_deref()
        .and_then(|id| external_sessions::terminal_command(agent.provider, id))
        .ok_or_else(|| anyhow!("This agent's session can't be opened in a terminal"))?;
    let (program, args) = shell_invocation(Some(&command));
    let (mut env_remove, mut env) = shell_env();
    env_remove.extend(accounts::env_to_remove(account));
    env.extend(accounts::account_env(account));
    Ok(SpawnSpec {
        program,
        args,
        env_remove,
        env,
        cwd: Some(dir),
    })
}

/// Reopens the agent's session in its provider's CLI in a new terminal in the agent's folder
/// (see [`resume_spec`]). Returns the terminal id.
pub fn agent_resume_terminal(core: &Core, terminals: &Terminals, agent_id: &str) -> Result<String> {
    let agent = core.agent(agent_id)?;
    let account = core.account(&agent.account_id)?;
    let dir = agent_dir(core, agent_id)?;
    let spec = resume_spec(&agent, &account, dir.clone())?;
    // The folder's build output stays while the CLI runs.
    let hold = core.hold_folder(&dir);
    terminals.spawn(core.clone(), spec, move |_| drop(hold))
}

/// Runnable commands detected in the agent's folder.
pub async fn workspace_scripts(core: &Core, agent_id: &str) -> Result<Vec<ProjectScript>> {
    let dir = agent_dir(core, agent_id)?;
    blocking(move || Ok(scripts::detect_scripts(&dir))).await
}

// ---- port probes --------------------------------------------------------------------

/// Which of `ports` accept a TCP connection on loopback right now (a quick connect with a
/// short timeout, IPv4 then IPv6). Backs the Preview tab: only servers that are really up
/// are offered, and never Kvistcode's own server. At most 32 ports are probed per call.
pub async fn probe_ports(ports: Vec<u16>) -> Vec<u16> {
    blocking(move || {
        Ok(ports
            .into_iter()
            .take(32)
            .filter(|&p| p != 0 && !preview_proxy::is_own_port(p) && port_is_listening(p))
            .collect())
    })
    .await
    .unwrap_or_default()
}

fn port_is_listening(port: u16) -> bool {
    let f = port_families(port);
    f.v4 || f.v6
}

/// Which loopback address families accept a connection on one port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PortFamilies {
    pub port: u16,
    /// 127.0.0.1 accepts.
    pub v4: bool,
    /// [::1] accepts.
    pub v6: bool,
}

fn port_families(port: u16) -> PortFamilies {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
    let up = |ip: IpAddr| {
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(250)).is_ok()
    };
    PortFamilies {
        port,
        v4: up(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        v6: up(IpAddr::V6(Ipv6Addr::LOCALHOST)),
    }
}

/// Like `probe_ports`, but says which loopback families accept, for every port given that has at
/// least one. Dev servers often bind only `::1` (Node's "localhost") or only `127.0.0.1`, and a
/// preview must load the family that is actually listening. At most 32 ports per call.
pub async fn probe_loopback(ports: Vec<u16>) -> Vec<PortFamilies> {
    blocking(move || {
        Ok(ports
            .into_iter()
            .take(32)
            .filter(|&p| p != 0 && !preview_proxy::is_own_port(p))
            .map(port_families)
            .filter(|f| f.v4 || f.v6)
            .collect())
    })
    .await
    .unwrap_or_default()
}

// ---- model downloads ----------------------------------------------------------------

/// Downloads a model into Ollama, reporting progress to `on_progress`. Resolves when it
/// finishes, fails or is cancelled via [`cancel_local_pull`].
pub async fn pull_local_model(
    base_url: String,
    model: String,
    pull_id: String,
    on_progress: impl FnMut(PullProgress) + Send + 'static,
) -> Result<()> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut pulls = PULLS.lock();
        if pulls.contains_key(&pull_id) {
            return Err(anyhow!("That download is already running"));
        }
        pulls.insert(pull_id.clone(), cancel.clone());
    }
    let result =
        blocking(move || local::pull_ollama(&base_url, &model, &cancel, on_progress)).await;
    PULLS.lock().remove(&pull_id);
    result
}

pub fn cancel_local_pull(pull_id: &str) {
    if let Some(flag) = PULLS.lock().get(pull_id) {
        flag.store(true, Ordering::SeqCst);
    }
}

/// Whether a browser paired with phone access may download into the server at `base_url`:
/// one on this machine, or the server of a local model account set up here. (Full access may
/// also use any other server on the local network, like the desktop app.)
fn phone_may_pull(core: &Core, base_url: &str) -> Result<bool> {
    let url = local::normalize_url(base_url)?;
    if local::is_loopback(&url) {
        return Ok(true);
    }
    Ok(core.accounts()?.iter().any(|a| {
        a.local
            .as_ref()
            .and_then(|l| local::normalize_url(&l.base_url).ok())
            .is_some_and(|known| known == url)
    }))
}

// ---- worktree hooks -----------------------------------------------------------------

/// Resolves effective worktree hooks (user Settings + detected repo config) for a project.
pub async fn get_worktree_hooks(
    core: &Core,
    project_path: String,
) -> Result<ResolvedWorktreeHooks> {
    let core = core.clone();
    blocking(move || core.get_worktree_hooks(&project_path)).await
}

/// Trusts a repo's worktree script hash for a project, or revokes trust when `script_hash` is None.
pub async fn set_worktree_hooks_trust(
    core: &Core,
    project_path: String,
    script_hash: Option<String>,
) -> Result<ResolvedWorktreeHooks> {
    let core = core.clone();
    blocking(move || core.set_worktree_hooks_trust(&project_path, script_hash)).await
}

/// Approves repo-defined worktree hooks for an agent waiting on trust and starts setup.
pub async fn approve_worktree_hooks(
    core: &Core,
    agent_id: &str,
    trust_always: bool,
) -> Result<Agent> {
    core.approve_worktree_hooks(agent_id, trust_always).await
}

/// Retries a failed worktree setup for an agent.
pub async fn retry_worktree_setup(core: &Core, agent_id: &str) -> Result<Agent> {
    core.retry_worktree_setup(agent_id).await
}

/// Skips worktree setup commands for an agent and proceeds with starting it.
pub async fn skip_worktree_hooks(core: &Core, agent_id: &str) -> Result<Agent> {
    core.skip_worktree_hooks(agent_id).await
}

// ---- files and tests ----------------------------------------------------------------

/// Saves edits to a single file inside an agent's workspace (checking `expected_stamp`).
pub async fn save_workspace_file(
    core: &Core,
    agent_id: String,
    path: String,
    content: String,
    expected_stamp: Option<String>,
) -> Result<WorkspaceFileSave> {
    let core = core.clone();
    blocking(move || {
        core.save_workspace_file(&agent_id, &path, &content, expected_stamp.as_deref())
    })
    .await
}

/// Launches a custom agent definition and completes the ACP handshake.
pub async fn test_custom_agent(core: &Core, agent: CustomAgent) -> Result<String> {
    core.test_custom_agent(agent).await
}

/// Connects to an MCP server and lists its tools ("Test connection").
pub async fn test_mcp_server(core: &Core, server: McpServer) -> Result<String> {
    core.test_mcp_server(server).await
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("workspace_terminal_open", Full),
    ("agent_resume_terminal", Full),
    ("terminal_write", Full),
    ("terminal_resize", Full),
    ("terminal_kill", Full),
    ("workspace_scripts", Phone),
    ("probe_ports", Phone),
    ("probe_loopback", Phone),
    ("preview_proxy_start", Full),
    ("preview_proxy_stop", Full),
    ("pull_local_model", Phone),
    ("cancel_local_pull", Phone),
    ("save_workspace_file", Full),
    ("get_worktree_hooks", Phone),
    ("set_worktree_hooks_trust", Full),
    ("approve_worktree_hooks", Full),
    ("retry_worktree_setup", Full),
    ("skip_worktree_hooks", Phone),
    ("test_custom_agent", Full),
    ("test_mcp_server", Full),
];

/// The served commands that may carry pictures (the large body limit). Also `save_workspace_file`:
/// a file the Files tab saves can be up to 512 KB, past the normal limit once escaped as JSON.
pub(crate) const UPLOADS: &[&str] = &["save_workspace_file"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalOpenArgs {
    agent_id: String,
    script_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalWriteArgs {
    terminal_id: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalResizeArgs {
    terminal_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalArgs {
    terminal_id: String,
}

#[derive(Deserialize)]
struct PortsArgs {
    ports: Vec<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewStartArgs {
    agent_id: String,
    target: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewStopArgs {
    agent_id: String,
    token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullArgs {
    base_url: String,
    model: String,
    pull_id: String,
    /// The id the browser listens for progress on (`{"type": "channel", "id": ...}` messages
    /// on its event stream), where Tauri passes a channel.
    on_progress: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullIdArgs {
    pull_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveArgs {
    agent_id: String,
    path: String,
    content: String,
    expected_stamp: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectArgs {
    project_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrustArgs {
    project_path: String,
    script_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApproveArgs {
    agent_id: String,
    trust_always: bool,
}

#[derive(Deserialize)]
struct CustomAgentArgs {
    agent: CustomAgent,
}

#[derive(Deserialize)]
struct McpArgs {
    server: McpServer,
}

/// Longest channel id a browser may pick.
const MAX_CHANNEL_ID: usize = 64;

/// Progress updates sent per second at most while a download runs (Ollama reports far more
/// often); a change of step, the end and errors always go out.
const PULL_PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// Sends `pull_local_model`'s progress to the browser's event stream, as a channel message.
fn pull_progress_sender(
    remote: Arc<crate::Remote>,
    channel: String,
) -> impl FnMut(PullProgress) + Send + 'static {
    let mut last: Option<(Instant, String)> = None;
    move |p: PullProgress| {
        let urgent = p.done
            || p.error.is_some()
            || last.as_ref().is_none_or(|(at, status)| {
                *status != p.status || at.elapsed() >= PULL_PROGRESS_EVERY
            });
        if !urgent {
            return;
        }
        last = Some((Instant::now(), p.status.clone()));
        let msg = json!({ "type": "channel", "id": channel, "message": p });
        remote.publish_desktop(msg.to_string());
    }
}

/// Runs one of [`SERVED`]. Each arm only reads the arguments and calls the shared function;
/// anything the window may do that a browser must not stays out of the arms.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        "workspace_terminal_open" => {
            let a: TerminalOpenArgs = args(a)?;
            let id =
                workspace_terminal_open(&core, terminals(), &a.agent_id, a.script_id.as_deref())?;
            opened_by(&id, crate::hash_token(call.token));
            to_json(id)
        }
        "agent_resume_terminal" => {
            let a: AgentArg = args(a)?;
            let id = agent_resume_terminal(&core, terminals(), &a.agent_id)?;
            opened_by(&id, crate::hash_token(call.token));
            to_json(id)
        }
        "terminal_write" => {
            let a: TerminalWriteArgs = args(a)?;
            terminals().write(&a.terminal_id, &a.data)?;
            Ok(UNIT)
        }
        "terminal_resize" => {
            let a: TerminalResizeArgs = args(a)?;
            terminals().resize(&a.terminal_id, a.cols, a.rows)?;
            Ok(UNIT)
        }
        "terminal_kill" => {
            let a: TerminalArgs = args(a)?;
            terminals().kill(&core, &a.terminal_id)?;
            Ok(UNIT)
        }
        "workspace_scripts" => {
            let a: AgentArg = args(a)?;
            to_json(workspace_scripts(&core, &a.agent_id).await?)
        }
        "probe_ports" => {
            let a: PortsArgs = args(a)?;
            to_json(probe_ports(a.ports).await)
        }
        "probe_loopback" => {
            let a: PortsArgs = args(a)?;
            to_json(probe_loopback(a.ports).await)
        }
        "preview_proxy_start" => {
            let a: PreviewStartArgs = args(a)?;
            let info: ProxyInfo = previews()
                .start(&a.agent_id, &a.target, &crate::hash_token(call.token))
                .map_err(|e| anyhow!(e))?;
            to_json(info)
        }
        "preview_proxy_stop" => {
            let a: PreviewStopArgs = args(a)?;
            previews().stop(&a.agent_id, a.token.as_deref());
            Ok(UNIT)
        }
        "pull_local_model" => {
            let a: PullArgs = args(a)?;
            if a.on_progress.is_empty() || a.on_progress.len() > MAX_CHANNEL_ID {
                return Err(anyhow!("Invalid progress channel").into());
            }
            if call.level != DeviceLevel::Full && !phone_may_pull(&core, &a.base_url)? {
                return Err(anyhow!(
                    "Downloading into a server on another computer needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link."
                )
                .into());
            }
            let progress = pull_progress_sender(call.remote.clone(), a.on_progress);
            pull_local_model(a.base_url, a.model, a.pull_id, progress).await?;
            Ok(UNIT)
        }
        "cancel_local_pull" => {
            let a: PullIdArgs = args(a)?;
            cancel_local_pull(&a.pull_id);
            Ok(UNIT)
        }
        "save_workspace_file" => {
            let a: SaveArgs = args(a)?;
            to_json(
                save_workspace_file(&core, a.agent_id, a.path, a.content, a.expected_stamp).await?,
            )
        }
        "get_worktree_hooks" => {
            let a: ProjectArgs = args(a)?;
            to_json(get_worktree_hooks(&core, a.project_path).await?)
        }
        "set_worktree_hooks_trust" => {
            let a: TrustArgs = args(a)?;
            to_json(set_worktree_hooks_trust(&core, a.project_path, a.script_hash).await?)
        }
        "approve_worktree_hooks" => {
            let a: ApproveArgs = args(a)?;
            to_json(approve_worktree_hooks(&core, &a.agent_id, a.trust_always).await?)
        }
        "retry_worktree_setup" => {
            let a: AgentArg = args(a)?;
            to_json(retry_worktree_setup(&core, &a.agent_id).await?)
        }
        "skip_worktree_hooks" => {
            let a: AgentArg = args(a)?;
            to_json(skip_worktree_hooks(&core, &a.agent_id).await?)
        }
        "test_custom_agent" => {
            let CustomAgentArgs { mut agent } = args(a)?;
            let settings = core.settings()?;
            let saved = settings.custom_agents.iter().find(|c| c.id == agent.id);
            unmask_custom_agent(&mut agent, saved);
            to_json(test_custom_agent(&core, agent).await?)
        }
        "test_mcp_server" => {
            let McpArgs { mut server } = args(a)?;
            let settings = core.settings()?;
            let saved = settings.mcp_servers.iter().find(|s| s.id == server.id);
            unmask_mcp_server(&mut server, saved);
            to_json(test_mcp_server(&core, server).await?)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent:
/// terminal output and exits (the workspace panel's shells, logins and installs), for full
/// devices only (see [`full_only`]).
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::TerminalOutput { .. } | KvistcodeEvent::TerminalExit { .. } => {
            serde_json::to_string(event).ok()
        }
        _ => None,
    }
}

/// Of [`desktop_event`]'s events, those only full devices' desktop web app streams get
/// ([`crate::Remote::publish_full`]): terminals are full-only, and a shell prints anything,
/// secrets included (raw, never redacted).
pub(crate) fn full_only(event: &KvistcodeEvent) -> bool {
    matches!(
        event,
        KvistcodeEvent::TerminalOutput { .. } | KvistcodeEvent::TerminalExit { .. }
    )
}

#[cfg(test)]
mod tests;
