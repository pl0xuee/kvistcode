//! Kvistcode core: agent supervision, provider protocol clients (ACP, Codex app-server),
//! accounts and local storage. UI-agnostic; the Tauri shell wires it to the window.

pub mod accounts;
pub mod agent_tmp;
pub mod app_guide;
pub mod auto_review;
pub mod background;
pub mod board;
pub mod budget;
pub mod checkpoints;
pub mod childenv;
pub mod companions;
pub mod editors;
pub mod external_sessions;
pub mod hardware;
pub mod limit_resume;
pub mod local;
pub mod local_assist;
pub mod local_ctx;
pub mod local_health;
pub mod local_mcp;
pub mod local_prefs;
pub mod model;
pub mod newproject;
pub mod nobrowser;
pub mod omarchy;
pub mod output_filter;
pub mod project_config;
pub mod providers;
pub mod questions;
pub mod redact;
pub mod registry;
pub mod report_guide;
pub mod sandbox;
pub mod scripts;
pub mod signin;
pub mod skill_prefs;
pub mod skills;
pub mod storage;
pub mod toolchain;
pub mod triggers;
pub mod triggers_github;
pub mod voice;
pub mod wake;
pub mod workflow;
pub mod worktree_hooks;

mod acp;
mod codex;
pub mod config_memory;
mod db;
pub mod files;
pub mod gemini;
mod git;
pub mod guidance;
mod helpers;
mod jsonrpc;
mod limit_reset;
mod manager;
mod mcp;
mod pictures;
mod plan_approval;
mod secrets;
mod session;
mod settings_rev;
#[cfg(test)]
mod testutil;
pub mod token_saver;

pub use files::is_network_path;
pub use git::{
    hardened_command, hardening, start_points, Hardening, StartPoints, BASE_DEFAULT_BRANCH,
    PUSH_REDIRECT_ERROR,
};
pub use jsonrpc::kill_all_children;

/// Whether `path` is inside a git work tree with at least one commit (what
/// worktree agents need).
pub async fn git_work_tree(path: &std::path::Path) -> bool {
    git::repo_info(path).await.is_some()
}
pub use db::UsageRow;
pub use local_mcp::LocalMcpSettings;
pub use manager::Core;
pub use model::*;
pub use secrets::{use_file_secrets, FileStore};

/// Receives every event the core produces. The Tauri shell forwards these to the
/// window and drives sounds/notifications off `KvistcodeEvent::Attention`.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: KvistcodeEvent);
}

pub type Result<T> = anyhow::Result<T>;
