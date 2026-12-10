//! Chunk G: live and powerful things. Terminals (and their output events), the preview
//! proxy and port probes, commands that stream progress (Tauri channels), worktree hook
//! approval, and full-only commands that write files or run commands of the user's choosing
//! (saving workspace files, testing custom agents and MCP servers).

use kvistcode_core::KvistcodeEvent;
use serde_json::Value;

use crate::invoke::{not_served, Answer, Call, Served};

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
/// (None yet: the first command turns this into a `match command { ... }` like `agents.rs`.)
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, args: Value) -> Answer {
    let _ = (call, command, args);
    Err(not_served())
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
/// (Terminal output and exits stay with the desktop window until this area serves them.)
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}
