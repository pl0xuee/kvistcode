//! One connection to GPT-Live: the counterpart of `session::connection_inner` for the
//! models that speak the Live protocol (`live_protocol.rs`). `session::run` picks it by
//! the model and does everything around it (devices, reconnecting, pausing).
//!
//! The tools, confirmation cards, limits and events are the same as for Realtime; what
//! differs is the conversation. The voice model listens while it talks and never says
//! when a turn starts or ends, so turns, captions and "speaking" are worked out here.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use kvistcode_core::redact::redact_secrets;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use super::audio;
use super::cost::Usage;
use super::live_protocol::{self as p, BackendEvent, LiveEvent};
use super::log::{HISTORY_NOTE, RECORD_MARK};
use super::session::*;
use super::tools;
use super::turns::*;

/// How long OpenAI may take to say the session is up.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for OpenAI's goodbye (it carries the final usage) when hanging up.
const CLOSE_WAIT: Duration = Duration::from_millis(1500);
/// And then to close the connection. Together less than closing Kvistcode waits (2 s).
const LAST_WORD: Duration = Duration::from_millis(300);
/// No words for this long: the caption is finished, and the next words are a new turn.
const TURN_GAP: Duration = Duration::from_millis(1500);
/// The same, when the other side spoke in between.
const REPLY_GAP: Duration = Duration::from_millis(500);
/// The user talked over the assistant and no more of its voice arrived for this long: it
/// stopped, so what is still queued is dropped too.
const INTERRUPT_SETTLE: Duration = Duration::from_millis(400);
/// The backend counts as idle after this long without a word from it (a lost event must
/// not keep the session open, and billed, for good).
const BACKEND_STALE: Duration = Duration::from_secs(45);
/// The least time given to the goodbye before a pause: nothing says when it is over.
const GOODBYE: Duration = Duration::from_millis(1500);
/// What is said before the session is up is kept, at most this many chunks (10 s), and then
/// sent this many at a time for each new one.
const HELD_CHUNKS: usize = 250;
const CATCH_UP: usize = 3;
/// A tool has been running for this long without a word being said: say that it takes a while.
const SAY_WAITING_AFTER: Duration = Duration::from_secs(4);
const REQUEST_FAILED: &str = "Kvistcode: that request did not finish, because of a problem at OpenAI. Tell the \
user in a few words. If it was meant to do something, say you are not sure it went through and offer to check.";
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

    /// The user's words so far, to be asked again if the connection breaks.
    fn request(&self) -> Request {
        Request {
            id: format!("{}-{}", self.prefix, self.count),
            text: self.text.trim().to_string(),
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
    let _ = tokio::time::timeout(LAST_WORD, tx.send(Message::Close(None))).await;
    secs
}

pub(super) async fn connection(cx: &mut Conn<'_>, backend_instructions: &str, ws: Ws) -> ConnEnd {
    let (cfg, ui, host, speaker) = (cx.cfg, cx.ui, cx.host, cx.speaker);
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
    let plain = cx.carry.plain;
    let history = ui.history();
    send!(p::session_start(
        &cfg.model,
        &cfg.voice,
        &cfg.instructions,
        backend_instructions,
        &cfg.tools,
        &if plain {
            p::Extras::default()
        } else {
            p::Extras {
                quick: true,
                history: history.clone(),
            }
        }
    ));

    let connected_at = Instant::now();
    // Earlier connections of this session; OpenAI counts each from zero.
    let billed_before = cx.carry.usage.live_secs;
    let mut reported_secs = 0.0f64;

    // The backend: responses under way, tool calls being run, and whether it waits for us.
    let mut responses: HashSet<String> = HashSet::new();
    let mut seen_calls: HashSet<String> = HashSet::new();
    let mut need_followup = false;
    let mut create_sent = false;
    let mut backend_at = Instant::now();
    // Said once per request: that something failed, and that something takes a while.
    let mut told_failure = false;
    let mut told_waiting = false;

    let conn = uuid::Uuid::new_v4().simple().to_string();
    let conn = &conn[..8];
    let mut user = Caption::new("user", conn);
    let mut bot = Caption::new("assistant", conn);
    // A tool was called since the user's caption began.
    let mut user_acted = false;

    let mut state = VaState::Connecting;
    let mut last_activity = Instant::now();
    let mut in_level = 0.0f32;
    let mut last_usage_emit = Instant::now() - Duration::from_secs(2);
    let mut last_checkpoint = Instant::now();
    let mut ticker = tokio::time::interval(TICK);
    // What was said before the session was up, to be heard as soon as it is.
    let mut held: VecDeque<Vec<i16>> = VecDeque::new();
    // The assistant's voice (not the silence after it) is queued up to this sample.
    let mut voice_end = 0u64;
    let mut voice_at = Instant::now();
    let mut echo_until: Option<Instant> = None;
    let mut audible = Audible::default();
    let mut told = Told::default();
    let mut quiet_for = Quiet::default();
    // The user spoke over the assistant.
    let mut interrupted_at: Option<Instant> = None;
    let mut notice_at: Option<Instant> = None;
    // Set when the model called `pause_listening`; the pause starts once its goodbye ends.
    let mut pause_at: Option<Instant> = None;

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
    // Its voice is still to be played; and still heard, which in a browser is a bit longer.
    macro_rules! speaking {
        () => {
            speaker.queued() > 0 && voice_end > speaker.played()
        };
    }
    macro_rules! heard {
        () => {
            audible.update(speaking!(), speaker.lag(), Instant::now())
        };
    }
    macro_rules! count_time {
        () => {
            cx.carry.usage.live_secs = billed_before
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
            emit_usage(ui, cx.carry);
            checkpoint(ui, cx.carry);
        };
    }
    macro_rules! hang_up {
        ($end:expr) => {{
            speaker.clear();
            let up = state != VaState::Connecting;
            // First: Kvistcode may be closing and not wait for the goodbye.
            if up {
                checkpoint!();
            }
            if let Some(secs) = hang_up(&mut tx, &mut rx, up, &mut cx.carry.usage).await {
                reported_secs = secs;
            }
            if up {
                count_time!();
            }
            return $end;
        }};
    }
    // Something new from the user: what was proposed or said about the last request is over.
    macro_rules! new_turn {
        () => {
            cx.proposals = 0;
            told_failure = false;
            told_waiting = false;
            host.turn_started();
        };
    }
    // What the user typed or said with the wake phrase: shown as theirs, and answered. The
    // voice model decides what to do with it; the backend gets the exact words for when it is
    // asked to act on them.
    macro_rules! ask_requests {
        () => {
            if !cx.carry.requests.is_empty() {
                last_activity = Instant::now();
                new_turn!();
                // It was about to stop listening, but the user wants something after all.
                pause_at = None;
                while !cx.carry.requests.is_empty() {
                    let r = cx.carry.requests.remove(0);
                    cx.show_request(&r);
                    let text = r.text.clone();
                    cx.carry.asking(r);
                    send!(p::backend_message("user", &text));
                    for part in p::context_chunks(&format!("The user just said to you: \"{text}\""))
                    {
                        send!(p::thinking(&part));
                    }
                }
                send!(p::thinking(
                    "Reply to that aloud now, delegating first if it needs Kvistcode."
                ));
            }
        };
    }
    // Has the voice model say something Kvistcode knows, and leaves the same note for the
    // backend (it may have been told the action was still waiting).
    macro_rules! inform {
        ($text:expr) => {
            let text = String::from($text);
            last_activity = Instant::now();
            send!(p::backend_message("developer", &text));
            send!(p::commentary(&p::clip_context(&text)));
        };
    }
    // Somebody else's words for both: apart from Kvistcode's own, as data, and nothing to say aloud
    // by itself. In one piece per event, whole: a second spoken note could be a second reply.
    macro_rules! give_data {
        ($data:expr) => {
            let data = $data;
            send!(p::backend_message("user", &as_data(data)));
            for part in p::marked_chunks(DATA_MARK, data) {
                send!(p::thinking(&part));
            }
        };
    }
    // The same for both, without a word aloud.
    macro_rules! note {
        ($text:expr) => {
            let text = String::from($text);
            send!(p::backend_message("developer", &text));
            send!(p::thinking(&p::clip_context(&text)));
        };
    }
    // The user would otherwise hear nothing at all and wait for an answer.
    macro_rules! say_failed {
        () => {
            if !told_failure {
                told_failure = true;
                inform!(REQUEST_FAILED);
            }
        };
    }
    // Lets the backend go on once it has stopped and every tool result is in.
    macro_rules! follow_up {
        () => {
            if need_followup && cx.calls.len() == 0 && responses.is_empty() && !create_sent {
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
            c = cx.control.recv() => match c {
                Some(Control::Pause) => hang_up!(ConnEnd::Paused),
                Some(Control::Stop) | None => hang_up!(ConnEnd::Done(EndReason::UserStopped)),
                Some(Control::Lost) => hang_up!(ConnEnd::Done(EndReason::BrowserLost)),
                Some(Control::Resume) => {}
                Some(Control::Extend) => {
                    cx.carry.extend();
                    last_activity = Instant::now();
                }
                Some(Control::Request(text) | Control::Typed(text)) => {
                    cx.carry.ask(text);
                    if state != VaState::Connecting { ask_requests!(); }
                }
                // Context only. Nothing may be sent before the session is up; the model reads
                // the screen with `get_screen` when it needs to.
                Some(Control::Screen(note)) => {
                    if state != VaState::Connecting {
                        send!(p::thinking(&p::clip_context(&note)));
                    }
                }
                Some(Control::Confirm { id, accept }) => {
                    last_activity = Instant::now();
                    if let Some(note) = cx.answer_card(id, accept) { inform!(note); }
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
                    LiveEvent::Started { session } => {
                        if state == VaState::Connecting {
                            super::session::emit_model(ui, &session, &cfg.model);
                            set_state!(VaState::Listening);
                            if let Some(history) = &history {
                                // The docs don't say whether the backend sees the session's
                                // `input`; without that, the voice model needs it too.
                                send!(p::backend_message("developer", HISTORY_NOTE));
                                send!(p::backend_message("user", history));
                                if plain {
                                    for part in p::context_chunks(HISTORY_NOTE) { send!(p::thinking(&part)); }
                                    let record = history.strip_prefix(RECORD_MARK).unwrap_or(history);
                                    for part in p::marked_chunks(RECORD_MARK, record) { send!(p::thinking(&part)); }
                                }
                            }
                        }
                        if let Some(note) = cx.carry.announce.take() { set_notice!(note); }
                        ask_requests!();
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
                            voice_at = Instant::now();
                            interrupted_at = None;
                            last_activity = voice_at;
                            told.voice();
                            set_state!(VaState::Speaking);
                        }
                    }
                    LiveEvent::InputTranscript(words) => {
                        let now = Instant::now();
                        last_activity = now;
                        bot.answered = true;
                        let (shown, new) = user.add(&words, now);
                        for e in shown { ui.emit(e); }
                        if new {
                            user_acted = false;
                            new_turn!();
                        }
                        if user.touched.is_some() && !user_acted {
                            cx.carry.asking(user.request());
                        }
                        // Spoken after the assistant began, and it could be heard: the user is
                        // talking over it. (Words from before it began can arrive late.)
                        let over = matches!((words.start_ms, bot.start_ms), (Some(u), Some(b)) if u > b);
                        if cfg.headphones && over && heard!() {
                            interrupted_at.get_or_insert(now);
                        }
                    }
                    LiveEvent::OutputTranscript(words) => {
                        user.answered = true;
                        let (shown, new) = bot.add(&words, Instant::now());
                        for e in shown { ui.emit(e); }
                        // New words are the answer. Results that still go back and forth may not
                        // be in it.
                        if new && cx.calls.len() == 0 {
                            cx.carry.answered();
                        } else if new {
                            cx.carry.acted();
                        }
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
                                user_acted = true;
                                cx.carry.acted();
                                pause_at.get_or_insert_with(Instant::now);
                                send!(p::function_call_output(&call_id, &tools::wrap_data(serde_json::json!({
                                    "status": "paused",
                                    "note": "Listening pauses now. Do not say anything more."
                                }))));
                            }
                            BackendEvent::Call { call_id, name, arguments } => {
                                last_activity = Instant::now();
                                need_followup = true;
                                user_acted = true;
                                cx.carry.acted();
                                cx.call(call_id, name, arguments);
                            }
                            BackendEvent::Ended { id, failed, usage: used } => {
                                responses.remove(&id);
                                cx.carry.usage.add_backend(&used);
                                checkpoint!();
                                if let Some((code, why)) = failed {
                                    if FATAL_CODES.contains(&code.as_str()) {
                                        hang_up!(ConnEnd::Done(EndReason::Error(fatal_message(&code, &why))));
                                    }
                                    let why = redact_secrets(&why);
                                    warn!("live backend failed: {code} {why}");
                                    set_notice!(clip(&format!("OpenAI couldn't finish that request. {why}")));
                                    if cx.calls.len() == 0 { need_followup = false; }
                                    say_failed!();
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
                        // Checked after the session is up, and it would stay open, and billed,
                        // without its tools. The newer fields may be to blame: once without.
                        if code == "responses_validation_failed" {
                            warn!("live backend refused: {message}");
                            if !plain { hang_up!(ConnEnd::Plainer); }
                            hang_up!(ConnEnd::Done(EndReason::Error(clip(&format!(
                                "OpenAI can't run Kvistcode's actions with this model. {message}"
                            )))));
                        }
                        if state == VaState::Connecting {
                            // No session will come of this one.
                            return if error.kind.as_deref() == Some("server_error") {
                                ConnEnd::Dropped(clip(&message))
                            } else if !plain {
                                warn!("live start refused, trying a plainer one: {message}");
                                ConnEnd::Plainer
                            } else {
                                ConnEnd::Done(EndReason::Error(fatal_message(&code, &error.message)))
                            };
                        }
                        if source == Some(p::RESPONSE_CREATE_ID) {
                            create_sent = false;
                            // Another call came in meanwhile: ask again once it is answered.
                            if code.ends_with("tool_outputs_required") || code.ends_with("call_outputs_required") {
                                // (A call answered already keeps its follow-up.)
                                need_followup |= cx.calls.len() > 0;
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
            Some(done) = cx.tool_rx.recv() => {
                last_activity = Instant::now();
                if let Some((call_id, output)) = cx.settle(done) {
                    send!(p::function_call_output(&call_id, &output));
                    told.results();
                    follow_up!();
                }
            },
            // Nothing may be sent before the session is up.
            Some(late) = cx.carry.late_rx.recv(), if state != VaState::Connecting => {
                cx.carry.late_in_flight = cx.carry.late_in_flight.saturating_sub(1);
                let (note, data) = late.note();
                let (data, say) = (data.map(String::from), late.say());
                cx.carry.telling(late);
                if say {
                    if let Some(data) = &data { give_data!(data); }
                    inform!(note);
                    told.results();
                } else {
                    // Only the backend may still have a use for it.
                    if let Some(data) = &data { send!(p::backend_message("user", &as_data(data))); }
                    send!(p::backend_message("developer", &note));
                }
            },
            chunk = cx.mic.recv() => {
                let Some(mut chunk) = chunk else {
                    return ConnEnd::Done(EndReason::Error("The microphone stopped working. Check your system's sound settings.".into()));
                };
                if state == VaState::Connecting {
                    held.push_back(chunk);
                    if held.len() > HELD_CHUNKS { held.pop_front(); }
                    continue;
                }
                let now = Instant::now();
                if heard!() { echo_until = Some(now + speaker.lag() + ECHO_TAIL); }
                // Without headphones the assistant's own voice would come back through the
                // mic; and once the model has asked to pause, the user is done being listened
                // to. GPT-Live keeps time by the audio it gets, so silence goes out instead.
                let echo_gate = !cfg.headphones && echo_until.is_some_and(|t| now < t);
                if pause_at.is_some() { held.iter_mut().for_each(|c| c.fill(0)); }
                if echo_gate || pause_at.is_some() {
                    chunk.fill(0);
                } else {
                    in_level = in_level.max(audio::level_i16(&chunk));
                }
                // What was held goes first, a little faster than it was spoken until it has
                // caught up.
                held.push_back(chunk);
                for _ in 0..CATCH_UP {
                    let Some(chunk) = held.pop_front() else { break };
                    send!(p::audio_append(&audio::pcm16_to_base64(&chunk)));
                }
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
                    audible.cut();
                    told.interrupted();
                    voice_end = 0;
                }
                if backend_at.elapsed() >= BACKEND_STALE && (create_sent || !responses.is_empty()) {
                    warn!("live backend went quiet; no longer waiting for it");
                    create_sent = false;
                    responses.clear();
                    if need_followup { follow_up!(); } else { say_failed!(); }
                }
                let backend_busy = cx.calls.len() > 0 || create_sent || !responses.is_empty();
                let speaking = heard!() || (state == VaState::Speaking && out_level > 0.0);
                if state != VaState::Connecting {
                    set_state!(if speaking {
                        VaState::Speaking
                    } else if backend_busy && pause_at.is_none() {
                        VaState::Thinking
                    } else {
                        VaState::Listening
                    });
                    if !speaking && !backend_busy && told.silent() { host.reply_spoken(); }
                }
                if let Some(e) = cx.calls.label(now) { ui.emit(e); }
                if last_usage_emit.elapsed() >= Duration::from_secs(1) {
                    last_usage_emit = now;
                    if state != VaState::Connecting { count_time!(); }
                    emit_usage(ui, cx.carry);
                }
                if last_checkpoint.elapsed() >= CHECKPOINT_EVERY && state != VaState::Connecting {
                    last_checkpoint = now;
                    checkpoint!();
                }
                let user_talks = user.touched.is_some();
                let slow = cx.calls.since().is_some_and(|t| now.duration_since(t.max(voice_at)) >= SAY_WAITING_AFTER);
                if slow && !told_waiting && !speaking && !user_talks && pause_at.is_none() {
                    told_waiting = true;
                    send!(p::commentary("Kvistcode is still working on it; there is no result yet. Say so in a few words."));
                }
                let busy = backend_busy || speaking || user_talks || cx.working(last_activity);
                if state != VaState::Connecting && pause_at.is_none() {
                    let may_speak = quiet_for.may_speak(!busy, now);
                    if let Some(news) = host.news_note(may_speak) {
                        if news.say {
                            if let Some(data) = &news.data { give_data!(data); }
                            inform!(news.text);
                            told.results();
                        } else {
                            note!(news.text);
                        }
                    }
                }
                if notice_at.is_some_and(|t| now.duration_since(t) >= NOTICE_FOR) {
                    notice_at = None;
                    ui.emit(VaEvent::Notice { message: None });
                }
                if cx.expire_cards(now) { inform!(CARD_EXPIRED); }
                if let Some(at) = pause_at {
                    // After the goodbye has played out (or if it never comes).
                    let quiet = at.elapsed() >= GOODBYE && cx.calls.len() == 0 && !speaking;
                    if quiet || at.elapsed() >= PAUSE_GRACE { hang_up!(ConnEnd::Paused); }
                }
                let spent = ui.over_limit();
                match cx.carry.limit.check(cx.carry.elapsed(), spent.is_some(), !busy, now) {
                    Due::Nothing => {}
                    Due::Warn(secs) => {
                        ui.emit(VaEvent::EndingSoon { secs: Some(secs) });
                        if state != VaState::Connecting { send!(p::thinking(ENDING_SOON)); }
                    }
                    Due::End => hang_up!(ConnEnd::Done(
                        spent.map_or(EndReason::MaxLength, EndReason::Error)
                    )),
                }
                if !busy && last_activity.elapsed().as_secs() >= cfg.silence_secs {
                    hang_up!(ConnEnd::Done(EndReason::Silence));
                }
            }
        }
    }
}
