//! Voice assistant: talk to Kvistcode through OpenAI's Realtime API (`gpt-realtime-…`) or
//! GPT-Live (`gpt-live-…`); the model chosen in Settings decides which.
//!
//! Audio goes to OpenAI and the assistant reads agent information through tools, so
//! the feature is off until the user enables it in Settings and picks the OpenAI API
//! key account that pays for it. The key is read from the OS keychain here in Rust and
//! never reaches the webview (or the browser, on the server).
//!
//! Shared by the desktop app and the server: the host brings the audio devices (this
//! computer's microphone and speakers, or a browser's) and says where events go.

pub mod audio;
pub mod cost;
mod host;
mod live;
pub mod live_protocol;
#[cfg(test)]
mod live_tests;
mod log;
#[cfg(test)]
mod loop_tests;
mod news;
mod prompts;
pub mod protocol;
mod screen;
pub mod session;
mod snapshot;
#[cfg(test)]
mod tests;
mod tools;
mod turns;
mod undo;
mod work;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::{
    accounts, AuthKind, Core, Provider, SideChatEntry, SideChatStatus, VoiceAssistantSettings,
};
use parking_lot::Mutex;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tracing::warn;

use crate::pr_status::PrCache;
pub use audio::{AudioDevices, AudioIo, SpeakerBuffer};
pub use cost::MonthUsage;
pub use log::LogEntry;
pub use screen::ScreenContext;
pub use session::{ActionLog, VaEvent, VaState};
use session::{ApiKey, Control, EndReason, SessionConfig, VaSink};

pub const EVENT: &str = "va-event";
/// Most agents of the window's order that are kept (more than a person has open).
const MAX_REPORTED_AGENTS: usize = 200;
/// Where OpenAI's voice API is (tests point a session elsewhere).
const REALTIME_BASE_URL_ENV: &str = "KVISTCODE_REALTIME_URL";

pub type Emit = Arc<dyn Fn(VaEvent) + Send + Sync>;

#[derive(Default)]
pub struct VoiceAssistant {
    control: Arc<Mutex<Option<UnboundedSender<Control>>>>,
    screen: Arc<Mutex<ScreenContext>>,
    /// What the agents did while a session is live (see `news.rs`).
    news: Arc<Mutex<news::Feed>>,
    /// The live session is paused (its microphone is closed).
    paused: Arc<AtomicBool>,
    /// What the tools remember between sessions (numbers, what can be undone).
    memory: Arc<host::HostMemory>,
    /// The conversation so far; outlives a session.
    log: Arc<Mutex<log::ConversationLog>>,
    /// The live session as the panel should show it now.
    snapshot: Arc<Mutex<snapshot::Snapshot>>,
    /// Where the last session's events go, for what is undone after it ended.
    emit: Mutex<Option<Emit>>,
}

impl VoiceAssistant {
    /// Core says an agent finished, needs the user or failed: remember it for the live
    /// session. Only the kind and the id are kept, never what the agent wrote.
    /// `body` tells apart what one reason can mean; it is not kept.
    pub fn on_attention(
        &self,
        agent_id: &str,
        reason: kvistcode_core::AttentionReason,
        body: &str,
    ) {
        if !self.active() {
            return;
        }
        if let Some(kind) = news::Kind::from_attention(reason, body) {
            self.news
                .lock()
                .record(agent_id, kind, std::time::Instant::now());
        }
    }

    /// A side question the assistant asked an agent has an answer (or failed).
    pub fn on_side_chat(&self, entry: &SideChatEntry) {
        if self.active() && entry.status != SideChatStatus::Running {
            self.news.lock().side_answer(entry);
        }
    }

    /// Takes the single session slot; check and set happen under one lock.
    fn claim(&self, tx: &UnboundedSender<Control>) -> Result<(), String> {
        let mut slot = self.control.lock();
        if slot.is_some() {
            return Err("The voice assistant is already running.".into());
        }
        *slot = Some(tx.clone());
        Ok(())
    }

    fn send(&self, c: Control) {
        if let Some(tx) = self.control.lock().as_ref() {
            let _ = tx.send(c);
        }
    }

    pub fn active(&self) -> bool {
        self.control.lock().is_some()
    }

    /// Ends a running session when the settings no longer allow it: the assistant was
    /// turned off, or its account changed or is gone (it would keep billing a key the
    /// user just took away from it).
    pub fn stop_unless_allowed(&self, enabled: bool, account_changed: bool) {
        if !enabled || account_changed {
            self.send(Control::Stop);
        }
    }

    /// A session is running with its microphone open (not paused).
    pub fn holds_mic(&self) -> bool {
        self.active() && !self.paused.load(Ordering::Relaxed)
    }

    /// The wake phrase was heard: a paused session listens again and is asked `request`.
    /// `false` when no session is running.
    pub fn wake(&self, request: Option<String>) -> bool {
        let slot = self.control.lock();
        let Some(tx) = slot.as_ref() else {
            return false;
        };
        let _ = tx.send(match request {
            Some(text) => Control::Request(text),
            None => Control::Resume,
        });
        true
    }

    pub fn stop(&self) {
        self.send(Control::Stop);
    }

    /// Mute / unmute. Muting is the same state as "pause listening" and "go to sleep": the
    /// connection and the microphone are closed until unmuted.
    pub fn set_muted(&self, muted: bool) {
        self.send(if muted {
            Control::Pause
        } else {
            Control::Resume
        });
    }

    /// What the user typed in the panel: answered like speech. A paused session listens
    /// again. `false` when no session is running (start one with it as the request).
    pub fn say(&self, text: String) -> bool {
        let slot = self.control.lock();
        let (Some(tx), Some(text)) = (slot.as_ref(), clean_text(text, MAX_TYPED_CHARS)) else {
            return false;
        };
        tx.send(Control::Typed(text)).is_ok()
    }

    /// Go on past the maximum session length.
    pub fn extend(&self) {
        self.send(Control::Extend);
    }

    /// The browser that carried the audio went away.
    pub fn lost(&self) {
        self.send(Control::Lost);
    }

    /// The conversation so far, oldest first.
    pub fn log(&self) -> Vec<LogEntry> {
        self.log.lock().entries()
    }

    /// What a window that missed the events needs to show the running session; empty: none.
    pub fn snapshot(&self) -> Vec<VaEvent> {
        self.snapshot.lock().events()
    }

    /// Takes back an action the panel shows; works after the session ended too.
    pub async fn undo(&self, core: &Core, id: &str) -> Result<ActionLog, String> {
        let action = undo::undo(core, &self.memory.undo, Some(id)).await?;
        self.log
            .lock()
            .record(&VaEvent::Action(action.clone()), now_ms());
        let emit = self.emit.lock().clone();
        if let Some(emit) = emit {
            emit(VaEvent::Action(action.clone()));
        }
        Ok(action)
    }

    /// The user's answer to a confirmation card.
    pub fn confirm(&self, id: String, accept: bool) {
        self.send(Control::Confirm { id, accept });
    }

    /// The UI reports what is on screen (view, open agent, highlighted text). When the user
    /// has moved (another screen, agent or project) the model is told quietly, so it needn't
    /// be asked.
    pub fn set_screen(&self, core: &Core, mut screen: ScreenContext) {
        screen.agent_order.truncate(MAX_REPORTED_AGENTS);
        // The folder of the agent in focus; kept while the user is on a screen without one,
        // so coming back to a different project counts as switching.
        let focus = screen
            .agent_id
            .clone()
            .or_else(|| screen.review_agent_id.clone());
        let project = focus.and_then(|id| {
            core.agents()
                .unwrap_or_default()
                .into_iter()
                .find(|a| a.id == id)
                .map(|a| a.project_path)
        });
        let prev = {
            let mut cur = self.screen.lock();
            screen.project = project.or_else(|| cur.project.clone());
            std::mem::replace(&mut *cur, screen.clone())
        };
        if let Some(note) = screen::screen_change_note(&prev, &screen) {
            self.send(Control::Screen(note));
        }
    }

    /// Starts a session with the host's audio `devices`, sending its events to `emit`.
    /// `request`: what the user said after the wake phrase, asked as soon as the session is
    /// up. Must be called on a Tokio runtime; the session runs on it until it ends.
    pub fn start(
        &self,
        core: &Core,
        request: Option<String>,
        emit: Emit,
        devices: Box<dyn AudioDevices>,
        pr: PrCache,
    ) -> Result<(), String> {
        let cfg = build_config(core, core.data_dir(), request)?;
        let (ctl_tx, ctl_rx) = unbounded_channel();
        self.claim(&ctl_tx)?;
        // A new session starts from what the window shows now, not from where the last one
        // ended.
        *self.screen.lock() = ScreenContext::default();
        self.news.lock().clear();
        self.paused.store(false, Ordering::Relaxed);
        *self.snapshot.lock() = Default::default();
        *self.emit.lock() = Some(emit.clone());
        {
            let now = now_ms();
            let mut log = self.log.lock();
            // Nothing to go on with: numbers and "undo that" from back then mean nothing now.
            if log.history(now).is_none() {
                self.memory.clear();
            }
            log.session_began(now);
        }

        let daily_limit = core
            .settings()
            .ok()
            .and_then(|s| daily_limit(&s.voice_assistant));
        let sink: Arc<dyn VaSink> = Arc::new(Sink {
            emit,
            ledger: Mutex::new(cost::SessionLedger::new(core.data_dir())),
            paused: self.paused.clone(),
            log: self.log.clone(),
            snapshot: self.snapshot.clone(),
            data_dir: core.data_dir().to_path_buf(),
            daily_limit,
            over_limit: AtomicBool::new(false),
        });
        let guard = SessionGuard {
            slot: self.control.clone(),
            tx: ctl_tx,
            sink: sink.clone(),
            finished: false,
        };
        let host = Arc::new(host::KvistcodeTools::new(
            pr,
            core.clone(),
            sink.clone(),
            self.screen.clone(),
            self.news.clone(),
            self.memory.clone(),
        ));
        tokio::spawn(async move {
            let end = session::run(cfg, sink.clone(), host, devices, ctl_rx).await;
            // The ledger already holds what earlier `response.done`s reported; this adds
            // the remainder.
            if end.elapsed_secs > 0 {
                sink.checkpoint_usage(
                    end.elapsed_secs,
                    cost::session_cost(&end.usage, end.elapsed_secs),
                );
            }
            let error = matches!(end.reason, EndReason::Error(_));
            if error {
                sink.emit(VaEvent::State {
                    state: VaState::Error,
                    message: Some(end.reason.label()),
                });
            }
            guard.finish(end.reason.label(), error);
        });
        Ok(())
    }

    /// Ends an active session and waits (at most 2 s) for its usage to be recorded. (It writes
    /// down what it knows before it says goodbye to OpenAI, so little is missing if that takes longer.)
    pub async fn shutdown(&self) {
        if !self.active() {
            return;
        }
        self.send(Control::Stop);
        for _ in 0..40 {
            if !self.active() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        warn!("voice assistant did not stop within 2 s of shutdown");
    }
}

/// This month's assistant usage, for Settings and Usage.
pub fn usage(core: &Core) -> MonthUsage {
    cost::read_month(core.data_dir(), &cost::current_month())
}

/// The voices `model` can speak with; without one, those every model has.
pub fn voices(model: Option<&str>) -> Vec<&'static str> {
    voices_for(model.unwrap_or_default()).to_vec()
}

fn voices_for(model: &str) -> &'static [&'static str] {
    if live_protocol::is_live_model(model) {
        live_protocol::VOICES
    } else {
        protocol::VOICES
    }
}

/// Frees the slot, but only if `tx` is the session that holds it.
fn release(slot: &Mutex<Option<UnboundedSender<Control>>>, tx: &UnboundedSender<Control>) {
    let mut slot = slot.lock();
    if slot.as_ref().is_some_and(|t| t.same_channel(tx)) {
        *slot = None;
    }
}

/// Owns the session slot for the lifetime of the session task. If the task panics, the
/// drop frees the slot and tells the UI, so the assistant can't stay "running" forever.
struct SessionGuard {
    slot: Arc<Mutex<Option<UnboundedSender<Control>>>>,
    tx: UnboundedSender<Control>,
    sink: Arc<dyn VaSink>,
    finished: bool,
}

impl SessionGuard {
    /// Frees the slot first, so a start right after `Ended` is accepted.
    fn finish(mut self, reason: String, error: bool) {
        release(&self.slot, &self.tx);
        self.finished = true;
        self.sink.emit(VaEvent::Ended { reason, error });
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        release(&self.slot, &self.tx);
        if !self.finished {
            self.sink.emit(VaEvent::Ended {
                reason: "The voice assistant stopped unexpectedly.".into(),
                error: true,
            });
        }
    }
}

struct Sink {
    emit: Emit,
    ledger: Mutex<cost::SessionLedger>,
    paused: Arc<AtomicBool>,
    log: Arc<Mutex<log::ConversationLog>>,
    snapshot: Arc<Mutex<snapshot::Snapshot>>,
    data_dir: PathBuf,
    /// What voice may cost a day, in US dollars.
    daily_limit: Option<f64>,
    over_limit: AtomicBool,
}

impl VaSink for Sink {
    fn emit(&self, event: VaEvent) {
        match &event {
            VaEvent::State { state, .. } => {
                self.paused
                    .store(*state == VaState::Paused, Ordering::Relaxed);
            }
            VaEvent::Ended { .. } => self.paused.store(false, Ordering::Relaxed),
            _ => {}
        }
        self.log.lock().record(&event, now_ms());
        self.snapshot.lock().record(&event);
        (self.emit)(event);
    }

    fn history(&self) -> Option<String> {
        self.log.lock().history(now_ms())
    }

    fn over_limit(&self) -> Option<String> {
        let limit = self
            .daily_limit
            .filter(|_| self.over_limit.load(Ordering::Relaxed))?;
        Some(limit_reached(limit))
    }

    fn checkpoint_usage(&self, elapsed_secs: u64, cost_usd: f64) {
        if let Err(e) = self.ledger.lock().checkpoint(elapsed_secs, cost_usd) {
            warn!("could not record voice assistant usage: {e}");
        }
        if let Some(limit) = self.daily_limit {
            let over = cost::cost_today(&self.data_dir) >= limit;
            self.over_limit.store(over, Ordering::Relaxed);
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What voice may cost a day, when the user set a limit.
fn daily_limit(s: &VoiceAssistantSettings) -> Option<f64> {
    s.daily_limit_usd.filter(|l| l.is_finite() && *l > 0.0)
}

fn limit_reached(limit: f64) -> String {
    format!(
        "Voice has reached your limit of ${limit:.2} for today. You can change it in Settings \u{2192} Voice."
    )
}

/// The model name goes into a URL; keep it to what model ids look like.
fn valid_model(m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 64
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
}

/// What the user said after the wake phrase, as the first thing to answer.
fn clean_request(request: Option<String>) -> Option<String> {
    clean_text(request?, MAX_TYPED_CHARS)
}

fn clean_text(text: String, max: usize) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(max).collect();
    (!text.is_empty()).then_some(text)
}

/// Typed or said with the wake phrase: room for a pasted error message.
const MAX_TYPED_CHARS: usize = 4000;

/// The address for `model`: OpenAI's, unless a test points it at a fake server (debug
/// builds only, so a release can never be sent elsewhere with the user's key).
fn session_url(model: &str) -> String {
    address(model, api_base)
}

fn address(model: &str, base: impl Fn(&str) -> String) -> String {
    let live = live_protocol::is_live_model(model);
    let base = base(if live {
        live_protocol::LIVE_BASE_URL
    } else {
        protocol::REALTIME_BASE_URL
    });
    if live {
        // GPT-Live takes the model in its first message and refuses query parameters.
        base
    } else {
        protocol::realtime_url(&base, model)
    }
}

fn api_base(openai: &str) -> String {
    if cfg!(debug_assertions) {
        if let Ok(url) = std::env::var(REALTIME_BASE_URL_ENV) {
            if is_local_fake(&url) {
                return url;
            }
        }
    }
    openai.to_string()
}

/// `ws://127.0.0.1:<port>/...` and nothing else: a prefix check would let
/// `ws://127.0.0.1:1@example.com/` through (that host is example.com).
fn is_local_fake(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "ws"
            && u.host_str() == Some("127.0.0.1")
            && u.port().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

fn build_config(
    core: &Core,
    data_dir: &Path,
    request: Option<String>,
) -> Result<SessionConfig, String> {
    let all = core.settings().map_err(|e| format!("{e:#}"))?;
    let language = kvistcode_core::guidance::language_note(&all.default_language);
    let wake_phrase = crate::voice::wake::ready_phrase(&all, data_dir);
    let s = all.voice_assistant;
    if !s.enabled {
        return Err("The voice assistant is off. Turn it on in Settings → Voice.".into());
    }
    if let Some(limit) = daily_limit(&s).filter(|l| cost::cost_today(data_dir) >= *l) {
        return Err(limit_reached(limit));
    }
    let account_id = s
        .account_id
        .ok_or("Pick the OpenAI API key account to use in Settings → Voice.".to_string())?;
    let account = core.account(&account_id).map_err(|_| {
        "The selected OpenAI account no longer exists. Pick another in Settings.".to_string()
    })?;
    if account.provider != Provider::Codex || account.auth_kind != AuthKind::ApiKey {
        return Err("The voice assistant needs an OpenAI API key account.".into());
    }
    let key = accounts::get_api_key(&account.id)
        .filter(|k| !k.trim().is_empty())
        .ok_or(
            "That account's API key isn't in the keychain. Re-enter it in Accounts.".to_string(),
        )?;
    let model = if valid_model(&s.model) {
        s.model
    } else {
        cost::DEFAULT_MODEL.into()
    };
    let voice = if voices_for(&model).contains(&s.voice.as_str()) {
        s.voice
    } else {
        "marin".into()
    };
    let setup = prompts::Setup {
        auto_confirm: s.auto_confirm,
        wake_phrase: wake_phrase.as_deref(),
        language: &language,
        style: &s.speaking_style,
        notes: &s.notes,
        speak_up: s.speak_up,
    };
    let live = live_protocol::is_live_model(&model);
    Ok(SessionConfig {
        url: session_url(&model),
        api_key: ApiKey(key.trim().to_string()),
        voice,
        instructions: if live {
            prompts::live_instructions(&model, &setup)
        } else {
            prompts::instructions(&setup)
        },
        live_backend: live.then(|| prompts::backend_instructions(&setup)),
        model,
        tools: tools::tool_schemas(s.auto_confirm),
        max_secs: u64::from(s.max_session_mins.clamp(1, 60)) * 60,
        silence_secs: u64::from(s.silence_timeout_secs.clamp(10, 600)),
        reconnect_delay: Duration::from_millis(1200),
        headphones: s.headphones,
        auto_confirm: s.auto_confirm,
        confirm_ttl: session::CONFIRM_TTL,
        first_request: clean_request(request),
    })
}

#[cfg(test)]
mod slot_tests {
    use super::*;

    #[test]
    fn only_one_session_holds_the_slot_and_it_can_be_retaken() {
        let va = VoiceAssistant::default();
        let (a, _ra) = unbounded_channel();
        let (b, _rb) = unbounded_channel();
        va.claim(&a).unwrap();
        assert!(va.claim(&b).is_err());
        // A stale holder can't free a newer session's slot.
        release(&va.control, &b);
        assert!(va.active());
        release(&va.control, &a);
        assert!(!va.active());
        va.claim(&b).unwrap();
    }
}
