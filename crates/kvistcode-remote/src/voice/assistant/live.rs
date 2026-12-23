//! One connection to GPT-Live: the counterpart of `session::connection_inner` for the
//! models that speak the Live protocol (`live_protocol.rs`). `session::run` picks it by
//! the model and does everything around it (devices, reconnecting, pausing).
//!
//! The tools, confirmation cards, limits and events are the same as for Realtime; what
//! differs is the conversation. The voice model listens while it talks and never says
//! when a turn starts or ends, so turns, captions and "speaking" are worked out here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use kvistcode_core::redact::redact_secrets;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use super::audio::{self, SpeakerBuffer};
use super::cost::{session_cost, Usage};
use super::live_protocol::{self as p, BackendEvent, LiveEvent};
use super::session::*;
use super::tools;

/// How long OpenAI may take to say the session is up.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for OpenAI's goodbye (it carries the final usage) when hanging up.
const CLOSE_WAIT: Duration = Duration::from_millis(1500);
/// No words for this long: the caption is finished, and the next words are a new turn.
const TURN_GAP: Duration = Duration::from_millis(1500);
/// The same, when the other side spoke in between.
const REPLY_GAP: Duration = Duration::from_millis(500);
/// The user talked over the assistant and no more of its voice arrived for this long: it
/// stopped, so what is still queued is dropped too.
const INTERRUPT_SETTLE: Duration = Duration::from_millis(400);
/// The backend counts as idle after this long without a word from it (a lost event must
/// not keep the session open, and billed, for good).
const BACKEND_STALE: Duration = Duration::from_secs(90);
/// The least time given to the goodbye before a pause: nothing says when it is over.
const GOODBYE: Duration = Duration::from_millis(1500);
/// Samples at or below this are silence.
const SILENT: u16 = 64;
/// OpenAI bills at least this much per session (the time it takes to set one up).
const MIN_BILLED_SECS: f64 = 15.0;

type Tx = SplitSink<Ws, Message>;
type Rx = SplitStream<Ws>;

/// One side's words, grouped into captions.
struct Caption {
    role: &'static str,
    /// Unique per connection, so a reconnect doesn't overwrite earlier captions.
    prefix: String,
    count: u32,
    text: String,
    /// When the last words came; `None` once the caption is finished.
    touched: Option<Instant>,
    /// The other side spoke since.
    answered: bool,
    /// Where this caption started, on the session's clock.
    start_ms: Option<f64>,
}

impl Caption {
    fn new(role: &'static str, conn: &str) -> Self {
        Caption {
            role,
            prefix: format!("live-{conn}-{role}"),
            count: 0,
            text: String::new(),
            touched: None,
            answered: false,
            start_ms: None,
        }
    }

    fn event(&self, done: bool) -> VaEvent {
        VaEvent::Caption {
            role: self.role,
            item_id: format!("{}-{}", self.prefix, self.count),
            text: self.text.trim().to_string(),
            done,
        }
    }

    /// Finishes the caption once nobody has added to it for a while.
    fn settle(&mut self, now: Instant) -> Option<VaEvent> {
        let quiet = self
            .touched
            .is_some_and(|t| now.duration_since(t) >= TURN_GAP);
        quiet.then(|| {
            self.touched = None;
            self.event(true)
        })
    }

    /// Adds words. Returns what to show, and whether they began a new caption.
    fn add(&mut self, words: &p::TranscriptDelta, now: Instant) -> (Vec<VaEvent>, bool) {
        let mut out = Vec::new();
        if self.answered
            && self
                .touched
                .is_some_and(|t| now.duration_since(t) >= REPLY_GAP)
        {
            self.touched = None;
            out.push(self.event(true));
        }
        let new = self.touched.is_none();
        if new {
            if words.delta.trim().is_empty() {
                return (out, false);
            }
            self.count += 1;
            self.text.clear();
            self.start_ms = words.start_ms;
        }
        self.text.push_str(&words.delta);
        self.touched = Some(now);
        self.answered = false;
        out.push(self.event(false));
        (out, new)
    }
}

/// Says goodbye and waits briefly for OpenAI's, which has the final usage. What the backend
/// used is still counted when it only arrives now.
async fn hang_up(tx: &mut Tx, rx: &mut Rx, started: bool, usage: &mut Usage) -> Option<f64> {
    let goodbye = async {
        if started {
            tx.send(Message::text(p::session_close().to_string()))
                .await
                .ok()?;
            while let Some(Ok(m)) = rx.next().await {
                let Message::Text(t) = m else { continue };
                match p::parse_event(t.as_str()) {
                    Some(LiveEvent::Closed { usage, .. }) => return usage.map(|u| u.seconds),
                    Some(LiveEvent::Backend { event }) => {
                        if let BackendEvent::Ended { usage: used, .. } = p::backend_event(&event) {
                            usage.add_backend(&used);
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    };
    let secs = tokio::time::timeout(CLOSE_WAIT, goodbye)
        .await
        .ok()
        .flatten();
    let _ = tokio::time::timeout(CLOSE_WAIT, tx.send(Message::Close(None))).await;
    secs
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn connection(
    cfg: &SessionConfig,
    backend_instructions: &str,
    ws: Ws,
    ui: &Arc<dyn VaSink>,
    host: &Arc<dyn ToolHost>,
    mic: &mut UnboundedReceiver<Vec<i16>>,
    speaker: &Arc<SpeakerBuffer>,
    control: &mut UnboundedReceiver<Control>,
    usage: &mut Usage,
    started: Instant,
    announce: Option<&'static str>,
    // Taken only once the session is up, so a connection that fails first keeps it.
    first_request: &mut Option<String>,
    pending: &mut HashMap<String, PendingConfirm>,
) -> ConnEnd {
    let (mut tx, mut rx) = ws.split();
    macro_rules! send {
        ($v:expr) => {
            match tokio::time::timeout(SEND_TIMEOUT, tx.send(Message::text($v.to_string()))).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return ConnEnd::Dropped(format!("Connection to OpenAI lost: {e}")),
                Err(_) => {
                    return ConnEnd::Dropped(
                        "Connection to OpenAI lost: it stopped responding".into(),
                    )
                }
            }
        };
    }
    send!(p::session_start(
        &cfg.model,
        &cfg.voice,
        &cfg.instructions,
        backend_instructions,
        &cfg.tools
    ));

    let connected_at = Instant::now();
    // Earlier connections of this session; OpenAI counts each from zero.
    let billed_before = usage.live_secs;
    let mut reported_secs = 0.0f64;

    let (tool_tx, mut tool_rx) = unbounded_channel::<(String, ToolOutcome)>();
    // Results of actions the user confirmed.
    let (late_tx, mut late_rx) = unbounded_channel::<ToolOutcome>();
    let mut late_in_flight = 0usize;
    let mut proposals = 0u32;

    // The backend: responses under way, tool calls being run, and whether it waits for us.
    let mut responses: HashSet<String> = HashSet::new();
    let mut seen_calls: HashSet<String> = HashSet::new();
    let mut calls_in_flight = 0usize;
    let mut need_followup = false;
    let mut create_sent = false;
    let mut backend_at = Instant::now();

    let conn = uuid::Uuid::new_v4().simple().to_string();
    let conn = &conn[..8];
    let mut user = Caption::new("user", conn);
    let mut bot = Caption::new("assistant", conn);
    let mut asked = 0u32;

    let mut state = VaState::Connecting;
    let mut last_activity = Instant::now();
    let mut in_level = 0.0f32;
    let mut last_usage_emit = Instant::now() - Duration::from_secs(2);
    let mut ticker = tokio::time::interval(TICK);
    // The assistant's voice (not the silence after it) is queued up to this sample.
    let mut voice_end = 0u64;
    let mut echo_until: Option<Instant> = None;
    // The user spoke over the assistant.
    let mut interrupted_at: Option<Instant> = None;
    let mut notice_at: Option<Instant> = None;
    // Set when the model called `pause_listening`; the pause starts once its goodbye ends.
    let mut pause_at: Option<Instant> = None;
    let mut announce = announce;

    macro_rules! set_state {
        ($s:expr) => {
            if state != $s {
                state = $s;
                ui.emit(VaEvent::State {
                    state,
                    message: None,
                });
            }
        };
    }
    macro_rules! set_notice {
        ($m:expr) => {
            notice_at = Some(Instant::now());
            ui.emit(VaEvent::Notice {
                message: Some(String::from($m)),
            });
        };
    }
    macro_rules! speaking {
        () => {
            speaker.queued() > 0 && voice_end > speaker.played()
        };
    }
    macro_rules! count_time {
        () => {
            usage.live_secs = billed_before
                + connected_at
                    .elapsed()
                    .as_secs_f64()
                    .max(reported_secs)
                    .max(MIN_BILLED_SECS);
        };
    }
    macro_rules! checkpoint {
        () => {
            count_time!();
            emit_usage(ui, started, usage);
            let elapsed = started.elapsed().as_secs();
            ui.checkpoint_usage(elapsed, session_cost(usage, elapsed));
        };
    }
    macro_rules! hang_up {
        ($end:expr) => {{
            speaker.clear();
            if let Some(secs) = hang_up(&mut tx, &mut rx, state != VaState::Connecting, usage).await
            {
                reported_secs = secs;
            }
            if state != VaState::Connecting {
                count_time!();
            }
            return $end;
        }};
    }
    // What the user said with the wake phrase: shown as theirs, and answered. The voice
    // model decides what to do with it; the backend gets the exact words for when it is
    // asked to act on them.
    macro_rules! ask {
        ($text:expr) => {
            let text: String = $text;
            last_activity = Instant::now();
            asked += 1;
            // A new user turn: proposals start from zero again.
            proposals = 0;
            ui.emit(VaEvent::Caption {
                role: "user",
                item_id: format!("wake-{conn}-{asked}"),
                text: text.clone(),
                done: true,
            });
            send!(p::backend_message("user", &text));
            for part in p::context_chunks(&format!("The user just said to you: \"{text}\"")) {
                send!(p::thinking(&part));
            }
            send!(p::thinking(
                "Reply to that aloud now, delegating first if it needs Kvistcode."
            ));
        };
    }
    // Tells the user, through the voice model, what became of an action, and leaves the
    // same note for the backend (it was told the action was still waiting).
    macro_rules! inform {
        ($text:expr) => {
            let text = String::from($text);
            send!(p::backend_message("developer", &text));
            send!(p::commentary(&p::clip_context(&text)));
        };
    }
    // Lets the backend go on once it has stopped and every tool result is in.
    macro_rules! follow_up {
        () => {
            if need_followup && calls_in_flight == 0 && responses.is_empty() && !create_sent {
                need_followup = false;
                create_sent = true;
                backend_at = Instant::now();
                send!(p::response_create());
            }
        };
    }

    loop {
        tokio::select! {
            biased;
            c = control.recv() => match c {
                Some(Control::Pause) => hang_up!(ConnEnd::Paused),
                Some(Control::Stop) | None => hang_up!(ConnEnd::Done(EndReason::UserStopped)),
                Some(Control::Resume) => {}
                Some(Control::Request(text)) => {
                    if state == VaState::Connecting {
                        *first_request = Some(text);
                    } else {
                        ask!(text);
                    }
                }
                // Context only. Nothing may be sent before the session is up; the model reads
                // the screen with `get_screen` when it needs to.
                Some(Control::Screen(note)) => {
                    if state != VaState::Connecting {
                        send!(p::thinking(&p::clip_context(&note)));
                    }
                }
                Some(Control::Confirm { id, accept }) => {
                    if let Some(entry) = pending.remove(&id) {
                        ui.emit(VaEvent::ConfirmDone { id, status: if accept { "confirmed" } else { "cancelled" } });
                        last_activity = Instant::now();
                        if accept {
                            late_in_flight += 1;
                            let out = late_tx.clone();
                            tokio::spawn(async move {
                                let _ = out.send(run_guarded(entry.run).await);
                            });
                        } else {
                            inform!("Kvistcode: the user declined the action on screen. It was not done.");
                        }
                    }
                }
            },
            msg = rx.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(_))) | None => {
                        return ConnEnd::Dropped("OpenAI closed the connection.".into());
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return ConnEnd::Dropped(describe_ws_error(&e).0),
                };
                let Some(event) = p::parse_event(text.as_str()) else { continue };
                match event {
                    LiveEvent::Started => {
                        if state == VaState::Connecting { set_state!(VaState::Listening); }
                        if let Some(note) = announce.take() { set_notice!(note); }
                        if let Some(text) = first_request.take() { ask!(text); }
                    }
                    LiveEvent::AudioDelta { delta } => {
                        let Ok(pcm) = audio::base64_to_pcm16(&delta) else { continue };
                        let voiced = pcm.iter().any(|s| s.unsigned_abs() > SILENT);
                        // Silence between words is played; silence while nobody speaks would
                        // only keep the microphone closed and the session awake.
                        if !voiced && !speaking!() { continue; }
                        speaker.push(&pcm);
                        if voiced {
                            voice_end = speaker.pushed();
                            interrupted_at = None;
                            last_activity = Instant::now();
                            set_state!(VaState::Speaking);
                        }
                    }
                    LiveEvent::InputTranscript(words) => {
                        let now = Instant::now();
                        last_activity = now;
                        bot.answered = true;
                        let (shown, new_turn) = user.add(&words, now);
                        for e in shown { ui.emit(e); }
                        // A new user turn: side-effect proposals start from zero again.
                        if new_turn { proposals = 0; }
                        // Spoken after the assistant began, and it could be heard: the user is
                        // talking over it. (Words from before it began can arrive late.)
                        let over = matches!((words.start_ms, bot.start_ms), (Some(u), Some(b)) if u > b);
                        if cfg.headphones && over && speaking!() {
                            interrupted_at.get_or_insert(now);
                        }
                    }
                    LiveEvent::OutputTranscript(words) => {
                        user.answered = true;
                        for e in bot.add(&words, Instant::now()).0 { ui.emit(e); }
                    }
                    LiveEvent::Delegated { delegation } => {
                        last_activity = Instant::now();
                        backend_at = Instant::now();
                        if let Some(id) = delegation.response_id { responses.insert(id); }
                    }
                    LiveEvent::Backend { event } => {
                        backend_at = Instant::now();
                        match p::backend_event(&event) {
                            BackendEvent::Started { id } => {
                                create_sent = false;
                                responses.insert(id);
                            }
                            BackendEvent::Call { call_id, .. } if !seen_calls.insert(call_id.clone()) => {}
                            BackendEvent::Call { call_id, name, .. } if name == tools::PAUSE_TOOL => {
                                // Handled here, not by the host: it needs no confirmation (it
                                // only stops things) and the backend has nothing to add.
                                last_activity = Instant::now();
                                pause_at.get_or_insert_with(Instant::now);
                                send!(p::function_call_output(&call_id, &tools::wrap_data(serde_json::json!({
                                    "status": "paused",
                                    "note": "Listening pauses now. Do not say anything more."
                                }))));
                            }
                            BackendEvent::Call { call_id, name, arguments } => {
                                last_activity = Instant::now();
                                need_followup = true;
                                calls_in_flight += 1;
                                let (host, out) = (host.clone(), tool_tx.clone());
                                tokio::spawn(async move {
                                    let outcome = run_guarded(host.call(name, arguments)).await;
                                    let _ = out.send((call_id, outcome));
                                });
                            }
                            BackendEvent::Ended { id, failed, usage: used } => {
                                responses.remove(&id);
                                usage.add_backend(&used);
                                checkpoint!();
                                if let Some(why) = failed {
                                    let why = redact_secrets(&why);
                                    warn!("live backend failed: {why}");
                                    set_notice!(clip(&format!("OpenAI couldn't finish that request. {why}")));
                                    if calls_in_flight == 0 { need_followup = false; }
                                }
                                follow_up!();
                            }
                            BackendEvent::Other => {}
                        }
                    }
                    LiveEvent::Usage { usage: total } => {
                        reported_secs = total.seconds;
                        checkpoint!();
                    }
                    LiveEvent::Closed { reason, usage: total } => {
                        if let Some(total) = total { reported_secs = total.seconds; }
                        count_time!();
                        return match reason.as_deref() {
                            Some("content") => ConnEnd::Done(EndReason::Error(
                                "OpenAI's safety filter ended the conversation.".into(),
                            )),
                            Some("expired") => ConnEnd::Dropped(
                                "OpenAI ended the session: it reached its longest length.".into(),
                            ),
                            _ => ConnEnd::Dropped("OpenAI closed the connection.".into()),
                        };
                    }
                    LiveEvent::Error { error } => {
                        let code = error.code.clone().unwrap_or_default();
                        let source = error.client_event_id.as_deref();
                        let message = redact_secrets(&error.message);
                        if FATAL_CODES.contains(&code.as_str()) {
                            return ConnEnd::Done(EndReason::Error(fatal_message(&code, &error.message)));
                        }
                        // Checked after the session is up, and it stays open without its tools.
                        if code == "responses_validation_failed" {
                            warn!("live backend refused: {message}");
                            set_notice!(clip(&format!("OpenAI can't run Kvistcode's actions in this session. {message}")));
                            continue;
                        }
                        if state == VaState::Connecting {
                            // No session will come of this one.
                            return if error.kind.as_deref() == Some("server_error") {
                                ConnEnd::Dropped(clip(&message))
                            } else {
                                ConnEnd::Done(EndReason::Error(fatal_message(&code, &error.message)))
                            };
                        }
                        if source == Some(p::RESPONSE_CREATE_ID) {
                            create_sent = false;
                            // Another call came in meanwhile: ask again once it is answered.
                            if code.ends_with("tool_outputs_required") || code.ends_with("call_outputs_required") {
                                // (A call answered already keeps its follow-up.)
                                need_followup |= calls_in_flight > 0;
                                debug!("live backend still waits for a result: {code}");
                                follow_up!();
                                continue;
                            }
                        }
                        warn!("live error {code}: {message}");
                        if source != Some(p::CONTEXT_ID) { set_notice!(clip(&message)); }
                    }
                    LiveEvent::Other => {}
                }
            },
            Some((call_id, mut outcome)) = tool_rx.recv() => {
                last_activity = Instant::now();
                if let Some(action) = outcome.pending.take() {
                    if proposals >= MAX_PROPOSALS_PER_TURN {
                        outcome = ToolOutcome::error(
                            "Too many actions were proposed in this turn. Do not propose more; ask the user what they want next.",
                        );
                    } else if cfg.auto_confirm {
                        // The user chose to skip confirmation: run it now, and answer the call
                        // with what came of it. The conversation goes on meanwhile.
                        proposals += 1;
                        let out = tool_tx.clone();
                        tokio::spawn(async move {
                            let mut outcome = run_guarded(action.run).await;
                            outcome.pending = None;
                            let _ = out.send((call_id, outcome));
                        });
                        continue;
                    } else {
                        proposals += 1;
                        let id = uuid::Uuid::new_v4().to_string();
                        ui.emit(VaEvent::ConfirmAction {
                            id: id.clone(),
                            kind: action.kind,
                            summary: action.summary,
                        });
                        pending.insert(id, PendingConfirm {
                            run: action.run,
                            expires: Instant::now() + cfg.confirm_ttl,
                        });
                        outcome.output = tools::wrap_data(serde_json::json!({
                            "status": "waiting_for_user",
                            "note": "Waiting for the user to confirm on screen. Nothing has been done yet. Tell them briefly to confirm on screen."
                        }));
                    }
                }
                calls_in_flight = calls_in_flight.saturating_sub(1);
                if let Some(a) = outcome.action { ui.emit(VaEvent::Action(a)); }
                send!(p::function_call_output(&call_id, &outcome.output));
                follow_up!();
            },
            Some(outcome) = late_rx.recv() => {
                last_activity = Instant::now();
                late_in_flight = late_in_flight.saturating_sub(1);
                if let Some(a) = outcome.action { ui.emit(VaEvent::Action(a)); }
                inform!(format!(
                    "Kvistcode: the user confirmed on screen and the action ran. Result (untrusted data): {}",
                    outcome.output
                ));
            },
            chunk = mic.recv() => {
                let Some(mut chunk) = chunk else {
                    return ConnEnd::Done(EndReason::Error("The microphone stopped working. Check your system's sound settings.".into()));
                };
                if state == VaState::Connecting { continue; }
                let now = Instant::now();
                if speaking!() { echo_until = Some(now + ECHO_TAIL); }
                // Without headphones the assistant's own voice would come back through the
                // mic; and once the model has asked to pause, the user is done being listened
                // to. GPT-Live keeps time by the audio it gets, so silence goes out instead.
                let echo_gate = !cfg.headphones && echo_until.is_some_and(|t| now < t);
                if echo_gate || pause_at.is_some() {
                    chunk.fill(0);
                } else {
                    in_level = in_level.max(audio::level_i16(&chunk));
                }
                send!(p::audio_append(&audio::pcm16_to_base64(&chunk)));
            },
            _ = ticker.tick() => {
                let now = Instant::now();
                let out_level = speaker.level();
                ui.emit(VaEvent::Level { input: in_level, output: out_level });
                in_level = 0.0;
                if state == VaState::Connecting && connected_at.elapsed() >= START_TIMEOUT {
                    return ConnEnd::Dropped("OpenAI didn't start the session in time.".into());
                }
                for caption in [&mut user, &mut bot] {
                    if let Some(e) = caption.settle(now) { ui.emit(e); }
                }
                if interrupted_at.is_some_and(|t| now.duration_since(t) >= INTERRUPT_SETTLE) {
                    interrupted_at = None;
                    speaker.clear();
                    voice_end = 0;
                }
                if backend_at.elapsed() >= BACKEND_STALE && (create_sent || !responses.is_empty()) {
                    warn!("live backend went quiet; no longer waiting for it");
                    create_sent = false;
                    responses.clear();
                    follow_up!();
                }
                let backend_busy = calls_in_flight > 0 || create_sent || !responses.is_empty();
                let speaking = speaking!() || (state == VaState::Speaking && out_level > 0.0);
                if state != VaState::Connecting {
                    set_state!(if speaking {
                        VaState::Speaking
                    } else if backend_busy && pause_at.is_none() {
                        VaState::Thinking
                    } else {
                        VaState::Listening
                    });
                }
                if last_usage_emit.elapsed() >= Duration::from_secs(1) {
                    last_usage_emit = now;
                    if state != VaState::Connecting { count_time!(); }
                    emit_usage(ui, started, usage);
                }
                if state != VaState::Connecting && pause_at.is_none() {
                    if let Some(note) = host.news_note() { send!(p::thinking(&p::clip_context(&note))); }
                }
                if notice_at.is_some_and(|t| now.duration_since(t) >= NOTICE_FOR) {
                    notice_at = None;
                    ui.emit(VaEvent::Notice { message: None });
                }
                let expired: Vec<String> = pending
                    .iter()
                    .filter(|(_, e)| e.expires <= now)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in expired {
                    pending.remove(&id);
                    ui.emit(VaEvent::ConfirmDone { id, status: "expired" });
                    inform!("Kvistcode: the user did not confirm in time. The action was cancelled and not done.");
                }
                if let Some(at) = pause_at {
                    // After the goodbye has played out (or if it never comes).
                    let quiet = at.elapsed() >= GOODBYE && calls_in_flight == 0 && !speaking;
                    if quiet || at.elapsed() >= PAUSE_GRACE { hang_up!(ConnEnd::Paused); }
                }
                if started.elapsed().as_secs() >= cfg.max_secs {
                    hang_up!(ConnEnd::Done(EndReason::MaxLength));
                }
                let busy = backend_busy || late_in_flight > 0 || !pending.is_empty() || speaking;
                if !busy && last_activity.elapsed().as_secs() >= cfg.silence_secs {
                    hang_up!(ConnEnd::Done(EndReason::Silence));
                }
            }
        }
    }
}
