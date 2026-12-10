//! Chunk H: what the desktop app does through the computer it runs on (notifications,
//! sounds, the window, the clipboard, save dialogs, links), adapted for a browser far from
//! the server. Most of these are done by the browser itself; the server answers only what it
//! must (see `scripts/web_commands/H.tsv`).

use kvistcode_core::KvistcodeEvent;
use serde_json::Value;

use crate::invoke::{not_served, Answer, Call, DeviceLevel::Phone, Served};

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[("take_pending_navigation", Phone)];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(_call: &Call<'_>, command: &str, _args: Value) -> Answer {
    match command {
        // Where a cold start of the desktop app asked to go: never anywhere here.
        "take_pending_navigation" => Ok(Value::Null),
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}
