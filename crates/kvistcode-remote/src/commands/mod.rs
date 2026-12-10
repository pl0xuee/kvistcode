//! The desktop app's commands as plain functions over `Core`, shared by the Tauri shell
//! (`apps/desktop/src-tauri/src/commands.rs` keeps thin `#[tauri::command]` wrappers that call
//! `commands::<area>::<command>`) and the headless server's `POST /api/invoke/{command}` (see
//! `invoke`). Names and argument names mirror apps/desktop/src/lib/api.ts.
//!
//! One file per area, each owned by one stream of work (the chunk letter of
//! `scripts/web_commands/<chunk>.tsv`; see docs/WEB-UI.md):
//!
//! | file | chunk | what |
//! | --- | --- | --- |
//! | `settings.rs` | A | settings, onboarding, the phone server and local MCP settings |
//! | `agents.rs` | B | agent detail and config, fork/handoff, side questions, budget, auto-review, queue, permissions |
//! | `git.rs` | B | diffs, checkpoints, commit/merge/ship/discard, patches, branch push |
//! | `github.rs` | C | pull requests, `github_*`, `pr_*`, issues |
//! | `projects.rs` | D | projects, files, instructions, skills, workspace reads, images, folder browsing |
//! | `accounts.rs` | E | accounts, providers, installs, logins, local models |
//! | `automation.rs` | F | schedules, triggers, search, external sessions, diagnostics, board |
//! | `streaming.rs` | G | terminals, preview proxy, channel-based commands, full-only writes and command tests, hook approval |
//! | `platform.rs` | H | notifications, sounds, window, clipboard and export adaptations |
//! | `voice.rs` | J | dictation and Talk to Kvistcode |
//!
//! Each area file has two parts. The shared functions at the top know nothing about a window
//! or HTTP. The HTTP glue at the bottom (`SERVED`, `UPLOADS`, `dispatch`, `desktop_event`) is
//! what `invoke` walks: who may call what, and what must be hidden before it leaves the
//! machine. Serving another command touches only its area's file (plus its Tauri wrapper, the
//! frontend and its row in `scripts/web_commands/`).

pub mod accounts;
pub mod agents;
pub mod automation;
pub mod git;
pub mod github;
pub mod platform;
pub mod projects;
pub mod settings;
pub mod streaming;
pub mod voice;

use std::path::PathBuf;

use anyhow::Result;
use kvistcode_core::{providers, Account, Agent, ProviderInfo, Settings};
use serde::Serialize;

use crate::invoke::DeviceLevel;

/// What the window loads at start (`get_state`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub agents: Vec<Agent>,
    pub accounts: Vec<Account>,
    pub providers: Vec<ProviderInfo>,
    pub settings: Settings,
    /// The revision of `settings` (see `update_settings`).
    pub settings_revision: u64,
    pub version: String,
    pub platform: &'static str,
}

/// What replaces a secret value in settings sent over the network. Phase 1's settings save
/// must keep the stored value wherever it gets this back.
pub const MASKED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

impl AppState {
    /// Hides what must not leave the machine: secret values in the settings (for a `phone`
    /// device also MCP server addresses and command arguments, see [`mask_settings_for`]), and
    /// passwords in local model server addresses. API keys never are in here (they stay in the
    /// keychain).
    pub fn mask_secrets(&mut self, level: DeviceLevel) {
        mask_settings_for(&mut self.settings, level);
        for account in &mut self.accounts {
            if let Some(local) = account.local.as_mut() {
                local.base_url =
                    kvistcode_core::redact::redact_secrets(&local.base_url).into_owned();
            }
        }
    }
}

/// Replaces every secret value in `settings` with [`MASKED`], as a `phone` device gets them
/// (see [`mask_settings_for`]).
pub fn mask_settings(settings: &mut Settings) {
    mask_settings_for(settings, DeviceLevel::Phone);
}

/// Replaces every secret value in `settings` with [`MASKED`]: MCP server environment and
/// header values, custom agent environment values, alert webhook URLs and the ntfy topic URL.
/// For a `phone` device also what often carries a token: MCP server addresses (all but the
/// scheme and host, see [`mask_server_url`]) and the arguments of MCP servers and custom
/// agents ([`mask_args`]). Names (keys) stay, so the settings screen can still list them.
pub fn mask_settings_for(settings: &mut Settings, level: DeviceLevel) {
    let mask = |v: &mut String| {
        if !v.is_empty() {
            *v = MASKED.to_string();
        }
    };
    if level != DeviceLevel::Full {
        for server in &mut settings.mcp_servers {
            server.url = mask_server_url(&server.url);
            server.args = mask_args(&server.args);
        }
        for agent in &mut settings.custom_agents {
            agent.args = mask_args(&agent.args);
        }
    }
    for server in &mut settings.mcp_servers {
        server.env.iter_mut().for_each(|kv| mask(&mut kv.value));
        server.headers.iter_mut().for_each(|kv| mask(&mut kv.value));
    }
    for agent in &mut settings.custom_agents {
        agent.env.iter_mut().for_each(|kv| mask(&mut kv.value));
    }
    for target in &mut settings.alert_targets {
        mask(&mut target.url);
    }
    if let Some(url) = settings.ntfy_url.as_mut() {
        mask(url);
    }
}

/// An MCP server address as a `phone` device sees it: `https://host/` plus [`MASKED`] when
/// it has a path, query, fragment or user name or password (where hosted servers put the
/// key). An address with only a scheme and host stays as it is; one that doesn't parse is
/// masked whole.
pub fn mask_server_url(raw: &str) -> String {
    if raw.trim().is_empty() {
        return raw.to_string();
    }
    let Ok(url) = url::Url::parse(raw.trim()) else {
        return MASKED.to_string();
    };
    let host = url.host_str().unwrap_or_default();
    let bare = url.path().trim_matches('/').is_empty()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    if bare && !host.is_empty() {
        return raw.to_string();
    }
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    format!("{}://{host}{port}/{MASKED}", url.scheme())
}

/// Command arguments as a `phone` device sees them: each non-empty one [`MASKED`] (a token
/// is as often a bare argument as a `--token=` one).
pub fn mask_args(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|a| {
            if a.is_empty() {
                String::new()
            } else {
                MASKED.to_string()
            }
        })
        .collect()
}

pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// The last `providers::detect()` result, detecting on first use. Concurrent callers wait for
/// the same detection instead of racing.
pub struct ProviderCache {
    data_dir: PathBuf,
    cache: tokio::sync::Mutex<Option<Vec<ProviderInfo>>>,
}

impl ProviderCache {
    pub fn new(data_dir: PathBuf) -> Self {
        ProviderCache {
            data_dir,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    /// Cached detection result, detecting on first use.
    pub async fn get(&self) -> Vec<ProviderInfo> {
        let mut cache = self.cache.lock().await;
        if let Some(p) = cache.as_ref() {
            return p.clone();
        }
        let detected = providers::detect(&self.data_dir).await;
        *cache = Some(detected.clone());
        detected
    }

    /// Re-runs detection (after installs, or when the user asks).
    pub async fn refresh(&self) -> Vec<ProviderInfo> {
        let mut cache = self.cache.lock().await;
        let detected = providers::detect(&self.data_dir).await;
        *cache = Some(detected.clone());
        detected
    }

    /// Takes a detection someone else ran (a `ProvidersChanged` event). Skipped while a
    /// detection holds the lock: that one is about to store a result as fresh.
    pub fn set(&self, providers: Vec<ProviderInfo>) {
        if let Ok(mut cache) = self.cache.try_lock() {
            *cache = Some(providers);
        }
    }
}

/// Runs blocking core work (database reads, file scans) off the async workers.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use kvistcode_core::{AlertTarget, CustomAgent, KeyValue, McpServer};

    #[test]
    fn masking_hides_every_secret_value_but_keeps_the_names() {
        let kv = |k: &str, v: &str| KeyValue {
            name: k.into(),
            value: v.into(),
        };
        let mut s = Settings {
            ntfy_url: Some("https://ntfy.sh/my-private-topic".into()),
            ..Settings::default()
        };
        s.mcp_servers.push(McpServer {
            env: vec![kv("TOKEN", "sk-live-123"), kv("EMPTY", "")],
            headers: vec![kv("Authorization", "Bearer abc")],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.custom_agents.push(CustomAgent {
            env: vec![kv("API_KEY", "xyz")],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.alert_targets.push(AlertTarget {
            url: "https://hooks.slack.com/services/T/B/secret".into(),
            ..AlertTarget::default()
        });
        mask_settings(&mut s);
        let json = serde_json::to_string(&s).unwrap();
        for secret in [
            "sk-live-123",
            "Bearer abc",
            "xyz",
            "hooks.slack.com",
            "my-private-topic",
        ] {
            assert!(!json.contains(secret), "{secret} leaked: {json}");
        }
        assert_eq!(s.mcp_servers[0].env[0].name, "TOKEN");
        assert_eq!(s.mcp_servers[0].env[0].value, MASKED);
        assert_eq!(
            s.mcp_servers[0].env[1].value, "",
            "an empty value stays empty"
        );
        assert_eq!(s.custom_agents[0].env[0].name, "API_KEY");
    }

    /// Hosted MCP servers often take the key in the address and local ones as an argument: a
    /// phone device sees neither; a full one sees both (it may read secrets anyway).
    #[test]
    fn phones_get_mcp_addresses_and_arguments_masked() {
        let mut s = Settings::default();
        s.mcp_servers.push(McpServer {
            name: "hosted".into(),
            url: "https://mcp.example.com/sse?api_key=sk-live-abc".into(),
            args: vec!["--token".into(), "ghp_xxx".into(), String::new()],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.mcp_servers.push(McpServer {
            url: "https://mcp.example.com:8443/mcp/path-secret/sse".into(),
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.mcp_servers.push(McpServer {
            url: "https://user:pw-secret@mcp.example.com".into(),
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.mcp_servers.push(McpServer {
            url: "http://localhost:3000".into(),
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });
        s.custom_agents.push(CustomAgent {
            args: vec!["--api-key=agent-secret".into()],
            ..serde_json::from_value(serde_json::json!({})).unwrap()
        });

        let mut full = s.clone();
        mask_settings_for(&mut full, DeviceLevel::Full);
        assert_eq!(full.mcp_servers[0].url, s.mcp_servers[0].url);
        assert_eq!(full.mcp_servers[0].args, s.mcp_servers[0].args);
        assert_eq!(full.custom_agents[0].args, s.custom_agents[0].args);

        let mut phone = s.clone();
        mask_settings(&mut phone);
        let json = serde_json::to_string(&phone).unwrap();
        for secret in [
            "sk-live-abc",
            "ghp_xxx",
            "path-secret",
            "pw-secret",
            "agent-secret",
        ] {
            assert!(!json.contains(secret), "{secret} leaked: {json}");
        }
        // Which servers exist, and where, still shows.
        assert_eq!(phone.mcp_servers[0].name, "hosted");
        assert_eq!(
            phone.mcp_servers[0].url,
            format!("https://mcp.example.com/{MASKED}")
        );
        assert_eq!(
            phone.mcp_servers[1].url,
            format!("https://mcp.example.com:8443/{MASKED}")
        );
        assert_eq!(phone.mcp_servers[3].url, "http://localhost:3000");
        assert_eq!(phone.mcp_servers[0].args, [MASKED, MASKED, ""]);
        assert_eq!(mask_server_url("not a url"), MASKED);
        assert_eq!(mask_server_url(""), "");
    }
}
