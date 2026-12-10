//! Kvistcode's own copies of the agent tools (Claude Code, Codex, Grok): install what's
//! missing for the providers in use and keep them current. The same rules as the desktop
//! app's `tools.rs`, without its window state. A new agent for a provider that has no copy
//! yet gets one right away (see [`should_wake`]), not at the next regular pass.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::toolchain::{self, Log, UpdateTarget};
use kvistcode_core::{providers, Agent, AgentStatus, Core, KvistcodeEvent, Provider};
use tokio::sync::Notify;
use tokio::time::Instant;
use tracing::{info, warn};

/// Let the server settle before anything downloads.
const STARTUP_DELAY: Duration = Duration::from_secs(12);
/// How often to look for newer releases.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Retry sooner after a failed check (offline) or when updates had to wait for a busy agent.
/// An install that failed isn't tried again on demand before this either.
const RETRY_EVERY: Duration = Duration::from_secs(15 * 60);

/// When each provider's last install failed.
type Failures = HashMap<Provider, Instant>;

/// Runs the regular passes, and installs on demand whenever `wake` is notified.
pub fn spawn(core: Core, data_dir: PathBuf, wake: Arc<Notify>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // One task does all the work, so a regular pass and an install on demand never run
        // at the same time (and never install one provider twice at once).
        let mut failures = Failures::new();
        let mut next = Instant::now() + STARTUP_DELAY;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(next) => {
                    next = Instant::now() + maintain(&core, &data_dir, &mut failures).await;
                }
                _ = wake.notified() => {
                    let pass = install_missing(&core, &data_dir, &mut failures, true).await;
                    if pass.failed {
                        next = next.min(Instant::now() + RETRY_EVERY);
                    }
                }
            }
        }
    })
}

/// Whether `event` should start an install right away: an agent whose provider has no copy
/// of its tool yet, and that isn't in a turn (when it is, its next update comes back here).
pub fn should_wake(event: &KvistcodeEvent, data_dir: &Path) -> bool {
    match event {
        KvistcodeEvent::AgentUpdated { agent } => {
            !agent_busy(agent) && toolchain::needs_install(agent.provider, data_dir)
        }
        _ => false,
    }
}

fn log() -> Log {
    Arc::new(|line: &str| {
        if !line.trim().is_empty() {
            info!("tools: {line}");
        }
    })
}

/// A provider's agent is busy: replacing its files could break a running turn (and on
/// Windows, any live process locks its executable on disk).
fn busy(core: &Core, provider: Provider) -> bool {
    core.agents()
        .unwrap_or_default()
        .iter()
        .any(|a| a.provider == provider && agent_busy(a))
}

fn agent_busy(a: &Agent) -> bool {
    if cfg!(windows) {
        a.running
    } else {
        matches!(
            a.status,
            AgentStatus::Working | AgentStatus::NeedsPermission | AgentStatus::Starting
        )
    }
}

/// A provider Kvistcode should have its own copy of: one that's installed on the system,
/// or that has agents here.
fn in_use(core: &Core, provider: Provider) -> bool {
    providers::resolve_program(providers::cli_name(provider)).is_some()
        || core
            .agents()
            .unwrap_or_default()
            .iter()
            .any(|a| a.provider == provider)
}

pub async fn refresh(core: &Core, data_dir: &std::path::Path) {
    let providers = providers::detect(data_dir).await;
    core.emit(KvistcodeEvent::ProvidersChanged { providers });
}

/// How an install pass went.
struct Installs {
    /// A provider's agent was busy, so its install waits.
    waited: bool,
    /// An install failed.
    failed: bool,
}

/// Installs Kvistcode's own copy for each provider in use that lacks one. `on_demand` skips
/// providers whose install failed recently (the regular pass retries them).
async fn install_missing(
    core: &Core,
    data_dir: &Path,
    failures: &mut Failures,
    on_demand: bool,
) -> Installs {
    let mut pass = Installs {
        waited: false,
        failed: false,
    };
    for provider in Provider::ALL {
        if toolchain::needs_install(provider, data_dir) && in_use(core, provider) {
            if on_demand
                && failures
                    .get(&provider)
                    .is_some_and(|at| at.elapsed() < RETRY_EVERY)
            {
                continue;
            }
            if busy(core, provider) {
                pass.waited = true;
                continue;
            }
            info!(
                provider = provider.as_str(),
                "installing Kvistcode's own copy"
            );
            if let Err(e) = toolchain::install(provider, data_dir, log()).await {
                warn!(provider = provider.as_str(), "couldn't install: {e:#}");
                failures.insert(provider, Instant::now());
                pass.failed = true;
            } else {
                failures.remove(&provider);
            }
            refresh(core, data_dir).await;
        }
    }
    pass
}

async fn maintain(core: &Core, data_dir: &Path, failures: &mut Failures) -> Duration {
    let mut wait = CHECK_EVERY;
    let pass = install_missing(core, data_dir, failures, false).await;
    if pass.waited || pass.failed {
        wait = RETRY_EVERY;
    }
    if let Err(e) = toolchain::check_updates(&log()).await {
        warn!("update check failed: {e:#}");
        return RETRY_EVERY;
    }
    refresh(core, data_dir).await;
    if core
        .settings()
        .map(|s| s.auto_update_tools)
        .unwrap_or(false)
    {
        for provider in Provider::ALL {
            if !toolchain::update_available(provider, data_dir)
                || toolchain::is_held(data_dir, provider)
            {
                continue;
            }
            if busy(core, provider) {
                wait = RETRY_EVERY;
                continue;
            }
            info!(provider = provider.as_str(), "updating");
            if let Err(e) = toolchain::update(provider, data_dir, UpdateTarget::Latest, log()).await
            {
                warn!(provider = provider.as_str(), "update failed: {e:#}");
            }
            refresh(core, data_dir).await;
        }
    }
    wait
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(provider: &str, status: &str, running: bool) -> KvistcodeEvent {
        let agent: Agent = serde_json::from_value(serde_json::json!({
            "id": "a1", "title": "Agent", "provider": provider, "accountId": "acc",
            "projectPath": "/p", "cwd": "/p", "worktree": false, "status": status,
            "running": running, "createdAt": 0, "updatedAt": 0, "lastActivityAt": 0,
            "costUsd": 0.0, "tokensUsed": 0, "unread": false, "archived": false,
            "pendingPermissions": 0,
        }))
        .unwrap();
        KvistcodeEvent::AgentUpdated { agent }
    }

    #[test]
    fn an_idle_agent_without_its_tool_wakes_the_installer() {
        // An empty data folder: no Antigravity CLI of Kvistcode's own.
        let dir = std::env::temp_dir().join(format!("kv-maint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(should_wake(&agent("gemini", "idle", false), &dir));
        assert!(should_wake(&agent("gemini", "error", false), &dir));
        // Mid-turn: its next update (idle) wakes it instead.
        assert!(!should_wake(&agent("gemini", "working", true), &dir));
        // Custom agents bring their own command: nothing to install.
        assert!(!should_wake(&agent("custom", "idle", false), &dir));
        let other = KvistcodeEvent::AgentRemoved {
            agent_id: "a1".into(),
        };
        assert!(!should_wake(&other, &dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
