//! Chunk E: accounts and providers. Adding, checking and switching accounts, provider
//! detection and installs, provider logins, agent tool updates, companion tools, the ACP
//! registry and local models.
//!
//! The desktop app runs installs and sign-ins in its terminal window. Over HTTP an install
//! streams its output as the same terminal events (`tasks`), and a sign-in runs the
//! provider's no-browser sign-in and hands its link and code to the page (`browser_signin`).

mod browser_signin;
mod pty;
mod tasks;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use kvistcode_core::companions::{self, CompanionInfo, InstallPlan};
use kvistcode_core::hardware::{self, Hardware};
use kvistcode_core::local_health::{self, LocalHealth, SpeedResult};
use kvistcode_core::local_prefs::{self, LocalPrefs};
use kvistcode_core::redact::redact_secrets;
use kvistcode_core::registry::{self, RegistryAgent};
use kvistcode_core::{
    accounts, local, providers, toolchain, Account, Agent, Core, CreateAccountRequest, CustomAgent,
    KvistcodeEvent, LocalKind, LocalProbe, LocalServer, Provider, ProviderInfo,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{blocking, ProviderCache};
use crate::invoke::DeviceLevel::{Full, Phone};
use crate::invoke::{args, not_served, to_json, Answer, Call, Served, UNIT};
use crate::Remote;

// ---- providers -----------------------------------------------------------------

/// Detects the agent CLIs again and tells every window.
pub async fn detect_providers(core: &Core, cache: &ProviderCache) -> Vec<ProviderInfo> {
    let providers = cache.refresh().await;
    core.emit(KvistcodeEvent::ProvidersChanged {
        providers: providers.clone(),
    });
    providers
}

/// Looks for newer releases of Kvistcode's agent tools now (the background check runs every
/// few hours) and returns the providers with what was found.
pub async fn check_tool_updates(core: &Core, cache: &ProviderCache) -> Result<Vec<ProviderInfo>> {
    let log: toolchain::Log = Arc::new(|_| {});
    toolchain::check_updates(&log).await?;
    Ok(detect_providers(core, cache).await)
}

/// What `update_tool` installs: the newest release, or with `rollback` the version this
/// Kvistcode was tested with.
pub fn update_target(rollback: Option<bool>) -> toolchain::UpdateTarget {
    if rollback.unwrap_or(false) {
        toolchain::UpdateTarget::Baseline
    } else {
        toolchain::UpdateTarget::Latest
    }
}

/// Cursor has no npm package: its own install script runs in a terminal, where the person
/// sees the command first and can answer anything it asks. The script, when that's the case.
pub fn terminal_install_script(provider: Provider, data_dir: &Path) -> Option<String> {
    (provider == Provider::Cursor && cfg!(unix) && providers::find_cli(provider).is_none())
        .then(|| providers::install_command(provider, data_dir))
}

// ---- companion software ---------------------------------------------------------

/// Tools agents and projects commonly need (git, ripgrep…), which are installed, and how
/// each could be installed. Works without a network.
pub async fn list_companions() -> Vec<CompanionInfo> {
    companions::list().await
}

/// The program and arguments that install companion `id`, from the catalog (never from the
/// caller). `command` is the one the person confirmed: nothing runs if the fresh plan differs.
pub async fn companion_install(
    id: &str,
    command: &str,
) -> Result<(PathBuf, Vec<String>, InstallPlan), String> {
    let plan = companions::confirmed_plan_for(id, command).await?;
    let (exe, args) = companions::run_command(&plan)?;
    Ok((exe, args, plan))
}

// ---- the ACP registry -------------------------------------------------------------

/// The agents listed in the official ACP Registry (fetched now, never cached).
pub async fn acp_registry_list() -> Result<Vec<RegistryAgent>> {
    registry::list().await
}

/// Sets up one registry agent (Node.js, or a checksum-verified download) and returns the
/// custom agent to save. `version` is the one the person saw.
pub async fn acp_registry_prepare(core: &Core, id: &str, version: &str) -> Result<CustomAgent> {
    registry::prepare(core.data_dir(), id, version).await
}

// ---- accounts --------------------------------------------------------------------

pub async fn create_account(core: &Core, req: CreateAccountRequest) -> Result<Account> {
    core.create_account(req).await
}

pub fn update_account(core: &Core, account_id: &str, name: &str, color: &str) -> Result<Account> {
    core.update_account(account_id, name, color)
}

/// Replaces an API-key account's key (stored in the secret store, never returned).
pub async fn update_account_key(core: &Core, account_id: &str, api_key: &str) -> Result<Account> {
    core.update_account_key(account_id, api_key).await
}

pub fn delete_account(core: &Core, account_id: &str) -> Result<()> {
    core.delete_account(account_id)
}

pub async fn check_account(core: &Core, account_id: &str) -> Result<Account> {
    core.check_account(account_id).await
}

pub async fn switch_account(core: &Core, agent_id: &str, account_id: &str) -> Result<Agent> {
    core.switch_account(agent_id, account_id).await
}

/// The provider's own sign-in for an account, as the desktop app runs it in its terminal.
pub struct LoginPlan {
    pub account: Account,
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// The account's profile; the user's own exported provider keys are removed
    /// (`env_remove`) so they can't leak into this account's sign-in.
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

/// What the desktop's sign-in runs for `account_id` (its profile folder is created first).
pub fn login_plan(core: &Core, account_id: &str) -> Result<LoginPlan> {
    let account = core.account(account_id)?;
    if let Some(dir) = account.config_dir.as_deref().filter(|_| !account.is_system) {
        std::fs::create_dir_all(dir).map_err(|e| anyhow!("creating {dir}: {e}"))?;
    }
    let (program, args) =
        accounts::login_command(account.provider, core.data_dir()).ok_or_else(|| {
            anyhow!("Custom agents handle sign-in themselves; see the agent's own documentation.")
        })?;
    let exe = providers::resolve_program(&program).ok_or_else(|| {
        anyhow!(
            "{} isn't installed. Install it from Settings → Providers, then try again.",
            account.provider.display_name()
        )
    })?;
    Ok(LoginPlan {
        env_remove: accounts::env_to_remove(&account),
        env: accounts::account_env(&account),
        account,
        exe,
        args,
    })
}

/// The sign-in as a command line a person could run: the account's own settings folder
/// first (`CLAUDE_CONFIG_DIR=…`; without it the command signs into the default profile),
/// then the program and arguments, quoted where they contain spaces. Never shows API keys
/// or other credentials: only the folder variables.
pub fn login_command_line(account: &Account, exe: &Path, args: &[String]) -> String {
    fn quote(s: &str) -> String {
        if s.is_empty() || s.contains(|c: char| c.is_whitespace() || "\"'$`\\".contains(c)) {
            format!("'{}'", s.replace('\'', "'\\''"))
        } else {
            s.to_string()
        }
    }
    let mut parts: Vec<String> = accounts::account_env(account)
        .into_iter()
        .filter(|(k, _)| k.ends_with("_DIR") || k.ends_with("_HOME"))
        .map(|(k, v)| format!("{k}={}", quote(&v)))
        .collect();
    parts.push(quote(&exe.to_string_lossy()));
    parts.extend(args.iter().map(|a| quote(a)));
    parts.join(" ")
}

// ---- local model servers -----------------------------------------------------------

/// Probes the default Ollama and LM Studio addresses, and Omarchy's models.
pub async fn detect_local_servers() -> Result<Vec<LocalProbe>> {
    blocking(|| Ok(local::detect())).await
}

/// Probes one server (an address typed in the Add dialog; `api_key` is its optional token).
pub async fn probe_local_server(
    kind: LocalKind,
    base_url: String,
    api_key: Option<String>,
) -> Result<LocalProbe> {
    let server = local::validate(&LocalServer { kind, base_url })?;
    blocking(move || {
        Ok(local::probe(
            &server,
            api_key.as_deref().filter(|k| !k.trim().is_empty()),
        ))
    })
    .await
}

/// The server and API key of a local account.
fn account_server(core: &Core, account_id: &str) -> Result<(LocalServer, Option<String>)> {
    let account = core.account(account_id)?;
    let server = account
        .local
        .ok_or_else(|| anyhow!("This isn't a local model account"))?;
    Ok((server, accounts::get_api_key(account_id)))
}

/// Probes the server of an existing local account (live model list).
pub async fn probe_local_account(core: &Core, account_id: &str) -> Result<LocalProbe> {
    let (server, key) = account_server(core, account_id)?;
    blocking(move || Ok(local::probe(&server, key.as_deref()))).await
}

/// RAM, GPU and free disk space on this computer.
pub async fn local_hardware() -> Result<Hardware> {
    blocking(|| Ok(hardware::detect())).await
}

/// Health, loaded models and fix instructions for a local account's server.
pub async fn local_health_account(core: &Core, account_id: &str) -> Result<LocalHealth> {
    let (server, key) = account_server(core, account_id)?;
    blocking(move || Ok(local_health::health(&server, key.as_deref()))).await
}

/// Generates a few tokens to measure how fast a model runs.
pub async fn local_speed_test(core: &Core, account_id: &str, model: String) -> Result<SpeedResult> {
    let (server, key) = account_server(core, account_id)?;
    blocking(move || local_health::speed_test(&server, key.as_deref(), &model)).await
}

/// Frees the memory of a loaded model.
pub async fn local_unload_model(core: &Core, account_id: &str, model: String) -> Result<()> {
    let (server, key) = account_server(core, account_id)?;
    blocking(move || local_health::unload(&server, key.as_deref(), &model)).await
}

/// Deletes an Ollama model (and the larger-window copies Kvistcode made of it).
pub async fn local_delete_model(core: &Core, account_id: &str, model: String) -> Result<()> {
    let (server, _) = account_server(core, account_id)?;
    blocking(move || local_health::delete_model(&server, &model)).await
}

pub fn get_local_prefs(core: &Core) -> LocalPrefs {
    local_prefs::load(core.data_dir())
}

pub fn set_local_prefs(core: &Core, prefs: &LocalPrefs) -> Result<()> {
    local_prefs::save(core.data_dir(), prefs)
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("detect_providers", Phone),
    ("install_provider", Full),
    ("install_missing", Full),
    ("install_providers", Full),
    ("check_tool_updates", Phone),
    ("update_tool", Full),
    ("list_companions", Phone),
    ("install_companion", Full),
    ("acp_registry_list", Phone),
    ("acp_registry_prepare", Full),
    ("create_account", Full),
    ("update_account", Full),
    ("update_account_key", Full),
    ("delete_account", Full),
    ("check_account", Phone),
    ("switch_account", Phone),
    ("login_account", Full),
    ("detect_local_servers", Phone),
    ("probe_local_server", Full),
    ("probe_local_account", Phone),
    ("local_hardware", Phone),
    ("local_health_account", Phone),
    ("local_speed_test", Phone),
    ("local_unload_model", Phone),
    ("local_delete_model", Full),
    ("get_local_prefs", Phone),
    ("set_local_prefs", Phone),
    // Web app only: the installs and sign-ins above, while they run.
    ("task_input", Full),
    ("task_stop", Full),
    ("signin_status", Full),
    ("signin_code", Full),
    ("signin_cancel", Full),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

/// Hides a password in a local model server's address (as `get_state` does).
fn mask_account(mut account: Account) -> Account {
    if let Some(local) = account.local.as_mut() {
        local.base_url = redact_secrets(&local.base_url).into_owned();
    }
    account
}

fn mask_probe(mut probe: LocalProbe) -> LocalProbe {
    probe.base_url = redact_secrets(&probe.base_url).into_owned();
    probe.error = probe.error.map(|e| redact_secrets(&e).into_owned());
    probe
}

/// After an install: detect the agent CLIs again and tell every window.
fn after_install(remote: &Arc<Remote>) -> impl Fn(Option<i32>) + Send + Sync + 'static {
    let remote = remote.clone();
    move |code| {
        tracing::info!(?code, "install from the web app finished");
        let remote = remote.clone();
        remote.handle.clone().spawn(async move {
            detect_providers(&remote.core(), &remote.providers).await;
        });
    }
}

#[derive(Deserialize)]
struct ProviderArg {
    provider: Provider,
}

#[derive(Deserialize)]
struct ProvidersArg {
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
struct UpdateToolArgs {
    provider: Provider,
    rollback: Option<bool>,
}

#[derive(Deserialize)]
struct CompanionArgs {
    id: String,
    command: String,
}

#[derive(Deserialize)]
struct RegistryArgs {
    id: String,
    version: String,
}

#[derive(Deserialize)]
struct CreateAccountArgs {
    req: CreateAccountRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountArg {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateAccountArgs {
    account_id: String,
    name: String,
    color: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountKeyArgs {
    account_id: String,
    api_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchArgs {
    agent_id: String,
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeServerArgs {
    kind: LocalKind,
    base_url: String,
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelArgs {
    account_id: String,
    model: String,
}

#[derive(Deserialize)]
struct PrefsArgs {
    prefs: LocalPrefs,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskInputArgs {
    terminal_id: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskArg {
    terminal_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SigninStatusArgs {
    signin_id: String,
    after: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SigninCodeArgs {
    signin_id: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SigninArg {
    signin_id: String,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let remote = call.remote;
    let core = call.core();
    match command {
        "detect_providers" => to_json(detect_providers(&core, &remote.providers).await),
        "check_tool_updates" => to_json(check_tool_updates(&core, &remote.providers).await?),
        "install_provider" => {
            let ProviderArg { provider } = args(a)?;
            tracing::info!(
                provider = provider.as_str(),
                "installing provider from the web app"
            );
            let data_dir = core.data_dir().to_path_buf();
            if let Some(script) = terminal_install_script(provider, &data_dir) {
                let spec = pty::Spec {
                    program: "bash".into(),
                    args: vec!["-c".into(), script],
                    env_remove: Vec::new(),
                    env: Vec::new(),
                    cwd: None,
                    cols: 100,
                    rows: 30,
                };
                let (id, _) = tasks::spawn_pty(remote, spec, None, after_install(remote))?;
                return to_json(id);
            }
            to_json(tasks::spawn_job(
                remote,
                move |log| async move { toolchain::install(provider, &data_dir, log).await },
                after_install(remote),
            ))
        }
        "install_missing" => {
            let data_dir = core.data_dir().to_path_buf();
            to_json(tasks::spawn_job(
                remote,
                move |log| async move { toolchain::install_missing(&data_dir, log).await },
                after_install(remote),
            ))
        }
        "install_providers" => {
            let ProvidersArg { providers } = args(a)?;
            // Refuse a bad request now, with a plain message, instead of inside the log.
            let providers = toolchain::plan_set(&providers)?;
            let data_dir = core.data_dir().to_path_buf();
            let each = after_install(remote);
            to_json(tasks::spawn_job(
                remote,
                move |log| async move {
                    toolchain::install_set(&providers, &data_dir, log, move |_| each(None)).await
                },
                after_install(remote),
            ))
        }
        "update_tool" => {
            let a: UpdateToolArgs = args(a)?;
            let (provider, target) = (a.provider, update_target(a.rollback));
            tracing::info!(
                provider = provider.as_str(),
                ?target,
                "updating tool from the web app"
            );
            let data_dir = core.data_dir().to_path_buf();
            to_json(tasks::spawn_job(
                remote,
                move |log| async move { toolchain::update(provider, &data_dir, target, log).await },
                after_install(remote),
            ))
        }
        "list_companions" => to_json(list_companions().await),
        "install_companion" => {
            let a: CompanionArgs = args(a)?;
            let (exe, cmd_args, plan) = companion_install(&a.id, &a.command)
                .await
                .map_err(|e| anyhow!(e))?;
            tracing::info!(companion = %a.id, command = %plan.display_command, "installing companion software from the web app");
            let spec = pty::Spec {
                program: exe,
                args: cmd_args,
                env_remove: Vec::new(),
                env: Vec::new(),
                cwd: None,
                cols: 100,
                rows: 30,
            };
            // Two installs through the same manager (apt, brew…) would fight over its lock.
            let key = format!("companion:{}", plan.manager.program());
            let (id, running_already) = tasks::spawn_pty(remote, spec, Some(key), |_| {})?;
            if running_already {
                return Err(anyhow!("Another install is running. Wait for it to finish.").into());
            }
            to_json(id)
        }
        "acp_registry_list" => to_json(acp_registry_list().await?),
        "acp_registry_prepare" => {
            let a: RegistryArgs = args(a)?;
            to_json(acp_registry_prepare(&core, &a.id, &a.version).await?)
        }
        "create_account" => {
            let CreateAccountArgs { req } = args(a)?;
            to_json(mask_account(create_account(&core, req).await?))
        }
        "update_account" => {
            let a: UpdateAccountArgs = args(a)?;
            to_json(mask_account(update_account(
                &core,
                &a.account_id,
                &a.name,
                &a.color,
            )?))
        }
        "update_account_key" => {
            let a: AccountKeyArgs = args(a)?;
            to_json(mask_account(
                update_account_key(&core, &a.account_id, &a.api_key).await?,
            ))
        }
        "delete_account" => {
            let a: AccountArg = args(a)?;
            delete_account(&core, &a.account_id)?;
            Ok(UNIT)
        }
        "check_account" => {
            let a: AccountArg = args(a)?;
            to_json(mask_account(check_account(&core, &a.account_id).await?))
        }
        "switch_account" => {
            let a: SwitchArgs = args(a)?;
            to_json(switch_account(&core, &a.agent_id, &a.account_id).await?)
        }
        "login_account" => {
            let a: AccountArg = args(a)?;
            let (view, reused) = browser_signin::start(remote, &a.account_id).await?;
            // The desktop answers a terminal; this is a sign-in the page walks through.
            Ok(json!({
                "terminalId": view.id,
                "reused": reused,
                "command": view.command,
                "browser": true,
            }))
        }
        "detect_local_servers" => {
            let found = detect_local_servers().await?;
            to_json(found.into_iter().map(mask_probe).collect::<Vec<_>>())
        }
        "probe_local_server" => {
            let a: ProbeServerArgs = args(a)?;
            to_json(mask_probe(
                probe_local_server(a.kind, a.base_url, a.api_key).await?,
            ))
        }
        "probe_local_account" => {
            let a: AccountArg = args(a)?;
            to_json(mask_probe(probe_local_account(&core, &a.account_id).await?))
        }
        "local_hardware" => to_json(local_hardware().await?),
        "local_health_account" => {
            let a: AccountArg = args(a)?;
            let mut health = local_health_account(&core, &a.account_id).await?;
            health.base_url = redact_secrets(&health.base_url).into_owned();
            to_json(health)
        }
        "local_speed_test" => {
            let a: ModelArgs = args(a)?;
            to_json(local_speed_test(&core, &a.account_id, a.model).await?)
        }
        "local_unload_model" => {
            let a: ModelArgs = args(a)?;
            local_unload_model(&core, &a.account_id, a.model).await?;
            Ok(UNIT)
        }
        "local_delete_model" => {
            let a: ModelArgs = args(a)?;
            local_delete_model(&core, &a.account_id, a.model).await?;
            Ok(UNIT)
        }
        "get_local_prefs" => to_json(get_local_prefs(&core)),
        "set_local_prefs" => {
            let PrefsArgs { prefs } = args(a)?;
            set_local_prefs(&core, &prefs)?;
            Ok(UNIT)
        }
        "task_input" => {
            let a: TaskInputArgs = args(a)?;
            tasks::write(&a.terminal_id, &a.data)?;
            Ok(UNIT)
        }
        "task_stop" => {
            let a: TaskArg = args(a)?;
            tasks::kill(remote, &a.terminal_id);
            Ok(UNIT)
        }
        "signin_status" => {
            let a: SigninStatusArgs = args(a)?;
            to_json(browser_signin::status(&a.signin_id, a.after).await?)
        }
        "signin_code" => {
            let a: SigninCodeArgs = args(a)?;
            browser_signin::send_code(&a.signin_id, &a.code)?;
            Ok(UNIT)
        }
        "signin_cancel" => {
            let a: SigninArg = args(a)?;
            browser_signin::cancel(&a.signin_id)?;
            Ok(UNIT)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::ProvidersChanged { .. } => serde_json::to_string(event).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::invoke_tests::{read_until, stream, Running};
    use crate::DeviceLevel;

    /// An API-key Claude account: checking it reads the secret store and runs no CLI.
    async fn key_account(s: &Running, token: &str, key: &str) -> serde_json::Value {
        let (code, body) = s
            .invoke(
                "create_account",
                token,
                json!({ "req": {
                    "provider": "claude", "name": "Work", "color": "#d97757",
                    "authKind": "api_key", "apiKey": key,
                } }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        body
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn commands_that_run_programs_or_take_secrets_need_a_full_device() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        for (command, args) in [
            ("install_provider", json!({ "provider": "codex" })),
            ("install_missing", json!({})),
            ("install_providers", json!({ "providers": ["codex"] })),
            ("update_tool", json!({ "provider": "codex" })),
            ("install_companion", json!({ "id": "git", "command": "x" })),
            ("acp_registry_prepare", json!({ "id": "x", "version": "1" })),
            ("create_account", json!({})),
            ("update_account", json!({})),
            ("update_account_key", json!({})),
            ("delete_account", json!({ "accountId": "x" })),
            ("login_account", json!({ "accountId": "x" })),
            ("probe_local_server", json!({})),
            ("local_delete_model", json!({})),
            ("task_input", json!({ "terminalId": "task-x", "data": "y" })),
            ("task_stop", json!({ "terminalId": "task-x" })),
            ("signin_status", json!({ "signinId": "signin-x" })),
            (
                "signin_code",
                json!({ "signinId": "signin-x", "code": "abc" }),
            ),
            ("signin_cancel", json!({ "signinId": "signin-x" })),
        ] {
            let (code, body) = s.invoke(command, &phone, args).await;
            assert_eq!(code, 403, "{command} is full-only: {body}");
        }
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn phone_devices_read_and_check_but_viewers_get_nothing() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s.invoke("get_local_prefs", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        let (code, body) = s
            .invoke("set_local_prefs", &phone, json!({ "prefs": body }))
            .await;
        assert_eq!(code, 200, "{body}");
        let (code, body) = s.invoke("local_hardware", &phone, json!({})).await;
        assert_eq!(code, 200, "{body}");
        let (code, _) = s.invoke("check_account", &phone, json!({})).await;
        assert_eq!(code, 400, "the account id is required");
        let (code, _) = s
            .invoke("check_account", &phone, json!({ "accountId": "nope" }))
            .await;
        assert_eq!(code, 404);

        let viewer = s.share();
        for command in [
            "detect_providers",
            "get_local_prefs",
            "check_account",
            "signin_status",
        ] {
            let (code, _) = s.invoke(command, &viewer, json!({})).await;
            assert!(code == 401 || code == 403, "{command} for a viewer: {code}");
        }
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_api_key_goes_to_the_secret_store_and_never_comes_back() {
        let s = Running::start().await;
        let full = s.device(DeviceLevel::Full);
        let first = "sk-ant-api03-firstkeyfirstkeyfirstkeyfirstkey";
        let account = key_account(&s, &full, first).await;
        assert!(!account.to_string().contains("firstkey"), "{account}");
        assert_eq!(account["status"]["loggedIn"], true, "{account}");
        let id = account["id"].as_str().unwrap().to_string();

        let second = "sk-ant-api03-secondkeysecondkeysecondkeysecond";
        let (code, body) = s
            .invoke(
                "update_account_key",
                &full,
                json!({ "accountId": id, "apiKey": second }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(!body.to_string().contains("secondkey"), "{body}");
        assert_eq!(
            kvistcode_core::accounts::get_api_key(&id).as_deref(),
            Some(second),
            "stored on the server"
        );

        // A phone checks it; the answer carries no key either.
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s
            .invoke("check_account", &phone, json!({ "accountId": id }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(!body.to_string().contains("secondkey"), "{body}");

        let (code, _) = s
            .invoke(
                "update_account_key",
                &full,
                json!({ "accountId": id, "apiKey": " " }),
            )
            .await;
        assert_eq!(code, 400, "an empty key is refused");
        let (code, body) = s
            .invoke("delete_account", &full, json!({ "accountId": id }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(kvistcode_core::accounts::get_api_key(&id).is_none());
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sign_in_refuses_what_it_cant_run_and_unknown_sessions() {
        let s = Running::start().await;
        let full = s.device(DeviceLevel::Full);
        let (code, body) = s
            .invoke(
                "create_account",
                &full,
                json!({ "req": {
                    "provider": "custom", "name": "Mine", "color": "#888888",
                    "authKind": "oauth",
                } }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        let (code, body) = s
            .invoke("login_account", &full, json!({ "accountId": body["id"] }))
            .await;
        assert_eq!(code, 400, "{body}");
        assert!(
            body.to_string().contains("handle sign-in themselves"),
            "{body}"
        );

        let (code, _) = s
            .invoke("signin_status", &full, json!({ "signinId": "signin-nope" }))
            .await;
        assert!(code == 400 || code == 404, "{code}");
        let (code, _) = s
            .invoke(
                "signin_code",
                &full,
                json!({ "signinId": "signin-nope", "code": "abc" }),
            )
            .await;
        assert!(code == 400 || code == 404, "{code}");
        let (code, _) = s
            .invoke("install_providers", &full, json!({ "providers": [] }))
            .await;
        assert_eq!(code, 400, "nothing to install");
        let (code, _) = s
            .invoke(
                "task_input",
                &full,
                json!({ "terminalId": "task-nope", "data": "y" }),
            )
            .await;
        assert_eq!(code, 400, "a finished install takes no input");
        let (code, _) = s
            .invoke("task_stop", &full, json!({ "terminalId": "task-nope" }))
            .await;
        assert_eq!(code, 200, "stopping a finished install is a no-op");
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_install_streams_redacted_log_lines_and_its_exit() {
        let s = Running::start().await;
        let full = s.device(DeviceLevel::Full);
        let mut desktop = stream(format!("{}/api/events?ui=desktop", s.base), &full).await;
        let phone = s.device(DeviceLevel::Phone);
        let mut phone_desktop = stream(format!("{}/api/events?ui=desktop", s.base), &phone).await;
        let id = super::tasks::spawn_job(
            &s.remote,
            |log| async move {
                log("▸ Installing with ANTHROPIC_API_KEY=sk-ant-api03-leakleakleakleakleak");
                anyhow::bail!("it broke")
            },
            |_| {},
        );
        assert!(super::tasks::running(&id));
        let seen = read_until(&mut desktop, "terminal_exit").await.join("\n");
        assert!(seen.contains(&id), "{seen}");
        assert!(seen.contains("Installing"), "{seen}");
        assert!(seen.contains("it broke"), "{seen}");
        assert!(!seen.contains("leakleak"), "{seen}");
        assert!(seen.contains("\"code\":1"), "{seen}");
        assert!(!super::tasks::running(&id));
        // Only full devices may run installs, so only they see the output.
        s.remote
            .publish(&kvistcode_core::KvistcodeEvent::AgentRemoved {
                agent_id: "marker".into(),
            });
        let seen = read_until(&mut phone_desktop, "marker").await.join("\n");
        assert!(!seen.contains(&id), "{seen}");
        s.stop().await;
    }
}
