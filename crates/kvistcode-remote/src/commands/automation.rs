//! Chunk F: automation and history. Schedules, triggers, conversation search, sessions
//! started in a terminal, diagnostics and the board.

use anyhow::Result;
use kvistcode_core::{Core, KvistcodeEvent, SearchResults};
use serde::Deserialize;
use serde_json::Value;

use super::blocking;
use crate::invoke::{args, not_served, to_json, Answer, Call, DeviceLevel::Phone, Served};

/// Full-text search over every conversation, archived ones included, grouped by agent.
pub async fn search_conversations(core: &Core, query: String) -> Result<SearchResults> {
    let core = core.clone();
    blocking(move || core.search_conversations(&query)).await
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[("search_conversations", Phone)];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        "search_conversations" => {
            let a: SearchArgs = args(a)?;
            to_json(search_conversations(&core, a.query).await?)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        KvistcodeEvent::ScheduleUpdated { .. } | KvistcodeEvent::ScheduleRemoved { .. } => {
            serde_json::to_string(event).ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::invoke_tests::Running;
    use crate::DeviceLevel;

    #[tokio::test(flavor = "multi_thread")]
    async fn search_is_served_to_phone_devices_and_reads_its_arguments() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s
            .invoke("search_conversations", &phone, json!({ "query": "hello" }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert!(body["groups"].as_array().is_some_and(|g| g.is_empty()));
        let (code, _) = s.invoke("search_conversations", &phone, json!({})).await;
        assert_eq!(code, 400, "the query is required");
        s.stop().await;
    }
}
