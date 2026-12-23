//! One voice-assistant session: the WebSocket conversation with OpenAI (the Realtime API
//! here, GPT-Live in `live.rs`), wired to an [`AudioDevices`] implementation, a [`ToolHost`] and a [`VaSink`] for UI
//! events. Nothing here touches Tauri or real devices, so tests run it against a fake
//! server with a null audio device.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use kvistcode_core::redact::redact_secrets;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use super::audio::{self, AudioDevices, AudioIo, SpeakerBuffer};
use super::cost::{session_cost, Usage};
use super::log::HISTORY_NOTE;
use super::protocol::{self as p, ServerEvent};
use super::turns::*;

pub const TOOL_TIMEOUT: Duration = Duration::from_secs(25);
pub(super) const TICK: Duration = Duration::from_millis(60);
/// Longest one message to the server may take to leave before the connection counts as lost.
pub(super) const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// At most this many side-effect proposals (start_agent, send_message and the like) per user
/// turn, a turn being the time since the last input transcript completed.
pub const MAX_PROPOSALS_PER_TURN: u32 = 6;
/// A confirmation the user doesn't answer expires after this long.
pub const CONFIRM_TTL: Duration = Duration::from_secs(60);
/// A connection that lasted this long counts as healthy, so a later drop gets a fresh
/// reconnect attempt.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// How long a non-fatal notice stays beside the live session.
pub(super) const NOTICE_FOR: Duration = Duration::from_secs(8);
/// After the model asks to pause, how long its goodbye may take before listening pauses
/// regardless.
pub(super) const PAUSE_GRACE: Duration = Duration::from_secs(10);
/// A user who has been speaking for this long has not: the event that they stopped was lost.
const SPEECH_STALE: Duration = Duration::from_secs(120);
/// A microphone level (0 to 1) that is somebody talking, not a quiet room.
const TALKING: f32 = 0.1;
/// A reply that gave no sign of life for this long never ends (its last event was lost).
const REPLY_STALE: Duration = Duration::from_secs(45);
/// How often what a session used is written down, whatever else happens.
pub(super) const CHECKPOINT_EVERY: Duration = Duration::from_secs(15);
/// OpenAI starts a reply by itself when the user stops speaking; ours waits this long for it.
const OWN_REPLY_WAIT: Duration = Duration::from_millis(1500);
/// Keep the mic closed this long after the assistant's audio stops (room echo tail).
pub(super) const ECHO_TAIL: Duration = Duration::from_millis(300);

/// Error codes that mean the request will never work; the session ends instead of
/// retrying.
pub(super) const FATAL_CODES: &[&str] = &[
    "invalid_api_key",
    "insufficient_quota",
    "billing_hard_limit_reached",
    "model_not_found",
    "access_terminated",
];
/// Races inherent to barge-in; harmless.
const BENIGN_CODES: &[&str] = &[
    "response_cancel_not_active",
    "item_truncate_invalid_item_id",
    "conversation_already_has_active_response",
];

/// An API key that never prints.
#[derive(Clone)]
pub struct ApiKey(pub String);

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(***)")
    }
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub url: String,
    pub api_key: ApiKey,
    pub model: String,
    pub voice: String,
    pub instructions: String,
    pub tools: Value,
    pub max_secs: u64,
    pub silence_secs: u64,
    pub reconnect_delay: Duration,
    /// Headphones: keep the mic open while the assistant speaks (allows barge-in).
    pub headphones: bool,
    /// Run proposed actions at once instead of waiting for the user to confirm on screen.
    pub auto_confirm: bool,
    pub confirm_ttl: Duration,
    /// Said with the wake phrase: asked as soon as the session is up.
    pub first_request: Option<String>,
    /// Set for a GPT-Live model: the instructions of the backend that runs the tools
    /// (`instructions` are then the voice model's). `None`: the Realtime API.
    pub live_backend: Option<String>,
}

/// Everything the UI is told, as `va-event`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VaEvent {
    State {
        state: VaState,
        message: Option<String>,
    },
    Level {
        input: f32,
        output: f32,
    },
    Caption {
        role: &'static str,
        item_id: String,
        text: String,
        done: bool,
    },
    Action(ActionLog),
    Usage {
        elapsed_secs: u64,
        cost_usd: f64,
    },
    /// The model this session runs on.
    Model {
        model: String,
    },
    Navigate {
        view: String,
        agent_id: Option<String>,
        /// A settings section or Mission Control tab.
        section: Option<String>,
    },
    /// A side effect the model wants; runs only if the user confirms (`va_confirm`).
    ConfirmAction {
        id: String,
        kind: String,
        summary: String,
    },
    /// The confirmation card is settled: "confirmed", "cancelled" or "expired".
    ConfirmDone {
        id: String,
        status: &'static str,
    },
    /// A non-fatal message shown beside a live session; `None` clears it.
    Notice {
        message: Option<String>,
    },
    /// What it is doing right now ("Checking your agents"), in fixed words; `None`: nothing.
    Working {
        label: Option<String>,
    },
    /// The session reaches its maximum length in about this many seconds; `None`: no longer
    /// (the user asked for more time).
    EndingSoon {
        secs: Option<u64>,
    },
    Ended {
        reason: String,
        error: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VaState {
    Connecting,
    Listening,
    Thinking,
    Speaking,
    /// Muted / asleep: no connection and no microphone, nothing is sent until resumed.
    Paused,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionLog {
    pub id: String,
    /// Tool name.
    pub kind: String,
    pub summary: String,
    pub agent_id: Option<String>,
    pub ok: bool,
    /// The whole text that was sent or the task that was given, for the panel to unfold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// It can still be taken back (`va_undo`).
    pub can_undo: bool,
    /// It was taken back. Sent as the same action (same `id`) again.
    pub undone: bool,
}

pub trait VaSink: Send + Sync {
    fn emit(&self, event: VaEvent);
    /// Session totals so far, to be persisted so a crash loses little.
    fn checkpoint_usage(&self, _elapsed_secs: u64, _cost_usd: f64) {}
    /// The conversation a new connection goes on with, for the model.
    fn history(&self) -> Option<String> {
        None
    }
    /// The user's limit on what voice may cost a day is reached: what to tell them.
    fn over_limit(&self) -> Option<String> {
        None
    }
}

pub struct ToolOutcome {
    /// What the model receives (already sanitized/wrapped).
    pub output: String,
    pub action: Option<ActionLog>,
    /// A side effect that must not run until the user confirms; `output` is ignored
    /// in favour of a "waiting" message.
    pub pending: Option<PendingAction>,
}

pub struct PendingAction {
    /// Tool name.
    pub kind: String,
    /// What the confirmation card says, including the full prompt.
    pub summary: String,
    /// Executes the action; polled only after the user confirms.
    pub run: ToolFuture,
    /// Show the card even when the user turned confirmations off.
    pub always_confirm: bool,
}

impl ToolOutcome {
    pub fn error(msg: &str) -> Self {
        ToolOutcome {
            output: super::tools::wrap_error(msg),
            action: None,
            pending: None,
        }
    }
}

pub type ToolFuture = Pin<Box<dyn Future<Output = ToolOutcome> + Send>>;

pub trait ToolHost: Send + Sync {
    fn call(&self, name: String, arguments: String) -> ToolFuture;
    /// What the agents did in the background (fixed words, agent numbers only), when a note
    /// is due. Polled by the session. `may_speak`: nobody is talking and nothing is running,
    /// so a note to be said aloud ([`News::say`]) may be handed out now; otherwise it waits.
    fn news_note(&self, _may_speak: bool) -> Option<News> {
        None
    }
    /// The user began to speak (or typed): "this agent" means what is on screen now.
    fn turn_started(&self) {}
    /// The reply that followed the last tool results was spoken to its end.
    fn reply_spoken(&self) {}
    /// How long this tool may take.
    fn timeout(&self, _name: &str) -> Duration {
        TOOL_TIMEOUT
    }
}

/// A note from [`ToolHost::news_note`].
#[derive(Debug, Clone, PartialEq)]
pub struct News {
    /// Kvistcode's own words only.
    pub text: String,
    /// What an agent wrote, if anything: goes out apart from `text`, as untrusted data.
    pub data: Option<String>,
    /// Tell the user now, in a short sentence. Otherwise it is context only.
    pub say: bool,
}

#[derive(Debug)]
pub enum Control {
    Stop,
    /// Mute / pause listening / go to sleep: one state. The connection is closed and
    /// the microphone released until [`Control::Resume`].
    Pause,
    Resume,
    /// The user moved to another screen, agent or project: a silent note for the model.
    Screen(String),
    /// The user answered a `ConfirmAction` card.
    Confirm {
        id: String,
        accept: bool,
    },
    /// The user said the wake phrase and then this. Resumes a paused session too.
    Request(String),
    /// The same, typed in the panel: the exact words.
    Typed(String),
    /// The user wants to go on past the maximum length.
    Extend,
    /// The browser that carried the audio is gone.
    Lost,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EndReason {
    UserStopped,
    MaxLength,
    Silence,
    /// The browser that carried the audio went away.
    BrowserLost,
    Error(String),
}

impl EndReason {
    pub fn label(&self) -> String {
        match self {
            EndReason::UserStopped => "ended".into(),
            EndReason::MaxLength => "maximum session length reached".into(),
            EndReason::Silence => "ended after silence".into(),
            EndReason::BrowserLost => "the connection to the browser was lost".into(),
            EndReason::Error(m) => m.clone(),
        }
    }
}

pub struct SessionEnd {
    pub reason: EndReason,
    pub elapsed_secs: u64,
    pub usage: Usage,
}

pub(super) enum ConnEnd {
    Done(EndReason),
    /// The user (or the model, on request) paused listening.
    Paused,
    /// Connection lost; worth one retry.
    Dropped(String),
    /// OpenAI refused a newer field of the session start: connect again without them.
    Plainer,
}

pub(super) fn describe_ws_error(e: &tokio_tungstenite::tungstenite::Error) -> (String, bool) {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::Http(resp) => match resp.status().as_u16() {
            401 => (
                "OpenAI rejected the API key. Check the account's key in Accounts.".into(),
                true,
            ),
            403 => (
                "OpenAI denied access to this voice model for this key.".into(),
                true,
            ),
            404 => (
                "OpenAI doesn't know this model. Pick another in Settings.".into(),
                true,
            ),
            429 => (
                "OpenAI rate limit or quota reached. Check billing on your OpenAI account.".into(),
                true,
            ),
            s => (
                format!("OpenAI refused the connection (HTTP {s})."),
                s < 500,
            ),
        },
        // Retrying can't help: the stored key itself can't be sent.
        E::Utf8(m) if m.as_str() == BAD_KEY_CHARS => (
            "The OpenAI API key has characters a key can't have. Enter it again in Accounts."
                .into(),
            true,
        ),
        E::Io(_) | E::Tls(_) | E::Url(_) => (
            "Couldn't reach OpenAI. Check your internet connection.".into(),
            false,
        ),
        other => (format!("Connection to OpenAI failed: {other}"), false),
    }
}

/// Runs a session to completion.
pub async fn run(
    cfg: SessionConfig,
    sink: Arc<dyn VaSink>,
    host: Arc<dyn ToolHost>,
    mut devices: Box<dyn AudioDevices>,
    mut control: UnboundedReceiver<Control>,
) -> SessionEnd {
    let mut carry = Carry::new(&cfg, &sink);
    macro_rules! finish {
        ($reason:expr) => {
            return SessionEnd {
                reason: $reason,
                elapsed_secs: carry.elapsed().as_secs(),
                usage: carry.usage,
            }
        };
    }
    sink.emit(VaEvent::State {
        state: VaState::Connecting,
        message: None,
    });
    let mut io = match open_devices(devices).await {
        Some((d, Ok(io))) => {
            devices = d;
            io
        }
        Some((_, Err(e))) => finish!(EndReason::Error(e)),
        None => finish!(EndReason::Error(DEVICES_ERROR.into())),
    };
    let mut attempt = 0;
    // Set when the user muted while a reconnect was waiting: pause instead of connecting.
    let mut pause_next = false;
    loop {
        if let Some(why) = sink.over_limit() {
            finish!(EndReason::Error(why));
        }
        let ws = if std::mem::take(&mut pause_next) {
            None
        } else {
            match connect_or_stop(&cfg, &mut control, &mut carry).await {
                Ok(Gate::Ready(ws)) => Some(ws),
                Ok(Gate::End(reason)) => finish!(reason),
                Ok(Gate::Pause) => None,
                Err(e) => {
                    let (msg, fatal) = describe_ws_error(&e);
                    warn!("realtime connect failed: {msg}");
                    if fatal || attempt >= 1 {
                        finish!(EndReason::Error(msg));
                    }
                    attempt += 1;
                    sink.emit(VaEvent::State {
                        state: VaState::Connecting,
                        message: Some("Reconnecting".into()),
                    });
                    match sleep_or_stop(cfg.reconnect_delay, &mut control, &mut carry).await {
                        Gate::Ready(()) => continue,
                        Gate::End(reason) => finish!(reason),
                        Gate::Pause => None,
                    }
                }
            }
        };
        let connected_at = Instant::now();
        let end = match ws {
            // Muted before the connection was up: nothing to hang up, just pause.
            None => ConnEnd::Paused,
            Some(ws) => {
                connection(
                    &cfg,
                    ws,
                    &sink,
                    &host,
                    &mut io.mic,
                    &io.speaker,
                    &mut control,
                    &mut carry,
                )
                .await
            }
        };
        // What it used last counts before anything else is decided (the limit for today).
        checkpoint(&sink, &carry);
        match end {
            ConnEnd::Done(reason) => finish!(reason),
            ConnEnd::Paused => {
                // Why a pause closes the connection and releases the devices instead of
                // just not sending audio: nothing is open, so nothing can leak or be
                // billed, the microphone indicator goes off, and no idle socket outlives
                // OpenAI's session cap. The next connection is given the conversation so
                // far (`VaSink::history`). A paused session lives only in this process:
                // quitting Kvistcode ends it, nothing is stored.
                drop(io);
                sink.emit(VaEvent::State {
                    state: VaState::Paused,
                    message: None,
                });
                emit_usage(&sink, &carry);
                carry.pause();
                let ended = wait_for_resume(&mut control, &mut carry).await;
                carry.resume();
                if let Some(reason) = ended {
                    finish!(reason);
                }
                sink.emit(VaEvent::State {
                    state: VaState::Connecting,
                    message: None,
                });
                io = match open_devices(devices).await {
                    Some((d, Ok(io))) => {
                        devices = d;
                        io
                    }
                    Some((_, Err(e))) => finish!(EndReason::Error(e)),
                    None => finish!(EndReason::Error(DEVICES_ERROR.into())),
                };
                attempt = 0;
                carry.announce = None;
            }
            // Not the network's fault, so it costs no attempt; there is only one of these.
            ConnEnd::Plainer => {
                carry.plain = true;
                io.speaker.clear();
                sink.emit(VaEvent::State {
                    state: VaState::Connecting,
                    message: None,
                });
            }
            ConnEnd::Dropped(msg) => {
                warn!("realtime connection dropped: {msg}");
                attempt = attempts_after_drop(attempt, connected_at.elapsed());
                if attempt >= 1 {
                    finish!(EndReason::Error(msg));
                }
                attempt += 1;
                carry.announce = Some("Reconnected");
                io.speaker.clear();
                sink.emit(VaEvent::State {
                    state: VaState::Connecting,
                    message: Some("Reconnecting".into()),
                });
                match sleep_or_stop(cfg.reconnect_delay, &mut control, &mut carry).await {
                    Gate::Ready(()) => {}
                    Gate::End(reason) => finish!(reason),
                    Gate::Pause => pause_next = true,
                }
            }
        }
    }
}

/// What the user asked for while the session waited on something (a handshake, a delay).
enum Gate<T> {
    Ready(T),
    End(EndReason),
    Pause,
}

/// Applies a control message that arrives while no connection is up. A request is kept
/// for the next connection to answer. A confirmation can't be answered (its connection
/// is gone and its card was cancelled), and a screen change needs no note: the model
/// reads the screen with `get_screen` when it needs to.
fn gate_control<T>(ctrl: Option<Control>, carry: &mut Carry) -> Option<Gate<T>> {
    match ctrl {
        None | Some(Control::Stop) => Some(Gate::End(EndReason::UserStopped)),
        Some(Control::Lost) => Some(Gate::End(EndReason::BrowserLost)),
        Some(Control::Pause) => Some(Gate::Pause),
        Some(Control::Request(text) | Control::Typed(text)) => {
            carry.ask(text);
            None
        }
        Some(Control::Extend) => {
            carry.extend();
            None
        }
        Some(Control::Resume | Control::Screen(_) | Control::Confirm { .. }) => None,
    }
}

/// Connects to OpenAI, giving up early if the user stops or mutes (or the
/// control channel closes) before the handshake completes.
async fn connect_or_stop(
    cfg: &SessionConfig,
    control: &mut UnboundedReceiver<Control>,
    carry: &mut Carry,
) -> Result<Gate<Ws>, tokio_tungstenite::tungstenite::Error> {
    let conn = connect(cfg);
    tokio::pin!(conn);
    loop {
        tokio::select! {
            res = &mut conn => return res.map(Gate::Ready),
            ctrl = control.recv() => if let Some(gate) = gate_control(ctrl, carry) {
                return Ok(gate);
            }
        }
    }
}

/// Sleeps for `delay`, ending early if the user stops or mutes or the control channel
/// closes.
async fn sleep_or_stop(
    delay: Duration,
    control: &mut UnboundedReceiver<Control>,
    carry: &mut Carry,
) -> Gate<()> {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return Gate::Ready(()),
            ctrl = control.recv() => if let Some(gate) = gate_control(ctrl, carry) {
                return gate;
            }
        }
    }
}

const DEVICES_ERROR: &str = "Couldn't open the audio devices.";

/// Opening the devices can block for seconds (the audio threads reply within 10 s), so
/// it runs off the async threads. The devices come back so they can be reopened after a
/// pause; `None` means the opener panicked.
async fn open_devices(
    mut devices: Box<dyn AudioDevices>,
) -> Option<(Box<dyn AudioDevices>, Result<AudioIo, String>)> {
    tokio::task::spawn_blocking(move || {
        let io = devices.open();
        (devices, io)
    })
    .await
    .ok()
}

/// Waits while paused. `None` to resume, else why the session ends. A request (the wake
/// phrase and what followed it, or typed) resumes too, and is kept to be asked.
async fn wait_for_resume(
    control: &mut UnboundedReceiver<Control>,
    carry: &mut Carry,
) -> Option<EndReason> {
    loop {
        match control.recv().await {
            Some(Control::Resume) => return None,
            Some(Control::Request(text) | Control::Typed(text)) => {
                carry.ask(text);
                return None;
            }
            Some(Control::Lost) => return Some(EndReason::BrowserLost),
            Some(Control::Stop) | None => return Some(EndReason::UserStopped),
            Some(Control::Extend) => carry.extend(),
            Some(_) => {}
        }
    }
}

/// Reconnect attempts already used after a connection dropped: a connection that was
/// healthy for [`STABLE_AFTER`] earns a fresh attempt.
pub(super) fn attempts_after_drop(attempt: u32, connected_for: Duration) -> u32 {
    if connected_for >= STABLE_AFTER {
        0
    } else {
        attempt
    }
}

const BAD_KEY_CHARS: &str = "invalid key characters";

pub(super) type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(cfg: &SessionConfig) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = cfg.url.as_str().into_client_request()?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", cfg.api_key.0))
        .map_err(|_| tokio_tungstenite::tungstenite::Error::Utf8(BAD_KEY_CHARS.into()))?;
    auth.set_sensitive(true);
    req.headers_mut().insert("Authorization", auth);
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| {
        tokio_tungstenite::tungstenite::Error::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "connect timeout",
        ))
    })??;
    Ok(ws)
}

#[derive(Default)]
struct ItemAudio {
    start_pushed: u64,
    samples: u64,
}

pub(super) struct PendingConfirm {
    pub run: ToolFuture,
    pub expires: Instant,
}

/// What one connection works with.
pub(super) struct Conn<'a> {
    pub cfg: &'a SessionConfig,
    pub ui: &'a Arc<dyn VaSink>,
    pub host: &'a Arc<dyn ToolHost>,
    pub mic: &'a mut UnboundedReceiver<Vec<i16>>,
    pub speaker: &'a Arc<SpeakerBuffer>,
    pub control: &'a mut UnboundedReceiver<Control>,
    pub carry: &'a mut Carry,
    /// Cards on screen, by their id.
    pub pending: HashMap<String, PendingConfirm>,
    /// Side effects proposed since the user last spoke.
    pub proposals: u32,
    pub calls: Calls,
    pub tool_tx: UnboundedSender<ToolDone>,
    pub tool_rx: UnboundedReceiver<ToolDone>,
}

impl Conn<'_> {
    /// Runs a tool the model called; the answer comes on `tool_rx`.
    pub fn call(&mut self, call_id: String, name: String, arguments: String) {
        self.calls.start(&call_id, &name);
        let limit = self.host.timeout(&name);
        let fut = self.host.call(name, arguments);
        self.run(call_id, fut, limit);
    }

    fn run(&self, call_id: String, fut: ToolFuture, limit: Duration) {
        self.carry
            .runner
            .call(call_id, fut, limit, self.tool_tx.clone());
    }

    /// What to answer a call that is done. `None` when it isn't yet: it proposed an action
    /// and the user chose to skip confirmation, so that runs first. Answering twice
    /// ("running", then the result) made the assistant speak twice.
    pub fn settle(&mut self, done: ToolDone) -> Option<(String, String)> {
        let ToolDone {
            call_id,
            mut outcome,
            slow,
        } = done;
        if slow {
            self.carry.late_in_flight += 1;
        }
        // (A slow one still has its result to come, and a card has a note of its own.)
        let result = !slow && outcome.pending.is_none();
        if let Some(action) = outcome.pending.take() {
            if self.proposals >= MAX_PROPOSALS_PER_TURN {
                outcome = ToolOutcome::error(
                    "Too many actions were proposed in this turn. Do not propose more; ask the user what they want next.",
                );
            } else {
                self.proposals += 1;
                if self.cfg.auto_confirm && !action.always_confirm {
                    let limit = self.host.timeout(&action.kind);
                    self.run(call_id, action.run, limit);
                    return None;
                }
                let id = uuid::Uuid::new_v4().to_string();
                self.ui.emit(VaEvent::ConfirmAction {
                    id: id.clone(),
                    kind: action.kind,
                    summary: action.summary,
                });
                self.pending.insert(
                    id,
                    PendingConfirm {
                        run: action.run,
                        expires: Instant::now() + self.cfg.confirm_ttl,
                    },
                );
                outcome.output = super::tools::wrap_data(serde_json::json!({
                    "status": "waiting_for_user",
                    "note": "Waiting for the user to confirm on screen. Nothing has been done yet. Tell them briefly to confirm on screen."
                }));
            }
        }
        self.calls.done(&call_id);
        let output = outcome.output.clone();
        if result {
            self.carry.telling(Late {
                why: LateWhy::Orphan,
                outcome,
            });
        }
        Some((call_id, output))
    }

    /// The user's answer to a card. Returns what to tell the model now, if anything; the
    /// result of an accepted action comes on `late_rx`.
    pub fn answer_card(&mut self, id: String, accept: bool) -> Option<&'static str> {
        let entry = self.pending.remove(&id)?;
        self.ui.emit(VaEvent::ConfirmDone {
            id,
            status: if accept { "confirmed" } else { "cancelled" },
        });
        if accept {
            self.carry.late_in_flight += 1;
            self.carry.runner.confirmed(entry.run);
            None
        } else {
            Some("Kvistcode: the user declined the action on screen. It was not done.")
        }
    }

    /// Takes down the cards nobody answered. `true` when there were any.
    pub fn expire_cards(&mut self, now: Instant) -> bool {
        let expired: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, e)| e.expires <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &expired {
            self.pending.remove(id);
            self.ui.emit(VaEvent::ConfirmDone {
                id: id.clone(),
                status: "expired",
            });
        }
        !expired.is_empty()
    }

    /// Something is under way that the user may be waiting for.
    pub fn working(&self, last_activity: Instant) -> bool {
        self.calls.len() > 0
            || !self.pending.is_empty()
            || (self.carry.late_in_flight > 0 && last_activity.elapsed() < LATE_KEEPS_OPEN)
    }

    pub fn show_request(&self, r: &Request) {
        self.ui.emit(VaEvent::Caption {
            role: "user",
            item_id: r.id.clone(),
            text: r.text.clone(),
            done: true,
        });
    }
}

pub(super) const CARD_EXPIRED: &str =
    "Kvistcode: the user did not confirm in time. The action was cancelled and not done.";
/// For the model, silently, when the longest session length is near.
pub(super) const ENDING_SOON: &str = "Kvistcode: this conversation ends by itself in about a minute, because it \
reaches the length the user allows. They can press \"Keep going\" on screen for more. Mention it in a few words \
only if there is a natural pause.";

#[allow(clippy::too_many_arguments)]
async fn connection(
    cfg: &SessionConfig,
    ws: Ws,
    ui: &Arc<dyn VaSink>,
    host: &Arc<dyn ToolHost>,
    mic: &mut UnboundedReceiver<Vec<i16>>,
    speaker: &Arc<SpeakerBuffer>,
    control: &mut UnboundedReceiver<Control>,
    carry: &mut Carry,
) -> ConnEnd {
    let (tool_tx, tool_rx) = unbounded_channel();
    let mut cx = Conn {
        cfg,
        ui,
        host,
        mic,
        speaker,
        control,
        carry,
        pending: HashMap::new(),
        proposals: 0,
        calls: Calls::default(),
        tool_tx,
        tool_rx,
    };
    let end = match &cfg.live_backend {
        Some(backend) => super::live::connection(&mut cx, backend, ws).await,
        None => connection_inner(&mut cx, ws).await,
    };
    let broke = matches!(end, ConnEnd::Dropped(_) | ConnEnd::Plainer);
    cx.carry.connection_over(broke, !cx.pending.is_empty());
    // Confirmations belong to this conversation; a new connection can't answer them.
    for id in std::mem::take(&mut cx.pending).into_keys() {
        ui.emit(VaEvent::ConfirmDone {
            id,
            status: "cancelled",
        });
    }
    // What the tools still return goes to the next connection, if there is one.
    cx.carry.late_in_flight += cx.calls.len();
    if let Some(e) = cx.calls.end() {
        ui.emit(e);
    }
    cx.tool_rx.close();
    while let Ok(done) = cx.tool_rx.try_recv() {
        cx.carry.runner.orphan(done);
    }
    end
}

async fn connection_inner(cx: &mut Conn<'_>, ws: Ws) -> ConnEnd {
    let (cfg, ui, host, speaker) = (cx.cfg, cx.ui, cx.host, cx.speaker);
    let (mut tx, mut rx) = ws.split();
    // With a deadline: a connection that went silent would otherwise park the loop in a send
    // once the socket's buffer filled, and Stop, Pause and the session limits with it.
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
    macro_rules! hang_up {
        ($end:expr) => {{
            speaker.clear();
            // First: Kvistcode may be closing and not wait for the goodbye.
            checkpoint(ui, cx.carry);
            let _ = tokio::time::timeout(SEND_TIMEOUT, tx.send(Message::Close(None))).await;
            return $end;
        }};
    }
    // Items OpenAI has not acknowledged yet: a reply that began before it had one did not see it.
    let mut unacked = 0usize;
    let mut acked: HashSet<String> = HashSet::new();
    macro_rules! send_item {
        ($v:expr) => {
            unacked += 1;
            send!($v);
        };
    }
    send!(p::session_update(
        &cfg.model,
        &cfg.voice,
        &cfg.instructions,
        &cfg.tools
    ));
    if let Some(history) = ui.history() {
        send_item!(p::system_note(HISTORY_NOTE));
        send_item!(p::user_text(&history));
    }

    let mut audio_items: HashMap<String, ItemAudio> = HashMap::new();
    let mut cancelled: HashSet<String> = HashSet::new();
    let mut user_text: HashMap<String, String> = HashMap::new();
    let mut bot_text: HashMap<String, String> = HashMap::new();
    let mut current_item: Option<String> = None;
    let mut response_active = false;
    // The reply under way is one we asked for (OpenAI starts its own when the user stops).
    let mut reply_asked = false;
    let mut need_followup = false;
    // When the reply under way last gave a sign of life.
    let mut reply_at = Instant::now();
    // A reply began since the last thing sent that wants one; and the user spoke since the last
    // answer.
    let mut replying = false;
    let mut spoke = false;
    // The user is speaking since; and when they last stopped, until the reply to it starts.
    let mut user_since: Option<Instant> = None;
    let mut user_done: Option<Instant> = None;
    // The microphone last heard something louder than a quiet room.
    let mut loud_at = Instant::now();
    let mut state = VaState::Connecting;
    let mut last_activity = Instant::now();
    let mut in_level = 0.0f32;
    let mut last_usage_emit = Instant::now() - Duration::from_secs(2);
    let mut last_checkpoint = Instant::now();
    let mut ticker = tokio::time::interval(TICK);
    let mut echo_until: Option<Instant> = None;
    let mut audible = Audible::default();
    let mut told = Told::default();
    let mut quiet_for = Quiet::default();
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
    // The user has the floor: they are speaking, or just stopped and OpenAI starts a reply
    // by itself. Asking for one now would talk over them, or answer twice.
    macro_rules! user_talks {
        () => {
            user_since.is_some_and(|t| t.max(loud_at).elapsed() < SPEECH_STALE)
        };
    }
    macro_rules! user_turn {
        () => {
            user_talks!() || user_done.is_some_and(|t| t.elapsed() < OWN_REPLY_WAIT)
        };
    }
    macro_rules! create_reply {
        () => {
            need_followup = false;
            response_active = true;
            reply_asked = true;
            reply_at = Instant::now();
            send!(p::response_create());
        };
    }
    // Lets the model speak, now or as soon as it can.
    macro_rules! reply {
        () => {
            if response_active || user_turn!() {
                need_followup = true;
            } else {
                create_reply!();
            }
        };
    }
    // The reply that waited for tool results, another reply or the user.
    macro_rules! follow_up {
        () => {
            if need_followup && cx.calls.len() == 0 && !response_active && !user_turn!() {
                create_reply!();
            }
        };
    }
    // What the user typed or said with the wake phrase: shown as theirs, and answered.
    macro_rules! ask_requests {
        () => {
            if !cx.carry.requests.is_empty() {
                last_activity = Instant::now();
                // A new user turn, like a finished transcript: proposals start from zero again.
                cx.proposals = 0;
                host.turn_started();
                // It was about to stop listening, but the user wants something after all.
                pause_at = None;
                while !cx.carry.requests.is_empty() {
                    let r = cx.carry.requests.remove(0);
                    cx.show_request(&r);
                    let text = p::user_text(&r.text);
                    cx.carry.asking(r);
                    send_item!(text);
                }
                replying = false;
                reply!();
            }
        };
    }
    // Tells the model something Kvistcode knows (not the user, not a tool) and lets it speak.
    macro_rules! inform {
        ($text:expr) => {
            last_activity = Instant::now();
            send_item!(p::system_note(&String::from($text)));
            reply!();
        };
    }

    loop {
        tokio::select! {
            biased;
            c = cx.control.recv() => match c {
                // Say nothing more and send nothing more: hang up right here.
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
                // Context only: no reply is asked for, so nothing is said aloud.
                Some(Control::Screen(note)) => { send_item!(p::system_note(&note)); }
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
                let Some(event) = p::parse_server_event(text.as_str()) else { continue };
                match event {
                    ServerEvent::SessionCreated { session } | ServerEvent::SessionUpdated { session } => {
                        if state == VaState::Connecting {
                            emit_model(ui, &session, &cfg.model);
                            set_state!(VaState::Listening);
                        }
                        if let Some(note) = cx.carry.announce.take() {
                            set_notice!(note);
                        }
                        ask_requests!();
                    }
                    ServerEvent::ItemAdded { item } => {
                        let ours = item.kind == "function_call_output"
                            || (item.kind == "message" && item.is_text());
                        // (Named twice for one item: when it is created, and when it is added.)
                        if ours && acked.insert(item.id) { unacked = unacked.saturating_sub(1); }
                    }
                    ServerEvent::Error { error } => {
                        let code = error.code.clone().unwrap_or_default();
                        if error.event_id.as_deref() == Some(p::RESPONSE_CREATE_ID) {
                            // Our reply request was refused, so no `response.done` will clear
                            // it. Busy with another reply: ask again once that one ends.
                            // Anything else: nothing is running, so don't wait for it.
                            reply_asked = false;
                            if code == "conversation_already_has_active_response" {
                                response_active = true;
                                need_followup = true;
                            } else {
                                response_active = false;
                            }
                        } else if !BENIGN_CODES.contains(&code.as_str()) {
                            // It may have been an item, which then never arrives.
                            unacked = unacked.saturating_sub(1);
                        }
                        if BENIGN_CODES.contains(&code.as_str()) {
                            debug!("benign realtime error: {code}");
                        } else if FATAL_CODES.contains(&code.as_str()) {
                            return ConnEnd::Done(EndReason::Error(fatal_message(&code, &error.message)));
                        } else {
                            // The session is still open and billing: keep it live and
                            // say what happened beside it.
                            let message = redact_secrets(&error.message);
                            warn!("realtime error {code}: {message}");
                            set_notice!(clip(&message));
                        }
                    }
                    ServerEvent::SpeechStarted => {
                        last_activity = Instant::now();
                        user_since = Some(last_activity);
                        user_done = None;
                        spoke = true;
                        replying = false;
                        host.turn_started();
                        told.interrupted();
                        // Barge-in: stop what the listener is hearing and tell the server
                        // how much of it they actually heard.
                        if let Some(item) = current_item.take() {
                            let behind = speaker.lag().as_millis() as u64 * u64::from(p::SAMPLE_RATE) / 1000;
                            let heard = audio_items.get(&item)
                                .map(|a| p::heard_ms(a.start_pushed, speaker.played().saturating_sub(behind), a.samples))
                                .unwrap_or(0);
                            speaker.clear();
                            audible.cut();
                            if response_active { send!(p::response_cancel()); }
                            send!(p::item_truncate(&item, heard));
                            cancelled.insert(item);
                        } else if response_active {
                            send!(p::response_cancel());
                        }
                        set_state!(VaState::Listening);
                    }
                    ServerEvent::SpeechStopped => {
                        last_activity = Instant::now();
                        user_since = None;
                        user_done = Some(last_activity);
                        if cx.calls.len() == 0 { set_state!(VaState::Thinking); }
                    }
                    ServerEvent::InputTranscriptDelta { item_id, delta } => {
                        last_activity = Instant::now();
                        let t = user_text.entry(item_id.clone()).or_default();
                        t.push_str(&delta);
                        ui.emit(VaEvent::Caption { role: "user", item_id, text: t.clone(), done: false });
                    }
                    ServerEvent::InputTranscriptDone { item_id, transcript } => {
                        last_activity = Instant::now();
                        // A new user turn: side-effect proposals start from zero again.
                        cx.proposals = 0;
                        user_text.insert(item_id.clone(), transcript.clone());
                        // (It often comes only after the answer has begun.)
                        if spoke && user_since.is_none() && !transcript.trim().is_empty() {
                            cx.carry.asking(Request { id: item_id.clone(), text: transcript.clone() });
                        }
                        ui.emit(VaEvent::Caption { role: "user", item_id, text: transcript, done: true });
                    }
                    ServerEvent::ResponseCreated => {
                        response_active = true;
                        replying = true;
                        reply_at = Instant::now();
                        user_done = None;
                        // OpenAI began this reply by itself, after the user spoke: it has seen
                        // every result and note it acknowledged, so those need no other reply.
                        if !std::mem::take(&mut reply_asked) {
                            user_since = None;
                            let seen_all = unacked == 0 || acked.is_empty();
                            if cx.calls.len() == 0 && seen_all { need_followup = false; }
                        }
                    }
                    ServerEvent::AudioDelta { item_id, delta } => {
                        reply_at = Instant::now();
                        if cancelled.contains(&item_id) { continue; }
                        // A reply we asked for just as the user began to speak: it is being
                        // cancelled, and not a word of it is to be heard.
                        if user_talks!() {
                            send!(p::item_truncate(&item_id, 0));
                            cancelled.insert(item_id);
                            continue;
                        }
                        if replying {
                            spoke = false;
                            cx.carry.answered();
                        }
                        let Ok(pcm) = audio::base64_to_pcm16(&delta) else { continue };
                        last_activity = Instant::now();
                        let entry = audio_items.entry(item_id.clone()).or_insert_with(|| ItemAudio {
                            start_pushed: speaker.pushed(),
                            samples: 0,
                        });
                        entry.samples += pcm.len() as u64;
                        speaker.push(&pcm);
                        told.voice();
                        current_item = Some(item_id);
                        set_state!(VaState::Speaking);
                    }
                    ServerEvent::AudioDone => {}
                    ServerEvent::OutputTranscriptDelta { item_id, delta } => {
                        reply_at = Instant::now();
                        if cancelled.contains(&item_id) || user_talks!() { continue; }
                        let t = bot_text.entry(item_id.clone()).or_default();
                        t.push_str(&delta);
                        ui.emit(VaEvent::Caption { role: "assistant", item_id, text: t.clone(), done: false });
                    }
                    ServerEvent::OutputTranscriptDone { item_id, transcript } => {
                        if !transcript.is_empty() && !cancelled.contains(&item_id) && !user_talks!() {
                            ui.emit(VaEvent::Caption { role: "assistant", item_id, text: transcript, done: true });
                        }
                    }
                    ServerEvent::FunctionCallDone { call_id, name, .. } if name == super::tools::PAUSE_TOOL => {
                        // Handled here, not by the host: it needs no confirmation (it only
                        // stops things) and no follow-up reply, the goodbye came first.
                        last_activity = Instant::now();
                        spoke = false;
                        cx.carry.acted();
                        pause_at.get_or_insert_with(Instant::now);
                        send_item!(p::function_call_output(&call_id, &super::tools::wrap_data(serde_json::json!({
                            "status": "paused",
                            "note": "Listening pauses as soon as you stop speaking. Do not say anything more."
                        }))));
                    }
                    ServerEvent::FunctionCallDone { call_id, name, arguments } => {
                        last_activity = Instant::now();
                        reply_at = last_activity;
                        need_followup = true;
                        spoke = false;
                        cx.carry.acted();
                        cx.call(call_id, name, arguments);
                        set_state!(VaState::Thinking);
                    }
                    ServerEvent::ResponseDone { response } => {
                        response_active = false;
                        // Without a word or a call: that was the answer, however it ended.
                        if replying && cx.calls.len() == 0 { cx.carry.answered(); }
                        if let Some(u) = &response.usage { cx.carry.usage.add(u); }
                        emit_usage(ui, cx.carry);
                        checkpoint(ui, cx.carry);
                        if let Some((code, why)) = response.failure() {
                            if FATAL_CODES.contains(&code.as_str()) {
                                return ConnEnd::Done(EndReason::Error(fatal_message(&code, &why)));
                            }
                            let why = redact_secrets(&why);
                            warn!("realtime reply failed: {code} {why}");
                            set_notice!(clip(&format!("OpenAI couldn't finish that reply. {why}")));
                        }
                        follow_up!();
                    }
                    ServerEvent::RateLimits | ServerEvent::Other => {}
                }
            },
            Some(done) = cx.tool_rx.recv() => {
                last_activity = Instant::now();
                if let Some((call_id, output)) = cx.settle(done) {
                    replying = false;
                    send_item!(p::function_call_output(&call_id, &output));
                    told.results();
                    follow_up!();
                }
            },
            Some(late) = cx.carry.late_rx.recv() => {
                cx.carry.late_in_flight = cx.carry.late_in_flight.saturating_sub(1);
                let (note, data) = late.note();
                let (data, say) = (data.map(as_data), late.say());
                cx.carry.telling(late);
                replying = false;
                send_item!(p::system_note(&note));
                // Never as a system message: what a tool returns can hold other people's words.
                if let Some(data) = data { send_item!(p::user_text(&data)); }
                if say {
                    last_activity = Instant::now();
                    told.results();
                    reply!();
                }
            },
            chunk = cx.mic.recv() => {
                let Some(chunk) = chunk else {
                    return ConnEnd::Done(EndReason::Error("The microphone stopped working. Check your system's sound settings.".into()));
                };
                let now = Instant::now();
                if speaker.queued() > 0 || state == VaState::Speaking {
                    echo_until = Some(now + speaker.lag() + ECHO_TAIL);
                }
                // Without headphones the assistant's own voice would come back through
                // the mic, so it is not sent while that voice is playing.
                let echo_gate = !cfg.headphones && echo_until.is_some_and(|t| now < t);
                // Once the model has asked to pause, the user has stopped listening to
                // be listened to: no more audio goes out while it finishes its goodbye.
                if pause_at.is_none() && !echo_gate {
                    let level = audio::level_i16(&chunk);
                    in_level = in_level.max(level);
                    // Someone who talks for minutes is not silent, though OpenAI says nothing new.
                    if level >= TALKING && user_since.is_some() {
                        loud_at = now;
                        last_activity = now;
                    }
                    send!(p::audio_append(&audio::pcm16_to_base64(&chunk)));
                }
            },
            _ = ticker.tick() => {
                let now = Instant::now();
                let out_level = speaker.level();
                ui.emit(VaEvent::Level { input: in_level, output: out_level });
                in_level = 0.0;
                let heard = audible.update(speaker.queued() > 0 || out_level > 0.0, speaker.lag(), now);
                if response_active && reply_at.elapsed() >= REPLY_STALE {
                    warn!("a realtime reply never ended; no longer waiting for it");
                    response_active = false;
                    reply_asked = false;
                }
                follow_up!();
                if (state == VaState::Speaking
                    || (state == VaState::Thinking && cx.calls.len() == 0 && !need_followup))
                    && !response_active
                    && !heard
                    && !user_turn!()
                {
                    set_state!(VaState::Listening);
                    if told.silent() { host.reply_spoken(); }
                }
                if let Some(e) = cx.calls.label(now) { ui.emit(e); }
                if last_usage_emit.elapsed() >= Duration::from_secs(1) {
                    last_usage_emit = now;
                    emit_usage(ui, cx.carry);
                }
                if last_checkpoint.elapsed() >= CHECKPOINT_EVERY {
                    last_checkpoint = now;
                    checkpoint(ui, cx.carry);
                }
                let busy = response_active || need_followup || heard || user_turn!()
                    || cx.working(last_activity);
                if state != VaState::Connecting && pause_at.is_none() {
                    let may_speak = quiet_for.may_speak(!busy, now);
                    if let Some(news) = host.news_note(may_speak) {
                        if news.say {
                            last_activity = Instant::now();
                            send_item!(p::system_note(&news.text));
                            if let Some(data) = &news.data { send_item!(p::user_text(&as_data(data))); }
                            reply!();
                            told.results();
                        } else {
                            send_item!(p::system_note(&news.text));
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
                    let quiet = !response_active && cx.calls.len() == 0 && !heard;
                    if quiet || at.elapsed() >= PAUSE_GRACE { hang_up!(ConnEnd::Paused); }
                }
                let spent = ui.over_limit();
                match cx.carry.limit.check(cx.carry.elapsed(), spent.is_some(), !busy, now) {
                    Due::Nothing => {}
                    Due::Warn(secs) => {
                        ui.emit(VaEvent::EndingSoon { secs: Some(secs) });
                        if state != VaState::Connecting { send_item!(p::system_note(ENDING_SOON)); }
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

/// Shows which model runs the session: the one OpenAI names in `session`, else the one asked for.
pub(super) fn emit_model(ui: &Arc<dyn VaSink>, session: &serde_json::Value, asked: &str) {
    let named = session["model"].as_str().filter(|m| super::valid_model(m));
    info!(
        "voice assistant connected: asked for {asked}, OpenAI named {}",
        named.unwrap_or("no model")
    );
    ui.emit(VaEvent::Model {
        model: named.unwrap_or(asked).to_string(),
    });
}

pub(super) fn emit_usage(ui: &Arc<dyn VaSink>, carry: &Carry) {
    let elapsed_secs = carry.elapsed().as_secs();
    ui.emit(VaEvent::Usage {
        elapsed_secs,
        cost_usd: session_cost(&carry.usage, elapsed_secs),
    });
}

pub(super) fn checkpoint(ui: &Arc<dyn VaSink>, carry: &Carry) {
    let elapsed = carry.elapsed().as_secs();
    ui.checkpoint_usage(elapsed, session_cost(&carry.usage, elapsed));
}

pub(super) fn clip(s: &str) -> String {
    s.chars().take(200).collect()
}

pub(super) fn fatal_message(code: &str, message: &str) -> String {
    match code {
        "invalid_api_key" => {
            "OpenAI rejected the API key. Check the account's key in Accounts.".into()
        }
        "insufficient_quota" | "billing_hard_limit_reached" => {
            "Your OpenAI account is out of quota. Check billing on platform.openai.com.".into()
        }
        _ => clip(&redact_secrets(message)),
    }
}
