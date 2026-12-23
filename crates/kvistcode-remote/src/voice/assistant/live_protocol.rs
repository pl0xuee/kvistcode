//! The GPT-Live wire format (`wss://api.openai.com/v1/live/sessions`). Every event name
//! and JSON shape a Live session depends on lives in this one file; `live.rs` drives it.
//!
//! Written from the event reference and guides on developers.openai.com, read on
//! 2026-12-22, and NOT yet confirmed against a real session. How it differs from the
//! Realtime API (`protocol.rs`):
//!   - The voice model only talks. When something needs doing it delegates to a second
//!     model (the "backend") that OpenAI runs; Kvistcode still runs the tools itself.
//!     The backend's own events arrive inside a `response.event` envelope.
//!   - There are no turn, speech-started or audio-done events, and transcripts carry no
//!     item id: turns, captions and "is it speaking" are worked out on our side.
//!   - Context goes in through `session.thinking.append` (silent) and
//!     `session.commentary.append` (to be said), at most 500 tokens each.
//!   - An error names the event that caused it in `client_event_id`, not `event_id`.
//!
//! Unknown server events are ignored.

use serde::Deserialize;
use serde_json::{json, Value};

use super::log::HISTORY_NOTE;
use super::protocol::{incomplete, SAMPLE_RATE};

pub const LIVE_BASE_URL: &str = "wss://api.openai.com/v1/live/sessions";

/// The model that reasons and calls the tools for GPT-Live (OpenAI's suggested start).
pub const BACKEND_MODEL: &str = "gpt-6-luna";

/// Voices GPT-Live accepts: the Realtime ones first, then its own.
pub const VOICES: &[&str] = &[
    "marin",
    "cedar",
    "alloy",
    "ash",
    "ballad",
    "coral",
    "echo",
    "sage",
    "shimmer",
    "verse",
    "aabha",
    "bailin",
    "beacon",
    "bossa",
    "brise",
    "calandria",
    "cinder",
    "compas",
    "delta",
    "destello",
    "flitz",
    "gleam",
    "halo",
    "harema",
    "hornero",
    "juni",
    "lino",
    "luciernaga",
    "meridian",
    "nader",
    "nira",
    "noeul",
    "nuri",
    "orkun",
    "pearl",
    "quartz",
    "ripple",
    "sandeul",
    "senda",
    "shida",
    "sillage",
    "stone",
    "tanyang",
    "tempo",
    "vesper",
    "willow",
    "yaz",
    "yomna",
];

/// GPT-Live models speak this protocol; every other model id the Realtime one.
pub fn is_live_model(model: &str) -> bool {
    model.starts_with("gpt-live")
}

// ---- client events (we send) ---------------------------------------------------------

/// Tags `session.start`: an error naming it means there will be no session.
pub const START_ID: &str = "kvistcode_start";
/// Tags every `response.create`, so its refusal can be told apart from other errors.
pub const RESPONSE_CREATE_ID: &str = "kvistcode_response_create";
/// Tags notes and results: one that is refused is logged, not shown.
pub const CONTEXT_ID: &str = "kvistcode_context";

pub fn session_start(
    model: &str,
    voice: &str,
    instructions: &str,
    backend_instructions: &str,
    tools: &Value,
    extras: &Extras,
) -> Value {
    let mut start = json!({
        "type": "session.start",
        "event_id": START_ID,
        "session": {
            "model": model,
            "instructions": instructions,
            "audio": {
                "format": { "type": "audio/pcm", "rate": SAMPLE_RATE },
                "output": { "voice": voice }
            },
            // OpenAI keeps no recording of the session.
            "store": false,
            "delegation": {
                "type": "responses",
                "responses": {
                    "model": BACKEND_MODEL,
                    "instructions": backend_instructions,
                    "tools": tools,
                    "tool_choice": "auto",
                    "parallel_tool_calls": true
                }
            }
        }
    });
    let session = &mut start["session"];
    if extras.quick {
        session["delegation"]["responses"]["reasoning"] = json!({ "effort": "low" });
    }
    if let Some(history) = &extras.history {
        session["input"] = json!([{
            "type": "message",
            "role": "developer",
            "content": [{ "type": "input_text", "text": HISTORY_NOTE }]
        }, {
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": history }]
        }]);
    }
    start
}

/// What a session can start without, should OpenAI refuse it.
#[derive(Debug, Default, Clone)]
pub struct Extras {
    /// Let the backend think only briefly: it looks things up and passes requests on.
    pub quick: bool,
    /// The conversation this session goes on with.
    pub history: Option<String>,
}

pub fn audio_append(base64_pcm: &str) -> Value {
    json!({ "type": "session.input_audio.append", "audio": base64_pcm })
}

/// Something the voice model should know but not say.
pub fn thinking(text: &str) -> Value {
    json!({
        "type": "session.thinking.append",
        "event_id": CONTEXT_ID,
        "delegation_id": null,
        "content": text
    })
}

/// Something the voice model should tell the user, in its own words.
pub fn commentary(text: &str) -> Value {
    json!({
        "type": "session.commentary.append",
        "event_id": CONTEXT_ID,
        "delegation_id": null,
        "content": text
    })
}

/// A message added to the backend's conversation; it is read the next time it works.
pub fn backend_message(role: &str, text: &str) -> Value {
    json!({
        "type": "response.item.create",
        "event_id": CONTEXT_ID,
        "item": {
            "type": "message",
            "role": role,
            "content": [{ "type": "input_text", "text": text }]
        }
    })
}

pub fn function_call_output(call_id: &str, output: &str) -> Value {
    json!({
        "type": "response.item.create",
        "item": { "type": "function_call_output", "call_id": call_id, "output": output }
    })
}

/// Lets the backend go on once every tool result is in.
pub fn response_create() -> Value {
    json!({ "type": "response.create", "event_id": RESPONSE_CREATE_ID })
}

pub fn session_close() -> Value {
    json!({ "type": "session.close" })
}

const MAX_HALF_TOKENS: usize = 900;

/// Cuts `text` to pieces that each stay under the 500-token limit of one context event.
/// There is no tokenizer here, so it counts generously: half a token for an ASCII
/// character, two for any other.
pub fn context_chunks(text: &str) -> Vec<String> {
    marked_chunks("", text)
}

/// The same with `mark` before every piece: each is an event of its own, and one that lost its
/// mark would read as Kvistcode's own words.
pub fn marked_chunks(mark: &str, text: &str) -> Vec<String> {
    let cost = |c: char| if c.is_ascii() { 1 } else { 4 };
    let max = MAX_HALF_TOKENS - mark.chars().map(cost).sum::<usize>();
    let mut out = vec![mark.to_string()];
    let mut used = 0;
    for c in text.chars() {
        if used + cost(c) > max {
            out.push(mark.to_string());
            used = 0;
        }
        used += cost(c);
        out.last_mut().expect("never empty").push(c);
    }
    out
}

/// The first piece of [`context_chunks`], for text that may be cut.
pub fn clip_context(text: &str) -> String {
    context_chunks(text).swap_remove(0)
}

// ---- server events (we receive) ------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum LiveEvent {
    #[serde(rename = "session.started")]
    Started {
        #[serde(default)]
        session: Value,
    },
    #[serde(rename = "session.output_audio.delta")]
    AudioDelta { delta: String },
    #[serde(rename = "session.input_transcript.delta")]
    InputTranscript(TranscriptDelta),
    #[serde(rename = "session.output_transcript.delta")]
    OutputTranscript(TranscriptDelta),
    #[serde(rename = "session.delegation.created")]
    Delegated { delegation: Delegation },
    /// One event of the backend's own stream.
    #[serde(rename = "response.event")]
    Backend { event: Value },
    #[serde(rename = "session.usage.updated")]
    Usage { usage: LiveSeconds },
    #[serde(rename = "session.closed")]
    Closed {
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        usage: Option<LiveSeconds>,
    },
    #[serde(rename = "error")]
    Error { error: LiveError },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub struct TranscriptDelta {
    #[serde(default)]
    pub delta: String,
    /// Milliseconds since the session started.
    #[serde(default)]
    pub start_ms: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct Delegation {
    #[serde(default)]
    pub response_id: Option<String>,
}

/// Cumulative for the session: the latest figure is the total.
#[derive(Debug, Deserialize)]
pub struct LiveSeconds {
    #[serde(default)]
    pub seconds: f64,
}

#[derive(Debug, Deserialize)]
pub struct LiveError {
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub client_event_id: Option<String>,
}

pub fn parse_event(text: &str) -> Option<LiveEvent> {
    serde_json::from_str(text).ok()
}

/// What matters of the backend's stream.
#[derive(Debug, PartialEq)]
pub enum BackendEvent {
    Started {
        id: String,
    },
    Call {
        call_id: String,
        name: String,
        arguments: String,
    },
    Ended {
        id: String,
        /// Why it failed (an error code, may be empty, and the reason); `None` when it
        /// finished, or was cancelled (the user changed the request).
        failed: Option<(String, String)>,
        usage: BackendUsage,
    },
    Other,
}

/// The backend's text tokens (Responses API names).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct BackendUsage {
    pub input: u64,
    /// Part of `input`.
    pub cached: u64,
    pub output: u64,
}

pub fn backend_event(event: &Value) -> BackendEvent {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let response = &event["response"];
    match event["type"].as_str().unwrap_or_default() {
        "response.created" => BackendEvent::Started {
            id: text(&response["id"]),
        },
        // Only the finished item names the call; `response.completed` lists none.
        "response.output_item.done" if event["item"]["type"] == "function_call" => {
            let item = &event["item"];
            BackendEvent::Call {
                call_id: text(&item["call_id"]),
                name: text(&item["name"]),
                arguments: text(&item["arguments"]),
            }
        }
        kind @ ("response.completed"
        | "response.incomplete"
        | "response.failed"
        | "response.cancelled") => {
            let u = &response["usage"];
            let count = |v: &Value| v.as_u64().unwrap_or(0);
            BackendEvent::Ended {
                id: text(&response["id"]),
                failed: match kind {
                    "response.failed" => Some((
                        text(&response["error"]["code"]),
                        text(&response["error"]["message"]),
                    )),
                    "response.incomplete" => Some((
                        String::new(),
                        incomplete(&text(&response["incomplete_details"]["reason"])),
                    )),
                    _ => None,
                },
                usage: BackendUsage {
                    input: count(&u["input_tokens"]),
                    cached: count(&u["input_tokens_details"]["cached_tokens"]),
                    output: count(&u["output_tokens"]),
                },
            }
        }
        _ => BackendEvent::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_events() {
        let parse = |raw: &str| parse_event(raw).unwrap();
        assert!(matches!(
            parse(r#"{"type":"session.started","event_id":"e","session":{"id":"s"}}"#),
            LiveEvent::Started { .. }
        ));
        assert!(matches!(
            parse(r#"{"type":"session.output_audio.delta","event_id":"e","delta":"AAAA"}"#),
            LiveEvent::AudioDelta { delta } if delta == "AAAA"
        ));
        assert!(matches!(
            parse(r#"{"type":"session.input_transcript.delta","delta":" hi","start_ms":1000,"end_ms":1200}"#),
            LiveEvent::InputTranscript(t) if t.delta == " hi" && t.start_ms == Some(1000.0)
        ));
        assert!(matches!(
            parse(r#"{"type":"session.delegation.created","offset_ms":1000,"delegation":{"id":"d","type":"delegation","target":"responses","response_id":"r1"}}"#),
            LiveEvent::Delegated { delegation } if delegation.response_id.as_deref() == Some("r1")
        ));
        assert!(matches!(
            parse(r#"{"type":"session.usage.updated","usage":{"seconds":12},"context_window":{"usage_ratio":0.4}}"#),
            LiveEvent::Usage { usage } if usage.seconds == 12.0
        ));
        assert!(matches!(
            parse(r#"{"type":"session.closed","reason":"expired","session":{"id":"s"},"usage":{"seconds":90.5}}"#),
            LiveEvent::Closed { reason: Some(r), usage: Some(u) } if r == "expired" && u.seconds == 90.5
        ));
        assert!(matches!(
            parse(r#"{"type":"error","event_id":"x","error":{"type":"invalid_request_error","code":null,"message":"boom","client_event_id":"kvistcode_start"}}"#),
            LiveEvent::Error { error } if error.client_event_id.as_deref() == Some(START_ID)
        ));
        assert!(matches!(
            parse(r#"{"type":"something.new","x":1}"#),
            LiveEvent::Other
        ));
        assert!(parse_event("not json").is_none());
    }

    #[test]
    fn reads_calls_and_usage_from_the_backends_stream() {
        let call = json!({"type":"response.output_item.done","item":{"type":"function_call",
            "id":"fc","call_id":"c1","name":"list_agents","arguments":"{}"}});
        assert_eq!(
            backend_event(&call),
            BackendEvent::Call {
                call_id: "c1".into(),
                name: "list_agents".into(),
                arguments: "{}".into()
            }
        );
        // A message item is not a call, and arguments alone don't name one.
        for other in [
            json!({"type":"response.output_item.done","item":{"type":"message"}}),
            json!({"type":"response.function_call_arguments.done","arguments":"{}"}),
        ] {
            assert_eq!(backend_event(&other), BackendEvent::Other);
        }
        let done = json!({"type":"response.completed","response":{"id":"r1","output":[],
            "usage":{"input_tokens":100,"input_tokens_details":{"cached_tokens":40},"output_tokens":7}}});
        assert_eq!(
            backend_event(&done),
            BackendEvent::Ended {
                id: "r1".into(),
                failed: None,
                usage: BackendUsage {
                    input: 100,
                    cached: 40,
                    output: 7
                }
            }
        );
        let failed = json!({"type":"response.failed","response":{"id":"r1","error":{"code":"c","message":"no"}}});
        assert!(matches!(
            backend_event(&failed),
            BackendEvent::Ended { failed: Some((c, m)), .. } if c == "c" && m == "no"
        ));
        let cut = json!({"type":"response.incomplete","response":{"id":"r1",
            "incomplete_details":{"reason":"max_output_tokens"}}});
        assert!(matches!(
            backend_event(&cut),
            BackendEvent::Ended {
                failed: Some(_),
                ..
            }
        ));
        // The user changed the request: no failure.
        let cancelled = json!({"type":"response.cancelled","response":{"id":"r1"}});
        assert!(matches!(
            backend_event(&cancelled),
            BackendEvent::Ended { failed: None, .. }
        ));
    }

    #[test]
    fn the_start_event_has_the_documented_shape() {
        let v = session_start(
            "gpt-live-1.2",
            "marin",
            "talk",
            "work",
            &json!([{"name":"x"}]),
            &Extras {
                quick: true,
                history: Some("earlier".into()),
            },
        );
        assert_eq!(v["type"], "session.start");
        let s = &v["session"];
        assert_eq!(s["model"], "gpt-live-1.2");
        assert_eq!(s["audio"]["format"]["rate"], 24000);
        assert_eq!(s["audio"]["output"]["voice"], "marin");
        assert_eq!(s["store"], false);
        assert_eq!(s["delegation"]["type"], "responses");
        assert_eq!(s["delegation"]["responses"]["instructions"], "work");
        assert_eq!(s["delegation"]["responses"]["tools"][0]["name"], "x");
        assert_eq!(s["delegation"]["responses"]["reasoning"]["effort"], "low");
        assert_eq!(s["input"][0]["role"], "developer");
        assert_eq!(s["input"][0]["content"][0]["text"], HISTORY_NOTE);
        assert_eq!(s["input"][1]["role"], "user");
        assert_eq!(s["input"][1]["content"][0]["text"], "earlier");
        let plain = session_start("m", "v", "t", "w", &json!([]), &Extras::default());
        assert!(plain["session"].get("input").is_none());
        assert!(plain["session"]["delegation"]["responses"]
            .get("reasoning")
            .is_none());
        // `delegation_id` is required, and null for the whole session.
        for note in [thinking("a"), commentary("a")] {
            assert!(note.as_object().unwrap().contains_key("delegation_id"));
            assert!(note["delegation_id"].is_null());
        }
    }

    #[test]
    fn long_context_is_cut_below_the_token_limit_and_loses_nothing() {
        let ascii = "a".repeat(2000);
        let pieces = context_chunks(&ascii);
        assert!(pieces.iter().all(|p| p.len() <= 900));
        assert_eq!(pieces.concat(), ascii);
        let wide = "\u{65e5}".repeat(500);
        let pieces = context_chunks(&wide);
        assert!(pieces.iter().all(|p| p.chars().count() <= 225));
        assert_eq!(pieces.concat(), wide);
        assert_eq!(clip_context("short"), "short");
        assert_eq!(clip_context(""), "");
    }

    #[test]
    fn only_gpt_live_ids_use_this_protocol() {
        assert!(is_live_model("gpt-live-1.2"));
        assert!(!is_live_model("gpt-realtime-2.1"));
        assert!(!is_live_model("my-model"));
    }

    #[test]
    fn every_piece_of_somebody_elses_words_is_marked() {
        let text = "x".repeat(2000);
        let parts = marked_chunks("(data) ", &text);
        assert_eq!(parts.len(), 3);
        assert!(parts
            .iter()
            .all(|p| p.starts_with("(data) ") && p.len() <= 900));
        let whole: String = parts.iter().map(|p| &p["(data) ".len()..]).collect();
        assert_eq!(whole, text);
    }
}
