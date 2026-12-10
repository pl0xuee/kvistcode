//! Chunk E: accounts and providers. Adding, checking and switching accounts, provider
//! detection and installs, provider logins, agent tool updates, companion tools, the ACP
//! registry and local models.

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
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::ProvidersChanged { .. } => serde_json::to_string(event).ok(),
        _ => None,
    }
}
