//! Account profiles: each non-system account gets its own config directory so
//! several logins per provider can coexist. API keys live in the OS keychain.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::Context;
use tokio::io::AsyncWriteExt;

use crate::model::{now_ms, Account, AccountStatus, AuthKind, Provider};
use crate::providers;

// Still the pre-rename app id: stored sign-ins are filed under it, so changing it would sign everyone out.
// (Unused under `cargo test`, where secrets stay in memory.)
#[cfg_attr(test, allow(dead_code))]
pub(crate) const KEYRING_SERVICE: &str = "dev.armada.app";

pub fn profile_dir(data_dir: &Path, account_id: &str) -> PathBuf {
    data_dir.join("profiles").join(account_id)
}

pub fn set_api_key(account_id: &str, key: &str) -> anyhow::Result<()> {
    crate::secrets::key_store()
        .set(account_id, key)
        .context("saving API key to the OS keychain")
}

pub fn get_api_key(account_id: &str) -> Option<String> {
    crate::secrets::key_store().get(account_id).ok().flatten()
}

pub fn delete_api_key(account_id: &str) {
    crate::secrets::key_store().delete(account_id);
}

/// Credential and config variables each provider CLI reads from the environment.
/// Kvistcode's own environment (and so every child it spawns) may carry the user's
/// exported values; for a dedicated account they'd override its own login.
fn provider_env_vars(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            // A `claude setup-token` token wins over the account's own sign-in.
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
            // An exported endpoint (a company proxy) would get the account's own sign-in.
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_CUSTOM_HEADERS",
        ],
        Provider::Codex => &[
            "OPENAI_API_KEY",
            "CODEX_HOME",
            "OPENAI_BASE_URL",
            // Sent as headers with every request: the person's own organization and project.
            "OPENAI_ORGANIZATION",
            "OPENAI_PROJECT",
        ],
        Provider::Local => &["OPENAI_API_KEY", "CODEX_HOME", crate::local::KEY_ENV],
        Provider::Grok => &["XAI_API_KEY", "GROK_HOME"],
        Provider::Gemini => &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GEMINI_CLI_HOME",
            "GEMINI_HOME",
            "GOOGLE_GENAI_USE_VERTEXAI",
            "GOOGLE_GENAI_USE_GCA",
            "GOOGLE_CLOUD_ACCESS_TOKEN",
            "GOOGLE_GEMINI_BASE_URL",
            "KVISTCODE_GEMINI_PROFILE",
        ],
        Provider::Opencode => &[],
        Provider::Cursor => &["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"],
        Provider::Custom => &[],
    }
}

/// Inherited environment variables to remove before starting a provider CLI for
/// this account (apply with `Command::env_remove` *before* `account_env`).
///
/// Dedicated (non-system) accounts are isolated from whatever the user exported:
/// an `ANTHROPIC_API_KEY` in the shell must not silently bill an OAuth account's
/// agents to that key. The system account is "whatever the CLI does by default",
/// which includes the user's own environment, so nothing is removed for it.
/// Custom agents keep their inherited environment.
pub fn env_to_remove(account: &Account) -> Vec<String> {
    if account.is_system {
        return Vec::new();
    }
    provider_env_vars(account.provider)
        .iter()
        .map(|v| v.to_string())
        .collect()
}

/// Environment variables that point a provider CLI at this account. Pair with
/// `env_to_remove` so inherited credentials can't take precedence.
pub fn account_env(account: &Account) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(dir) = account.config_dir.as_deref().filter(|_| !account.is_system) {
        let var = match account.provider {
            Provider::Claude => Some("CLAUDE_CONFIG_DIR"),
            Provider::Codex | Provider::Local => Some("CODEX_HOME"),
            Provider::Grok => Some("GROK_HOME"),
            Provider::Gemini => Some("KVISTCODE_GEMINI_PROFILE"),
            // No login directory of their own: OpenCode keeps auth.json under XDG_DATA_HOME and
            // Cursor under XDG_CONFIG_HOME (or ~/.cursor, %APPDATA%), and moving those would also
            // move every other tool the agent runs. A Cursor API key is isolated (below).
            Provider::Custom | Provider::Opencode | Provider::Cursor => None,
        };
        if let Some(var) = var {
            let value = if account.provider == Provider::Gemini {
                PathBuf::from(dir)
                    .join(".gemini")
                    .to_string_lossy()
                    .into_owned()
            } else {
                dir.to_string()
            };
            env.push((var.to_string(), value.clone()));
            if account.provider == Provider::Gemini {
                env.push(("GEMINI_HOME".into(), value));
            }
        }
    }
    if account.provider == Provider::Local {
        // The optional bearer token for the model server (never OpenAI's).
        if let Some(key) = local_key(account) {
            env.push((crate::local::KEY_ENV.into(), key));
        }
    } else if account.auth_kind == AuthKind::ApiKey {
        if let Some(key) = get_api_key(&account.id) {
            match account.provider {
                Provider::Claude => env.push(("ANTHROPIC_API_KEY".into(), key)),
                Provider::Grok => env.push(("XAI_API_KEY".into(), key)),
                Provider::Gemini => env.push(("GEMINI_API_KEY".into(), key)),
                // Codex reads the key stored by `codex login --with-api-key` in CODEX_HOME.
                Provider::Codex => env.push(("OPENAI_API_KEY".into(), key)),
                Provider::Cursor => env.push(("CURSOR_API_KEY".into(), key)),
                Provider::Custom | Provider::Local | Provider::Opencode => {}
            }
        }
    }
    env
}

/// A helper command for a provider CLI running as `account`: inherited provider
/// credentials removed, then the account's own environment applied.
fn account_command(
    program: impl AsRef<std::ffi::OsStr>,
    account: &Account,
    env: Vec<(String, String)>,
) -> tokio::process::Command {
    let mut cmd = quiet_command(program);
    for var in env_to_remove(account) {
        cmd.env_remove(var);
    }
    cmd.envs(env);
    cmd
}

/// The provider's own interactive login command (run in a PTY by the shell).
/// Custom agents handle sign-in themselves. Claude signs in with the bundled
/// Claude Code when there is one (see `providers::claude_binary`).
pub fn login_command(provider: Provider, data_dir: &Path) -> Option<(String, Vec<String>)> {
    match provider {
        Provider::Claude => Some((
            providers::claude_binary(data_dir)
                .map_or_else(|| "claude".into(), |p| p.to_string_lossy().into_owned()),
            vec!["auth".into(), "login".into()],
        )),
        // Kvistcode's own copy when it has one (see `providers::find_cli`).
        Provider::Codex | Provider::Grok => Some((
            providers::find_cli(provider).map_or_else(
                || providers::cli_name(provider).into(),
                |p| p.to_string_lossy().into_owned(),
            ),
            vec!["login".into()],
        )),
        // No `gemini login`: a small script asks `gemini --acp` to sign in with Google.
        Provider::Gemini => crate::gemini::login_command(data_dir),
        Provider::Opencode | Provider::Cursor => Some((
            providers::find_cli(provider).map_or_else(
                || providers::cli_name(provider).into(),
                |p| p.to_string_lossy().into_owned(),
            ),
            if provider == Provider::Opencode {
                vec!["auth".into(), "login".into()]
            } else {
                vec!["login".into()]
            },
        )),
        Provider::Custom | Provider::Local => None,
    }
}

/// How long `codex login --with-api-key` may take before it's killed.
const CODEX_LOGIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

static SKIP_CODEX_LOGIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps Codex API-key accounts' keys in the keychain only, without `codex login` (CI has no
/// Codex CLI). For tests in other crates; never call it in the app.
#[doc(hidden)]
pub fn skip_codex_login_for_tests() {
    SKIP_CODEX_LOGIN.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Codex stores API keys in CODEX_HOME rather than reading them from the environment.
pub async fn codex_store_api_key(account: &Account, key: &str) -> anyhow::Result<()> {
    if SKIP_CODEX_LOGIN.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let cli = providers::find_cli(Provider::Codex).context("Codex CLI is not installed")?;
    // Only CODEX_HOME: the key itself goes over stdin, never through the environment.
    let env: Vec<(String, String)> = account_env(account)
        .into_iter()
        .filter(|(k, _)| k != "OPENAI_API_KEY")
        .collect();
    let mut cmd = account_command(cli, account, env);
    cmd.args(["login", "--with-api-key"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // Its own process group: npm's `codex` launcher runs the real Codex as its child.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().context("starting codex login")?;
    let pid = child.id();
    let mut stdin = child.stdin.take().context("codex stdin")?;
    let input = key.to_string();
    let run = async move {
        stdin.write_all(input.as_bytes()).await?;
        // Close stdin so codex sees the end of the key.
        drop(stdin);
        child.wait_with_output().await
    };
    tokio::pin!(run);
    let out = tokio::select! {
        out = &mut run => out?,
        () = tokio::time::sleep(CODEX_LOGIN_TIMEOUT) => {
            stop_tree(pid).await;
            anyhow::bail!("codex login --with-api-key timed out");
        }
    };
    if !out.status.success() {
        anyhow::bail!(
            "codex login failed: {}",
            login_error(&String::from_utf8_lossy(&out.stderr), key)
        );
    }
    Ok(())
}

/// `codex login`'s error output as shown to the user: never the key it was given.
fn login_error(stderr: &str, key: &str) -> String {
    let mut text = crate::redact::redact_secrets(stderr.trim()).into_owned();
    if key.trim().len() >= 6 {
        text = text.replace(key.trim(), crate::redact::REDACTED);
    }
    text
}

/// A helper command: no console window on Windows, killed if it times out.
pub(crate) fn quiet_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    crate::childenv::sanitize_child_env(&mut cmd);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd
}

/// Runs a helper command (with no input) for at most `limit`; `None` when it timed out.
/// One still running then is stopped with everything it started: a CLI found on PATH may be
/// a wrapper (a version manager's shim, npm's `.cmd`) that runs node as its child, and
/// `kill_on_drop` alone ends only the wrapper.
pub(crate) async fn output_within(
    mut cmd: tokio::process::Command,
    limit: std::time::Duration,
) -> Option<std::io::Result<std::process::Output>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, so a timeout can stop the whole group.
    #[cfg(unix)]
    cmd.process_group(0);
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return Some(Err(e)),
    };
    let pid = child.id();
    let output = child.wait_with_output();
    tokio::pin!(output);
    tokio::select! {
        out = &mut output => Some(out),
        () = tokio::time::sleep(limit) => {
            stop_tree(pid).await;
            None
        }
    }
}

/// Kills the process group `pid` leads (on Windows, its process tree).
async fn stop_tree(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };
    // A group's id isn't reused while anything in it still runs.
    #[cfg(unix)]
    if let Ok(pgid) = libc::pid_t::try_from(pid) {
        // SAFETY: plain syscall on the group created at spawn (`process_group(0)`).
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let mut cmd = quiet_command("taskkill");
        cmd.args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), cmd.status()).await;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

/// Why a status command gave no answer.
enum RunError {
    NotFound,
    TimedOut,
    Failed(String),
}

impl RunError {
    /// What to tell the user (the CLI is only "not installed" when it isn't found).
    fn message(&self, cli: &str) -> String {
        match self {
            RunError::NotFound => format!("{cli} is not installed"),
            RunError::TimedOut => format!(
                "{cli} didn't answer within {} seconds. Check again in a moment.",
                STATUS_TIMEOUT.as_secs()
            ),
            RunError::Failed(e) => format!("Couldn't run {cli}: {e}"),
        }
    }
}

const STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Runs a status command; returns (success, stdout, stderr).
async fn run(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    account: &Account,
) -> Result<(bool, String, String), RunError> {
    // `program` may be a bare name or a full path (the bundled Claude Code).
    let program = program.as_ref();
    let cli = if std::path::Path::new(program).is_absolute() {
        which::which(program).map_err(|_| RunError::NotFound)?
    } else {
        providers::resolve_program(&program.to_string_lossy()).ok_or(RunError::NotFound)?
    };
    let mut cmd = account_command(cli, account, account_env(account));
    cmd.args(args);
    // A status check never starts a browser login, even for a signed-out CLI.
    crate::nobrowser::no_browser(cmd.as_std_mut());
    let out = output_within(cmd, STATUS_TIMEOUT)
        .await
        .ok_or(RunError::TimedOut)?
        .map_err(|e| RunError::Failed(e.to_string()))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// Ask the provider CLI whether this account is signed in.
pub async fn check_status(account: &Account, data_dir: &Path) -> AccountStatus {
    let mut status = AccountStatus {
        logged_in: false,
        label: None,
        email: None,
        plan: None,
        checked_at: now_ms(),
        error: None,
        not_set_up: false,
    };
    if account.provider == Provider::Local {
        return check_local(account, status).await;
    }
    if account.auth_kind == AuthKind::ApiKey {
        status.logged_in = get_api_key(&account.id).is_some();
        status.label = Some("API key".into());
        if !status.logged_in {
            status.error = Some("No API key found in the OS keychain".into());
        }
        return status;
    }
    if not_set_up(account, || match account.provider {
        Provider::Claude => providers::claude_binary(data_dir).is_some(),
        p => providers::find_cli(p).is_some(),
    }) {
        status.not_set_up = true;
        status.error = Some(format!(
            "{} is not installed on this machine",
            cli_label(account.provider)
        ));
        return status;
    }
    match account.provider {
        Provider::Local => unreachable!("handled above"),
        Provider::Custom => {
            status.logged_in = true;
            status.label = Some("Managed by each agent".into());
        }
        Provider::Claude => match run(
            providers::claude_binary(data_dir).unwrap_or_else(|| "claude".into()),
            &["auth", "status", "--json"],
            account,
        )
        .await
        {
            Ok((_, stdout, stderr)) => {
                // Parse the first JSON value on stdout; tolerate log lines around it.
                let json = stdout.find('{').and_then(|i| {
                    serde_json::Deserializer::from_str(&stdout[i..])
                        .into_iter::<serde_json::Value>()
                        .next()
                        .and_then(Result::ok)
                });
                let text = if stderr.trim().is_empty() {
                    stdout.clone()
                } else {
                    stderr
                };
                if let Some(v) = json {
                    status.logged_in = v["loggedIn"].as_bool().unwrap_or(false);
                    status.email = v["email"].as_str().map(str::to_string);
                    status.plan = v["subscriptionType"].as_str().map(str::to_string);
                    status.label = status.plan.as_deref().map(|p| match p {
                        "max" => "Claude Max".to_string(),
                        "pro" => "Claude Pro".to_string(),
                        other => format!("Claude {other}"),
                    });
                    if status.logged_in && account.auth_kind != AuthKind::ApiKey {
                        let tier = read_claude_rate_limit_tier(account)
                            .and_then(|t| claude_tier_label(&t));
                        if tier.is_some() {
                            status.label = tier;
                        }
                    }
                    if status.label.is_none() && status.logged_in {
                        status.label = v["authMethod"].as_str().map(str::to_string);
                    }
                } else {
                    status.error = Some(text.trim().to_string());
                }
            }
            Err(e) => status.error = Some(e.message("Claude Code")),
        },
        Provider::Codex => match run(
            providers::find_cli(Provider::Codex).unwrap_or_else(|| "codex".into()),
            &["login", "status"],
            account,
        )
        .await
        {
            Ok((ok, stdout, stderr)) => {
                let text = format!("{stdout}{stderr}");
                let t = text.trim();
                status.logged_in = ok && !t.to_lowercase().contains("not logged in");
                if status.logged_in {
                    status.label = Some(t.lines().next().unwrap_or("Signed in").trim().to_string());
                } else if let Some(line) = t.lines().map(str::trim).find(|l| !l.is_empty()) {
                    // Codex's own words ("Not logged in", or why the check failed).
                    status.error = Some(line.to_string());
                }
            }
            Err(e) => status.error = Some(e.message("Codex CLI")),
        },
        Provider::Grok => {
            let home = grok_home(
                account,
                std::env::var_os("GROK_HOME"),
                providers::home_dir(),
            );
            let auth = home.map(|h| h.join("auth.json"));
            match auth.and_then(|p| std::fs::read(p).ok()) {
                Some(bytes) => {
                    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
                    status.logged_in = !v.is_null();
                    status.email = find_str(&v, "email");
                    status.label = Some("Grok".into());
                }
                None => status.logged_in = false,
            }
        }
        Provider::Opencode => match run(
            providers::find_cli(Provider::Opencode).unwrap_or_else(|| "opencode".into()),
            &["auth", "list"],
            account,
        )
        .await
        {
            Ok((_, stdout, _)) => {
                let (signed_in, label) = parse_opencode_auth(&stdout);
                status.logged_in = signed_in;
                status.label = Some(label);
            }
            Err(e) => status.error = Some(e.message("OpenCode")),
        },
        Provider::Cursor => match run(
            providers::find_cli(Provider::Cursor).unwrap_or_else(|| "cursor-agent".into()),
            &["status"],
            account,
        )
        .await
        {
            Ok((ok, stdout, stderr)) => {
                let (signed_in, email) = parse_cursor_status(ok, &format!("{stdout}\n{stderr}"));
                status.logged_in = signed_in;
                status.email = email;
                if signed_in {
                    status.label = Some("Cursor".into());
                } else {
                    status.error = Some("Sign in to use Cursor".into());
                }
            }
            Err(e) => status.error = Some(e.message("Cursor CLI")),
        },
        Provider::Gemini => {
            if let Some(dir) = crate::gemini::config_dir(account) {
                let (signed_in, email) = crate::gemini::google_sign_in(&dir);
                status.logged_in = signed_in;
                status.email = email;
                if signed_in {
                    status.label = Some("Google account".into());
                } else {
                    // Kvistcode marks a Google sign-in done through it; there is none yet.
                    status.error = Some("Not signed in with Google yet".into());
                }
            } else {
                status.error = Some("Couldn't find the home folder for this account".into());
            }
        }
    }
    status
}

/// The Grok CLI's home folder for `account`: a dedicated account's own folder; for the
/// system account `grok_home_var` (`GROK_HOME`, which its agents inherit) when set,
/// otherwise `.grok` in `home`.
fn grok_home(
    account: &Account,
    grok_home_var: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    account
        .config_dir
        .clone()
        .filter(|_| !account.is_system)
        .map(PathBuf::from)
        .or_else(|| {
            grok_home_var
                .filter(|v| account.is_system && !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| home.map(|h| h.join(".grok")))
}

/// An account is "not set up" when the tool it signs in with isn't on this machine at all
/// (`cli_found` is only asked when that matters). API-key, local and custom accounts don't
/// sign in through a tool.
fn not_set_up(account: &Account, cli_found: impl FnOnce() -> bool) -> bool {
    account.auth_kind != AuthKind::ApiKey
        && !matches!(account.provider, Provider::Local | Provider::Custom)
        && !cli_found()
}

/// The provider's tool, as messages name it.
fn cli_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex CLI",
        Provider::Grok => "Grok Build",
        Provider::Gemini => "Antigravity CLI",
        Provider::Opencode => "OpenCode",
        Provider::Cursor => "Cursor CLI",
        Provider::Local => "The model server",
        Provider::Custom => "The custom agent",
    }
}

/// `opencode auth list`: OpenCode runs its free models without any sign-in, so it counts as
/// ready either way; the label says which. Returns (ready, label).
fn parse_opencode_auth(stdout: &str) -> (bool, String) {
    let clean = strip_ansi(stdout);
    if clean.to_lowercase().contains("no authenticated") {
        return (true, "Free models (no provider signed in)".into());
    }
    // A "N credentials" summary line, when present.
    for line in clean.lines() {
        let l = line.trim().trim_start_matches(['│', '└', '┌', '●', ' ']);
        let lower = l.to_lowercase();
        if l.starts_with(|c: char| c.is_ascii_digit())
            && (lower.ends_with("credentials") || lower.ends_with("credential"))
        {
            return (true, l.to_string());
        }
    }
    (true, "Signed in".into())
}

/// `cursor-agent status`: "Not logged in", or a line naming the account.
fn parse_cursor_status(ok: bool, text: &str) -> (bool, Option<String>) {
    let clean = strip_ansi(text);
    let lower = clean.to_lowercase();
    if !ok || lower.contains("not logged in") || lower.contains("not authenticated") {
        return (false, None);
    }
    let email = clean
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !(c.is_alphanumeric() || "@.-_+".contains(c))))
        .find(|t| t.contains('@') && t.contains('.'))
        .map(str::to_string);
    (true, email)
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The bearer token for a local account's server: the stored one, else Omarchy's
/// own for an Omarchy model.
pub fn local_key(account: &Account) -> Option<String> {
    let stored = get_api_key(&account.id);
    match &account.local {
        Some(server) => crate::omarchy::key_for(server, stored.as_deref()),
        None => stored,
    }
}

/// Whether the agent will be launched with a key for its provider.
pub fn has_key(account: &Account) -> bool {
    if account.provider == Provider::Local {
        local_key(account).is_some()
    } else {
        get_api_key(&account.id).is_some()
    }
}

/// A local model account is "signed in" when its server answers (or, for
/// Omarchy, when the model is set up).
async fn check_local(account: &Account, mut status: AccountStatus) -> AccountStatus {
    let Some(server) = account.local.clone() else {
        status.error = Some("This account has no model server configured".into());
        return status;
    };
    let key = get_api_key(&account.id);
    let probe = tokio::task::spawn_blocking(move || crate::local::probe(&server, key.as_deref()))
        .await
        .ok();
    match probe {
        Some(p) if p.running => {
            status.logged_in = true;
            let n = p.models.len();
            status.label = Some(format!(
                "{} · {} {}",
                p.kind.label(),
                n,
                if n == 1 { "model" } else { "models" }
            ));
        }
        // Kvistcode starts a stopped Omarchy model when an agent needs it.
        Some(p) if p.kind == crate::model::LocalKind::Omarchy && !p.models.is_empty() => {
            status.logged_in = true;
            status.label = Some("Omarchy · starts when used".into());
        }
        Some(p) => status.error = p.error,
        None => status.error = Some("Couldn't check the model server".into()),
    }
    status
}

fn find_str(v: &serde_json::Value, key: &str) -> Option<String> {
    match v {
        serde_json::Value::Object(m) => m
            .get(key)
            .and_then(|x| x.as_str().map(str::to_string))
            .or_else(|| m.values().find_map(|x| find_str(x, key))),
        serde_json::Value::Array(a) => a.iter().find_map(|x| find_str(x, key)),
        _ => None,
    }
}

/// Reads only `claudeAiOauth.rateLimitTier` from the account's Claude credentials
/// file. The file also holds OAuth tokens, which are never kept or returned.
fn read_claude_rate_limit_tier(account: &Account) -> Option<String> {
    let dir = account
        .config_dir
        .clone()
        .filter(|_| !account.is_system)
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| providers::home_dir().map(|h| h.join(".claude")))
        })?;
    let bytes = std::fs::read(dir.join(".credentials.json")).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v["claudeAiOauth"]["rateLimitTier"]
        .as_str()
        .map(str::to_string)
}

/// "default_claude_max_20x" -> "Claude Max 20x". None for unknown shapes.
fn claude_tier_label(tier: &str) -> Option<String> {
    let t = tier.to_lowercase();
    let mult = t.rsplit('_').next().filter(|m| {
        m.len() > 1 && m.ends_with('x') && m[..m.len() - 1].chars().all(|c| c.is_ascii_digit())
    });
    if t.contains("claude_max") {
        Some(match mult {
            Some(m) => format!("Claude Max {m}"),
            None => "Claude Max".into(),
        })
    } else if t.contains("claude_pro") {
        Some("Claude Pro".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tier_tests {
    use super::claude_tier_label;

    #[test]
    fn maps_tiers() {
        assert_eq!(
            claude_tier_label("default_claude_max_20x").as_deref(),
            Some("Claude Max 20x")
        );
        assert_eq!(
            claude_tier_label("default_claude_max_5x").as_deref(),
            Some("Claude Max 5x")
        );
        assert_eq!(
            claude_tier_label("default_claude_pro").as_deref(),
            Some("Claude Pro")
        );
        assert_eq!(
            claude_tier_label("default_claude_max").as_deref(),
            Some("Claude Max")
        );
        assert_eq!(claude_tier_label("default"), None);
    }
}

#[cfg(test)]
mod local_tests {
    use super::*;
    use crate::model::{LocalKind, LocalServer};

    fn local_account(url: &str) -> Account {
        Account {
            id: "acc-local-test".into(),
            provider: Provider::Local,
            name: "Local".into(),
            color: "#4FC3F7".into(),
            auth_kind: AuthKind::Default,
            is_system: false,
            config_dir: Some("/tmp/kvistcode-local-profile".into()),
            created_at: 0,
            status: None,
            usage: None,
            local: Some(LocalServer {
                kind: LocalKind::Ollama,
                base_url: url.into(),
            }),
        }
    }

    #[test]
    fn local_accounts_are_isolated_from_openai_credentials() {
        let a = local_account("http://127.0.0.1:11434");
        let removed = env_to_remove(&a);
        assert!(removed.contains(&"OPENAI_API_KEY".to_string()));
        assert!(removed.contains(&"CODEX_HOME".to_string()));
        let env = account_env(&a);
        assert!(env.contains(&(
            "CODEX_HOME".to_string(),
            "/tmp/kvistcode-local-profile".to_string()
        )));
        assert!(login_command(Provider::Local, Path::new("/nonexistent")).is_none());
    }

    #[tokio::test]
    async fn local_status_is_server_reachability() {
        // Nothing listens on port 9.
        let a = local_account("http://127.0.0.1:9");
        let s = check_status(&a, Path::new("/nonexistent")).await;
        assert!(!s.logged_in);
        assert!(s.error.unwrap().contains("Ollama"));
    }
}

#[cfg(test)]
mod gemini_tests {
    use super::*;

    fn gemini_account(is_system: bool) -> Account {
        Account {
            id: "acc-gemini-test".into(),
            provider: Provider::Gemini,
            name: "Gemini".into(),
            color: "#4285F4".into(),
            auth_kind: AuthKind::Oauth,
            is_system,
            config_dir: Some("/tmp/kvistcode-gemini-profile".into()),
            created_at: 0,
            status: None,
            usage: None,
            local: None,
        }
    }

    #[test]
    fn gemini_accounts_get_their_own_data_directory() {
        let a = gemini_account(false);
        let removed = env_to_remove(&a);
        for var in ["GEMINI_API_KEY", "GOOGLE_API_KEY", "GEMINI_CLI_HOME"] {
            assert!(removed.contains(&var.to_string()), "{var}");
        }
        let env = account_env(&a);
        let expected_profile = PathBuf::from("/tmp/kvistcode-gemini-profile")
            .join(".gemini")
            .to_string_lossy()
            .into_owned();
        assert!(env
            .iter()
            .any(|(key, value)| key == "KVISTCODE_GEMINI_PROFILE" && value == &expected_profile));
        // The system account uses Antigravity's default data directory.
        let sys = gemini_account(true);
        assert!(env_to_remove(&sys).is_empty());
        let env = account_env(&sys);
        assert!(!env.iter().any(|(k, _)| k == "KVISTCODE_GEMINI_PROFILE"));
        assert!(env.is_empty());
    }
}

#[cfg(test)]
mod opencode_cursor_tests {
    use super::*;

    #[test]
    fn opencode_without_credentials_still_has_free_models() {
        let (ready, label) = parse_opencode_auth("\u{1b}[0m No authenticated integrations\n");
        assert!(ready);
        assert!(label.starts_with("Free models"));
        let (ready, label) =
            parse_opencode_auth("┌  Credentials\n│\n●  Anthropic api\n└  1 credentials\n");
        assert!(ready);
        assert_eq!(label, "1 credentials");
    }

    #[test]
    fn cursor_status_is_read_from_the_cli_output() {
        assert_eq!(parse_cursor_status(true, "Not logged in"), (false, None));
        assert_eq!(parse_cursor_status(false, "boom"), (false, None));
        assert_eq!(
            parse_cursor_status(true, "✓ Logged in as dev@example.com\n"),
            (true, Some("dev@example.com".into()))
        );
    }

    #[test]
    fn cursor_inherited_credentials_are_removed_for_dedicated_accounts() {
        let a = Account {
            id: "acc-cursor-test".into(),
            provider: Provider::Cursor,
            name: "Cursor".into(),
            color: "#9AA4B2".into(),
            auth_kind: AuthKind::ApiKey,
            is_system: false,
            config_dir: None,
            created_at: 0,
            status: None,
            usage: None,
            local: None,
        };
        assert!(env_to_remove(&a).contains(&"CURSOR_API_KEY".to_string()));
    }
}

#[cfg(test)]
mod not_set_up_tests {
    use super::*;

    fn account(provider: Provider, auth_kind: AuthKind) -> Account {
        Account {
            id: "acc-setup-test".into(),
            provider,
            name: "Test".into(),
            color: "#4FC3F7".into(),
            auth_kind,
            is_system: false,
            config_dir: None,
            created_at: 0,
            status: None,
            usage: None,
            local: None,
        }
    }

    #[test]
    fn a_signed_in_tool_missing_from_the_machine_is_not_set_up() {
        for p in Provider::ALL {
            assert!(not_set_up(&account(p, AuthKind::Oauth), || false), "{p:?}");
            assert!(!not_set_up(&account(p, AuthKind::Oauth), || true), "{p:?}");
        }
    }

    #[test]
    fn keys_local_and_custom_accounts_never_ask_for_the_tool() {
        let never = || -> bool { panic!("the tool isn't looked up for these") };
        assert!(!not_set_up(
            &account(Provider::Claude, AuthKind::ApiKey),
            never
        ));
        assert!(!not_set_up(
            &account(Provider::Local, AuthKind::Default),
            never
        ));
        assert!(!not_set_up(
            &account(Provider::Custom, AuthKind::Default),
            never
        ));
    }

    #[tokio::test]
    async fn a_custom_account_is_ready_without_any_tool() {
        let st = check_status(
            &account(Provider::Custom, AuthKind::Default),
            Path::new("/nonexistent"),
        )
        .await;
        assert!(st.logged_in && !st.not_set_up && st.error.is_none());
    }

    #[test]
    fn an_old_status_without_the_flag_still_loads() {
        let st: AccountStatus = serde_json::from_str(
            r#"{"loggedIn":false,"label":null,"email":null,"plan":null,"checkedAt":1,"error":null}"#,
        )
        .unwrap();
        assert!(!st.not_set_up);
        let v = serde_json::to_value(&st).unwrap();
        assert_eq!(v["notSetUp"], false);
    }
}

#[cfg(test)]
mod claude_isolation_tests {
    use super::*;

    fn claude(is_system: bool) -> Account {
        Account {
            id: "acc-claude-isolation".into(),
            provider: Provider::Claude,
            name: "Work".into(),
            color: "#D97757".into(),
            auth_kind: AuthKind::Oauth,
            is_system,
            config_dir: Some("/nonexistent/kvistcode-claude-isolation".into()),
            created_at: 0,
            status: None,
            usage: None,
            local: None,
        }
    }

    /// A long-lived token from `claude setup-token` in the person's shell beats the
    /// account's own sign-in, so a dedicated account must not inherit it.
    #[test]
    fn an_exported_claude_token_does_not_reach_a_dedicated_account() {
        let removed = env_to_remove(&claude(false));
        for var in [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_USE_FOUNDRY",
        ] {
            assert!(removed.iter().any(|v| v == var), "{var}: {removed:?}");
        }
        assert!(env_to_remove(&claude(true)).is_empty());
    }

    #[test]
    fn a_failed_codex_login_never_shows_the_key() {
        let key = "plain-key-without-a-known-shape-1234";
        let shown = login_error(
            &format!("  Error: invalid key {key}; also sk-proj-abcdefghijklmnopqrstuvwxyz012345\n"),
            key,
        );
        assert!(!shown.contains(key), "{shown}");
        assert!(
            !shown.contains("abcdefghijklmnopqrstuvwxyz012345"),
            "{shown}"
        );
        assert!(shown.starts_with("Error: invalid key"), "{shown}");
    }

    /// An endpoint exported for the person's own work (a company proxy) must not receive a
    /// dedicated account's requests, and with them its sign-in.
    #[test]
    fn an_exported_endpoint_does_not_reach_a_dedicated_account() {
        let removed = env_to_remove(&claude(false));
        for var in ["ANTHROPIC_BASE_URL", "ANTHROPIC_CUSTOM_HEADERS"] {
            assert!(removed.iter().any(|v| v == var), "{var}: {removed:?}");
        }
        let mut codex = claude(false);
        codex.provider = Provider::Codex;
        let removed = env_to_remove(&codex);
        for var in ["OPENAI_BASE_URL", "OPENAI_ORGANIZATION", "OPENAI_PROJECT"] {
            assert!(removed.iter().any(|v| v == var), "{var}: {removed:?}");
        }
        codex.is_system = true;
        assert!(
            env_to_remove(&codex).is_empty(),
            "the system account keeps them"
        );
    }

    /// The system Grok account's status reads the folder its agents use: an exported
    /// `GROK_HOME`. A dedicated account always uses its own folder.
    #[test]
    fn grok_status_reads_the_folder_its_agents_use() {
        let mut grok = claude(true);
        grok.provider = Provider::Grok;
        let home = Some(PathBuf::from("/home/me"));
        let var = || Some(std::ffi::OsString::from("/work/grok"));
        assert_eq!(
            grok_home(&grok, var(), home.clone()),
            Some(PathBuf::from("/work/grok"))
        );
        assert_eq!(
            grok_home(&grok, None, home.clone()),
            Some(PathBuf::from("/home/me/.grok"))
        );
        assert_eq!(
            grok_home(&grok, Some("".into()), home.clone()),
            Some(PathBuf::from("/home/me/.grok")),
            "an empty GROK_HOME is unset"
        );
        grok.is_system = false;
        assert_eq!(
            grok_home(&grok, var(), home),
            Some(PathBuf::from("/nonexistent/kvistcode-claude-isolation"))
        );
    }
}

#[cfg(all(test, unix))]
mod output_within_tests {
    use super::*;
    use std::time::Duration;

    /// Whether `pid` still runs (a zombie waiting to be reaped has stopped).
    fn running(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let stat = String::from_utf8_lossy(&out.stdout);
        !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    }

    /// A check that hangs is stopped with what it started: a wrapper script's child (node,
    /// a version manager) used to keep running after the wrapper was killed.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_check_stops_what_it_started() {
        let dir = crate::testutil::scratch("output-within");
        let pid_file = dir.join("child.pid");
        // The wrapper runs through `sh` rather than as its own executable file, which another
        // test's fork could hold open for writing ("text file busy").
        let mut wrapper = quiet_command("sh");
        wrapper
            .args([
                "-c",
                "sleep 60 & echo $! > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; wait",
                "sh",
            ])
            .arg(&pid_file);

        let out = output_within(wrapper, Duration::from_secs(3)).await;
        assert!(out.is_none(), "the check should time out");
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("the wrapper started its child")
            .trim()
            .parse()
            .unwrap();
        // SIGKILL is delivered at once, but give a slow machine a moment.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while running(pid) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let survived = running(pid);
        if survived {
            // SAFETY: plain syscall; don't leave the test's own child behind.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        assert!(!survived, "the wrapper's child outlived the timeout");

        // A check that answers in time gives its output.
        let mut echo = quiet_command("sh");
        echo.args(["-c", "echo 1.2.3; echo oops >&2"]);
        let out = output_within(echo, Duration::from_secs(30))
            .await
            .expect("in time")
            .unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1.2.3");
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "oops");
    }
}
