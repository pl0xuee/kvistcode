//! Chunk J: voice. Dictation and Talk to Kvistcode, with the microphone and speakers of the
//! browser (getUserMedia over HTTPS) instead of the server's.
//!
//! Dictation: the browser records, turns the audio into 16 kHz mono and sends it in pieces
//! (`voice_audio`); `voice_stop` transcribes it with the desktop app's local speech model
//! ([`SpeechEngine`]). Nothing leaves this machine.
//!
//! Talk to Kvistcode: the server runs the desktop app's Realtime session (its tools,
//! confirmations, mute, timers and cost) and relays the audio. The browser polls `va_audio`
//! about ten times a second with what its microphone heard (24 kHz PCM16) and gets back what
//! to play. The OpenAI key never leaves the server. The session's events reach the desktop web
//! app as `va-event` window events.
//!
//! Wake phrase: the browser sends what its microphone hears (`va_wake_audio`) and the server
//! listens for the phrase with the desktop app's detector.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use base64::Engine;
use kvistcode_core::{voice as core_voice, AttentionReason, Core, KvistcodeEvent, SideChatEntry};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tracing::info;

use crate::invoke::{args, not_served, to_json, Answer, Call, DeviceLevel::Phone, Served, UNIT};
use crate::pr_status::PrCache;
use crate::voice::assistant::audio::{f32_to_i16, pcm16_to_base64, CHUNK_SAMPLES};
use crate::voice::assistant::protocol::SAMPLE_RATE;
use crate::voice::assistant::{
    self, AudioDevices, AudioIo, Emit, ScreenContext, SpeakerBuffer, VaEvent, VoiceAssistant,
};
use crate::voice::dictation::{pcm16_le_to_f32, Recordings, SpeechEngine, Transcript};
use crate::voice::wake::{self, Desired, Detector, Ear, WakeState, WakeStatus};
use crate::{ApiError, Published, PublishedKind, Remote};

/// A browser that stopped polling for this long has gone away: its session ends.
const POLL_TIMEOUT: Duration = Duration::from_secs(15);
/// The same while the session is paused: browsers may let a hidden page's timers run only
/// once a minute, and nothing is heard or paid for meanwhile.
const PAUSED_POLL_TIMEOUT: Duration = Duration::from_secs(180);
/// Assistant audio kept for a browser that fell behind; older audio is dropped.
const MAX_QUEUED_OUT: usize = SAMPLE_RATE as usize * 5;
/// Browsers listening for the wake phrase at once.
const MAX_WAKE_LISTENERS: usize = 4;
/// A wake listener that sent nothing for this long has gone away.
const WAKE_LISTENER_IDLE: Duration = Duration::from_secs(30);

// ---- the server's voice state ----------------------------------------------------

/// One server's dictations, assistant session and wake listeners.
struct ServerVoice {
    engine: Arc<SpeechEngine>,
    recordings: Recordings,
    va: VoiceAssistant,
    /// The browser relaying the current assistant session's audio.
    link: Mutex<Option<Arc<BrowserLink>>>,
    pr: PrCache,
    wake: WakeListeners,
}

/// Per server (a process may run several in tests), dropped with it.
static SERVERS: Mutex<Vec<(Weak<Remote>, Arc<ServerVoice>)>> = Mutex::new(Vec::new());

fn state(remote: &Arc<Remote>) -> Arc<ServerVoice> {
    let mut all = SERVERS.lock();
    all.retain(|(r, _)| r.strong_count() > 0);
    if let Some((_, v)) = all
        .iter()
        .find(|(r, _)| std::ptr::eq(r.as_ptr(), Arc::as_ptr(remote)))
    {
        return v.clone();
    }
    let v = Arc::new(ServerVoice {
        engine: SpeechEngine::shared(remote.core().data_dir()),
        recordings: Recordings::default(),
        va: VoiceAssistant::default(),
        link: Mutex::new(None),
        pr: PrCache::default(),
        wake: WakeListeners::default(),
    });
    all.push((Arc::downgrade(remote), v.clone()));
    v
}

/// An error for the browser, with anything that looks like a secret taken out.
fn fail(msg: impl std::fmt::Display) -> ApiError {
    ApiError(
        StatusCode::BAD_REQUEST,
        kvistcode_core::redact::redact_secrets(&msg.to_string()).into_owned(),
    )
}

/// Recording and listening are for the headless server's browsers; the desktop app uses its
/// own microphone (and its own assistant).
fn needs_server(remote: &Remote) -> Result<(), ApiError> {
    if remote.headless.load(Ordering::SeqCst) {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::CONFLICT,
            "Use the voice controls in the Kvistcode app on this computer.".into(),
        ))
    }
}

/// Sends a desktop window event (`listen(event)` in api.ts) to the desktop web apps.
fn window_event(remote: &Remote, event: &str, payload: impl Serialize) {
    let json = json!({ "type": "window_event", "event": event, "payload": payload }).to_string();
    let json = kvistcode_core::redact::redact_secrets(&json).into_owned();
    let _ = remote.events.send(Arc::new(Published {
        agent_id: None,
        kind: PublishedKind::DesktopOnly,
        json,
        desktop_json: None,
        full_json: None,
        files_json: None,
    }));
}

fn decode_pcm(b64: &str) -> Result<Vec<u8>, ApiError> {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| fail("The audio isn't base64."))
}

// ---- Talk to Kvistcode: the browser's microphone and speakers ----------------------

/// The browser side of an assistant session: its microphone audio in, the assistant's voice
/// out.
struct BrowserLink {
    /// The id the browser polls with; another window taking over gets a new one.
    session: Mutex<String>,
    last_poll: Mutex<Instant>,
    io: Mutex<LinkIo>,
}

#[derive(Default)]
struct LinkIo {
    /// Set while the session has the devices open (not while muted or asleep).
    mic: Option<UnboundedSender<Vec<i16>>>,
    pending: Vec<i16>,
    /// Played assistant audio the browser hasn't fetched yet.
    out: VecDeque<i16>,
    /// The browser must drop what it hasn't played yet (the user talked over it).
    flush: bool,
    /// What the session plays into, to tell it how far behind the browser is.
    speaker: Option<Arc<SpeakerBuffer>>,
    /// The last numbered request and its answer, sent again when the browser asks again.
    answered: Option<(u64, Value)>,
}

fn new_session_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

impl BrowserLink {
    fn new() -> Self {
        BrowserLink {
            session: Mutex::new(new_session_id()),
            last_poll: Mutex::new(Instant::now()),
            io: Mutex::default(),
        }
    }

    fn idle(&self) -> Duration {
        self.last_poll.lock().elapsed()
    }

    /// Another window (or this one after a reload) carries the audio from now on: the old
    /// one's polls no longer match. Returns the new id.
    fn hand_over(&self) -> String {
        let id = new_session_id();
        let mut io = self.io.lock();
        *self.session.lock() = id.clone();
        *self.last_poll.lock() = Instant::now();
        io.answered = None;
        io.pending.clear();
        io.flush = false;
        id
    }
}

impl LinkIo {
    /// Microphone audio from the browser, passed to the session in 40 ms chunks.
    fn hear(&mut self, samples: &[i16]) {
        let Some(tx) = self.mic.clone() else {
            return;
        };
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= CHUNK_SAMPLES {
            let chunk: Vec<i16> = self.pending.drain(..CHUNK_SAMPLES).collect();
            if tx.send(chunk).is_err() {
                self.mic = None;
                self.pending.clear();
                return;
            }
        }
    }
}

/// [`AudioDevices`] backed by a browser: opening hands the link a fresh microphone channel
/// and starts a clock that plays the assistant's audio at real time into the link's queue,
/// so the session's barge-in and "is it still talking" logic work as with speakers.
struct BrowserAudio {
    link: Arc<BrowserLink>,
}

struct LinkGuard {
    link: Arc<BrowserLink>,
    stop: Arc<AtomicBool>,
}

impl Drop for LinkGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut io = self.link.io.lock();
        io.mic = None;
        io.speaker = None;
        io.pending.clear();
        io.out.clear();
        io.flush = true;
    }
}

impl AudioDevices for BrowserAudio {
    fn open(&mut self) -> Result<AudioIo, String> {
        let (tx, rx) = unbounded_channel();
        let speaker = SpeakerBuffer::new();
        {
            let mut io = self.link.io.lock();
            io.mic = Some(tx);
            io.speaker = Some(speaker.clone());
            io.pending.clear();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (link, clock_speaker, clock_stop) = (self.link.clone(), speaker.clone(), stop.clone());
        std::thread::Builder::new()
            .name("kvistcode-va-relay".into())
            .spawn(move || play_clock(&link, &clock_speaker, &clock_stop))
            .map_err(|e| format!("Couldn't start the audio relay: {e}"))?;
        Ok(AudioIo {
            mic: rx,
            speaker,
            _guard: Box::new(LinkGuard {
                link: self.link.clone(),
                stop,
            }),
        })
    }
}

/// Takes the assistant's audio out of `speaker` at real time, as a sound card would, and
/// queues it for the browser.
fn play_clock(link: &BrowserLink, speaker: &SpeakerBuffer, stop: &AtomicBool) {
    let start = Instant::now();
    let mut taken: u64 = 0;
    let mut clears = speaker.clears();
    let mut buf: Vec<f32> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        let due = (start.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE)) as u64;
        buf.resize((due - taken) as usize, 0.0);
        taken = due;
        let before = speaker.played();
        speaker.pull(&mut buf);
        let played = (speaker.played() - before) as usize;
        let cleared = speaker.clears() != clears;
        clears = speaker.clears();
        let mut io = link.io.lock();
        if cleared {
            io.out.clear();
            io.flush = true;
        }
        io.out.extend(f32_to_i16(&buf[..played]));
        let extra = io.out.len().saturating_sub(MAX_QUEUED_OUT);
        io.out.drain(..extra);
    }
}

/// What the assistant needs to know about an `attention` event on the stream.
fn attention(json: &str) -> Option<(String, AttentionReason, String)> {
    if !json.contains("\"attention\"") {
        return None;
    }
    match serde_json::from_str::<KvistcodeEvent>(json).ok()? {
        KvistcodeEvent::Attention {
            agent_id,
            reason,
            body,
            ..
        } => Some((agent_id, reason, body)),
        _ => None,
    }
}

/// The entry of a side question's update on the stream.
fn side_chat(json: &str) -> Option<SideChatEntry> {
    if !json.contains("\"side_chat_updated\"") {
        return None;
    }
    match serde_json::from_str::<KvistcodeEvent>(json).ok()? {
        KvistcodeEvent::SideChatUpdated { entry } => Some(entry),
        _ => None,
    }
}

/// A hash of account `id`'s API key: what the session started with, without keeping the key.
fn key_fingerprint(id: &str) -> Option<Vec<u8>> {
    kvistcode_core::accounts::get_api_key(id).map(|k| Sha256::digest(k.trim().as_bytes()).to_vec())
}

/// Whether an event on the stream took the session's key away: its account was removed, or
/// its key replaced (which ends in an `account_updated`; the key is only read then).
fn key_revoked(json: &str, account: &str, key: Option<&[u8]>) -> bool {
    if !json.contains("\"account_") {
        return false;
    }
    let Ok(event) = serde_json::from_str::<Value>(json) else {
        return false;
    };
    match event["type"].as_str() {
        Some("account_removed") => event["accountId"] == account,
        Some("account_updated") => {
            event["account"]["id"] == account && key_fingerprint(account).as_deref() != key
        }
        _ => false,
    }
}

/// Whether a browser that last polled `idle` ago has gone away. `since_pause`: how long ago
/// the session was last paused, if it ever was.
fn browser_gone(idle: Duration, holds_mic: bool, since_pause: Option<Duration>) -> bool {
    if holds_mic {
        idle > POLL_TIMEOUT && since_pause.is_none_or(|t| t > POLL_TIMEOUT)
    } else {
        idle > PAUSED_POLL_TIMEOUT
    }
}

/// Follows a session while it runs: ends it when its browser goes away, the assistant is
/// turned off (or its account changed) in settings, or its account is removed or gets another
/// key, and passes agents' news to it.
fn watch(
    remote: &Arc<Remote>,
    v: Arc<ServerVoice>,
    link: Arc<BrowserLink>,
    account: Option<String>,
    key: Option<Vec<u8>>,
) {
    let mut events = remote.events.subscribe();
    let remote = Arc::downgrade(remote);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut events_open = true;
        // A browser that polled slowly while paused gets the full time to wake up.
        let mut paused_at: Option<Instant> = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let current = v.link.lock().as_ref().is_some_and(|l| Arc::ptr_eq(l, &link));
                    if !current {
                        return;
                    }
                    if !v.va.active() {
                        let mut slot = v.link.lock();
                        if slot.as_ref().is_some_and(|l| Arc::ptr_eq(l, &link)) {
                            *slot = None;
                        }
                        return;
                    }
                    let Some(remote) = remote.upgrade() else {
                        v.va.stop();
                        continue;
                    };
                    let holds_mic = v.va.holds_mic();
                    if !holds_mic {
                        paused_at = Some(Instant::now());
                    }
                    if browser_gone(link.idle(), holds_mic, paused_at.map(|t| t.elapsed())) {
                        info!("voice assistant: the browser went away");
                        v.va.lost();
                    }
                    if let Ok(s) = remote.core().settings() {
                        let gone = account
                            .as_deref()
                            .is_some_and(|id| remote.core().account(id).is_err());
                        v.va.stop_unless_allowed(
                            s.voice_assistant.enabled,
                            s.voice_assistant.account_id != account || gone,
                        );
                    }
                }
                msg = events.recv(), if events_open => match msg {
                    Ok(p) if p.kind == PublishedKind::Other => {
                        if let Some((agent_id, reason, body)) = attention(&p.json) {
                            v.va.on_attention(&agent_id, reason, &body);
                        } else if let Some(entry) = side_chat(&p.json) {
                            v.va.on_side_chat(&entry);
                        } else if account
                            .as_deref()
                            .is_some_and(|id| key_revoked(&p.json, id, key.as_deref()))
                        {
                            info!("voice assistant: its account was removed or got another key");
                            v.va.stop();
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => events_open = false,
                }
            }
        }
    });
}

async fn va_start(call: &Call<'_>, v: &Arc<ServerVoice>, request: Option<String>) -> Answer {
    needs_server(call.remote)?;
    let core = call.core();
    let account = core.settings()?.voice_assistant.account_id;
    let key = account.as_deref().and_then(key_fingerprint);
    let link = Arc::new(BrowserLink::new());
    let remote = Arc::downgrade(call.remote);
    let voice = Arc::downgrade(v);
    let had_mic = AtomicBool::new(false);
    let emit: Emit = Arc::new(move |event| {
        let Some(r) = remote.upgrade() else {
            return;
        };
        let may_change = matches!(event, VaEvent::State { .. } | VaEvent::Ended { .. });
        window_event(&r, assistant::EVENT, event);
        // The wake phrase takes turns with the session: tell the browsers as soon as that
        // changes, or they learn it from a slow poll (or, hidden, not at all).
        if may_change {
            if let Some(v) = voice.upgrade() {
                let has_mic = v.va.holds_mic();
                if had_mic.swap(has_mic, Ordering::SeqCst) != has_mic {
                    publish_wake_status(&r, &v);
                }
            }
        }
    });
    let devices = Box::new(BrowserAudio { link: link.clone() });
    v.va.start(&core, request, emit, devices, v.pr.clone())
        .map_err(fail)?;
    *v.link.lock() = Some(link.clone());
    watch(call.remote, v.clone(), link.clone(), account, key);
    let session = link.session.lock().clone();
    Ok(json!({ "session": session }))
}

/// This browser window takes the running session's audio over from the one that had it (or
/// from itself before a reload). `session` is null when none is running.
fn va_attach(call: &Call<'_>, v: &ServerVoice) -> Answer {
    needs_server(call.remote)?;
    let link = v.link.lock().clone().filter(|_| v.va.active());
    let Some(link) = link else {
        return Ok(json!({ "session": null }));
    };
    Ok(json!({ "session": link.hand_over(), "paused": !v.va.holds_mic() }))
}

#[derive(Deserialize)]
struct VaAudioArgs {
    session: String,
    /// 24 kHz mono PCM16, little-endian, base64.
    #[serde(default)]
    pcm: Option<String>,
    /// Counts up with every new request. One whose answer never came is sent again with the
    /// same number (and audio): it is heard once and gets the same answer.
    #[serde(default)]
    seq: Option<u64>,
    /// How much of the assistant's voice the browser has yet to play.
    #[serde(default, rename = "lagMs")]
    lag_ms: u64,
}

/// One poll of the relay: what the browser heard in, what to play out.
fn va_audio(v: &ServerVoice, a: VaAudioArgs) -> Answer {
    // The link outlives its session by up to a second: the browser must close the microphone now.
    let link = v.link.lock().clone().filter(|_| v.va.active());
    let Some(link) = link else {
        return Ok(json!({ "active": false }));
    };
    if *link.session.lock() != a.session {
        // Still running, but another window has it.
        return Ok(json!({ "active": false, "moved": true }));
    }
    let mut io = link.io.lock();
    // Handed over meanwhile: the answer must not be kept as the new window's.
    if *link.session.lock() != a.session {
        return Ok(json!({ "active": false, "moved": true }));
    }
    *link.last_poll.lock() = Instant::now();
    if let (Some(seq), Some((last, answer))) = (a.seq, &io.answered) {
        if seq <= *last {
            return Ok(answer.clone());
        }
    }
    if let Some(pcm) = a.pcm {
        let bytes = decode_pcm(&pcm)?;
        let samples: Vec<i16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        io.hear(&samples);
    }
    let out: Vec<i16> = io.out.drain(..).collect();
    if let Some(speaker) = &io.speaker {
        let sent_now = out.len() as u64 * 1000 / u64::from(SAMPLE_RATE);
        speaker.set_lag(Duration::from_millis(a.lag_ms.saturating_add(sent_now)));
    }
    let answer = json!({
        "active": true,
        "mic": io.mic.is_some(),
        "flush": std::mem::take(&mut io.flush),
        "pcm": pcm16_to_base64(&out),
    });
    if let Some(seq) = a.seq {
        io.answered = Some((seq, answer.clone()));
    }
    Ok(answer)
}

// ---- the wake phrase -----------------------------------------------------------------

#[derive(Default)]
struct WakeListeners {
    /// The speech model set up for the current settings (one for every browser).
    ear: Mutex<Option<(wake::Config, Ear)>>,
    listeners: Mutex<HashMap<String, Listener>>,
    /// Set while a task lets the model go once no browser listens ([`start_wake_reaper`]).
    reaper: AtomicBool,
}

struct Listener {
    detector: Detector,
    phrase: String,
    last: Instant,
}

impl WakeListeners {
    /// Feeds 16 kHz audio from browser `listener`; `Some(request)` when the phrase was heard.
    fn feed(
        &self,
        engine: &SpeechEngine,
        cfg: &wake::Config,
        listener: &str,
        samples: &[f32],
    ) -> Result<Option<Option<String>>, String> {
        let mut listeners = self.listeners.lock();
        listeners.retain(|_, l| l.last.elapsed() < WAKE_LISTENER_IDLE);
        if !listeners.contains_key(listener) && listeners.len() >= MAX_WAKE_LISTENERS {
            return Err("Too many browsers are listening for the wake phrase.".into());
        }
        let l = listeners
            .entry(listener.to_string())
            .or_insert_with(|| Listener {
                detector: Detector::new(core_voice::WHISPER_SAMPLE_RATE, &cfg.phrase),
                phrase: cfg.phrase.clone(),
                last: Instant::now(),
            });
        if l.phrase != cfg.phrase {
            l.detector = Detector::new(core_voice::WHISPER_SAMPLE_RATE, &cfg.phrase);
            l.phrase = cfg.phrase.clone();
        }
        l.last = Instant::now();
        let heard = if let Some(fake) = engine.fake_backend() {
            let spec = core_voice::require_model(cfg.model).map_err(|e| e.to_string())?;
            let language = cfg.language.clone();
            l.detector.feed(samples, &mut |audio| {
                fake.transcribe(engine.data_dir(), spec, audio, Some(&language))
                    .unwrap_or_default()
            })
        } else {
            let mut ear = self.ear.lock();
            if ear.as_ref().is_none_or(|(c, _)| c != cfg) {
                *ear = None;
                let ctx = wake::load_model(engine.data_dir(), cfg.model)?;
                *ear = Some((cfg.clone(), Ear::new(&ctx, cfg)?));
            }
            let Some((_, ear)) = ear.as_mut() else {
                return Ok(None);
            };
            l.detector.feed(samples, &mut |audio| ear.hear(audio))
        };
        Ok(heard.map(|h| h.request))
    }

    /// The model may be gone (deleted) or another one picked.
    fn unload(&self) {
        *self.ear.lock() = None;
    }

    /// Forgets the browsers that sent nothing for `idle` and, once none is left, lets the
    /// speech model go (it may be a large dictation model). `true` when none is left. Skipped
    /// while a browser's audio is being heard.
    fn reap(&self, idle: Duration) -> bool {
        let Some(mut listeners) = self.listeners.try_lock() else {
            return false;
        };
        listeners.retain(|_, l| l.last.elapsed() < idle);
        if listeners.is_empty() {
            *self.ear.lock() = None;
        }
        listeners.is_empty()
    }

    /// Browser `listener` stopped listening (its page went away): its place is free at once.
    fn remove(&self, listener: &str) {
        self.listeners.lock().remove(listener);
    }
}

/// Lets the wake phrase's speech model go once no browser has listened for a while; ends
/// then (the next browser's audio starts it again).
fn start_wake_reaper(v: &Arc<ServerVoice>) {
    if v.wake.reaper.swap(true, Ordering::SeqCst) {
        return;
    }
    let v = Arc::downgrade(v);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(WAKE_LISTENER_IDLE).await;
            let Some(v) = v.upgrade() else {
                return;
            };
            if v.wake.reap(WAKE_LISTENER_IDLE) {
                v.wake.reaper.store(false, Ordering::SeqCst);
                return;
            }
        }
    });
}

/// What the wake phrase listener should be doing, as far as the server can tell. The
/// browser adds its own microphone's state (opening, refused).
fn wake_status(core: &Core, v: &ServerVoice) -> Result<WakeStatus, ApiError> {
    let settings = core.settings()?;
    let phrase = wake::tidy(&settings.voice_assistant.wake_phrase);
    Ok(match wake::desired(&settings, v.engine.data_dir()) {
        Desired::Off => WakeStatus {
            phrase,
            ..Default::default()
        },
        Desired::NeedsModel => WakeStatus {
            state: WakeState::NeedsModel,
            phrase,
            model: Some(wake::PREFERRED_MODEL.into()),
            message: None,
        },
        Desired::Listen(cfg) => {
            let busy = if v.va.holds_mic() {
                Some("Paused while the assistant is listening.")
            } else if v.recordings.is_recording() {
                Some("Paused while you dictate.")
            } else {
                None
            };
            WakeStatus {
                state: if busy.is_some() {
                    WakeState::Waiting
                } else {
                    WakeState::Listening
                },
                phrase: cfg.phrase,
                model: Some(cfg.model.into()),
                message: busy.map(Into::into),
            }
        }
    })
}

fn publish_wake_status(remote: &Remote, v: &ServerVoice) {
    if let Ok(status) = wake_status(&remote.core(), v) {
        window_event(remote, wake::STATUS_EVENT, status);
    }
}

#[derive(Deserialize)]
struct WakeAudioArgs {
    listener: String,
    /// 16 kHz mono PCM16, little-endian, base64.
    #[serde(default)]
    pcm: String,
    /// The browser stopped listening (its page is going away).
    #[serde(default)]
    stop: bool,
}

async fn wake_audio(call: &Call<'_>, v: &Arc<ServerVoice>, a: WakeAudioArgs) -> Answer {
    needs_server(call.remote)?;
    if a.stop {
        let fed = v.clone();
        tokio::task::spawn_blocking(move || fed.wake.remove(&a.listener))
            .await
            .map_err(fail)?;
        return Ok(json!({ "listening": false, "heard": false }));
    }
    let settings = call.core().settings()?;
    let Desired::Listen(cfg) = wake::desired(&settings, v.engine.data_dir()) else {
        // Turned off while a browser still sends: no one listens, the model can go.
        v.wake.reap(Duration::ZERO);
        return Ok(json!({ "listening": false, "heard": false }));
    };
    if v.va.holds_mic() {
        return Ok(json!({ "listening": false, "heard": false }));
    }
    let samples = pcm16_le_to_f32(&decode_pcm(&a.pcm)?);
    let fed = v.clone();
    let heard = tokio::task::spawn_blocking(move || {
        fed.wake.feed(&fed.engine, &cfg, &a.listener, &samples)
    })
    .await
    .map_err(fail)?
    .map_err(fail)?;
    start_wake_reaper(v);
    let Some(request) = heard else {
        return Ok(json!({ "listening": true, "heard": false }));
    };
    // What was said is never logged.
    info!("wake phrase heard (browser)");
    // A paused session wakes here; otherwise the window starts one (it shows what goes on).
    let woke = v.va.wake(request.clone());
    Ok(json!({ "listening": true, "heard": true, "woke": woke, "request": request }))
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
/// `voice_audio`, `va_attach`, `va_audio` and `va_wake_audio` exist only here: they carry the
/// browser's microphone audio (and the assistant's voice back).
pub(crate) const SERVED: Served = &[
    ("voice_status", Phone),
    ("voice_download_model", Phone),
    ("voice_cancel_download", Phone),
    ("voice_delete_model", Phone),
    ("voice_start", Phone),
    ("voice_audio", Phone),
    ("voice_stop", Phone),
    ("voice_cancel", Phone),
    ("va_start", Phone),
    ("va_attach", Phone),
    ("va_audio", Phone),
    ("va_stop", Phone),
    ("va_set_muted", Phone),
    ("va_confirm", Phone),
    ("va_say", Phone),
    ("va_extend", Phone),
    ("va_undo", Phone),
    ("va_log", Phone),
    ("va_snapshot", Phone),
    ("va_set_screen", Phone),
    ("va_active", Phone),
    ("va_usage", Phone),
    ("va_voices", Phone),
    ("va_wake_status", Phone),
    ("va_wake_audio", Phone),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

#[derive(Deserialize)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
struct RecordingArgs {
    #[serde(default)]
    id: Option<String>,
    /// The rest of the recording: 16 kHz mono PCM16, little-endian, base64.
    #[serde(default)]
    pcm: Option<String>,
}

#[derive(Deserialize)]
struct AudioArgs {
    id: String,
    /// 16 kHz mono PCM16, little-endian, base64.
    pcm: String,
}

#[derive(Deserialize)]
struct StartArgs {
    #[serde(default)]
    request: Option<String>,
}

#[derive(Deserialize)]
struct MutedArgs {
    muted: bool,
}

#[derive(Deserialize)]
struct ConfirmArgs {
    id: String,
    accept: bool,
}

#[derive(Deserialize)]
struct SayArgs {
    text: String,
}

#[derive(Deserialize)]
struct VoicesArgs {
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
struct ScreenArgs {
    screen: ScreenContext,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let v = state(call.remote);
    let core = call.core();
    match command {
        "voice_status" => to_json(v.engine.status(&core)?),
        "voice_download_model" => {
            let IdArgs { id } = args(a)?;
            let remote = Arc::downgrade(call.remote);
            let voice = v.clone();
            // Runs to the end on its own, so a browser that goes away meanwhile (a reload, a
            // proxy's timeout) doesn't cut it short: the final event is still sent.
            let done = tokio::spawn(async move {
                let events = remote.clone();
                let done = voice
                    .engine
                    .download(&id, move |event| {
                        if let Some(r) = events.upgrade() {
                            window_event(&r, "voice-download", event);
                        }
                    })
                    .await;
                if done.is_ok() {
                    // The wake phrase may have been waiting for this model.
                    if let Some(r) = remote.upgrade() {
                        publish_wake_status(&r, &voice);
                    }
                }
                done
            })
            .await
            .map_err(fail)?;
            done.map_err(fail)?;
            Ok(UNIT)
        }
        "voice_cancel_download" => {
            v.engine.cancel_download();
            Ok(UNIT)
        }
        "voice_delete_model" => {
            let IdArgs { id } = args(a)?;
            v.engine.delete(&id).map_err(fail)?;
            v.wake.unload();
            publish_wake_status(call.remote, &v);
            Ok(UNIT)
        }
        "voice_start" => {
            needs_server(call.remote)?;
            if v.engine.is_transcribing() {
                return Err(fail("Still transcribing the previous recording"));
            }
            let id = v.recordings.start().map_err(fail)?;
            Ok(json!({ "id": id }))
        }
        "voice_audio" => {
            let AudioArgs { id, pcm } = args(a)?;
            let samples = pcm16_le_to_f32(&decode_pcm(&pcm)?);
            if !v.recordings.append(&id, &samples) {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "That recording has ended.".into(),
                ));
            }
            Ok(UNIT)
        }
        "voice_stop" => {
            let RecordingArgs { id, pcm } = args(a)?;
            let voice_settings = core.settings()?.voice;
            let Some(id) = id else {
                return to_json(Transcript::empty());
            };
            if let Some(pcm) = pcm {
                v.recordings
                    .append(&id, &pcm16_le_to_f32(&decode_pcm(&pcm)?));
            }
            let Some(audio) = v.recordings.take(&id) else {
                return to_json(Transcript::empty());
            };
            let transcript = v
                .engine
                .transcribe(&voice_settings, audio, core_voice::WHISPER_SAMPLE_RATE)
                .await
                .map_err(fail)?;
            to_json(transcript)
        }
        "voice_cancel" => {
            let RecordingArgs { id, .. } = args(a)?;
            if let Some(id) = id {
                v.recordings.take(&id);
            }
            Ok(UNIT)
        }
        "va_start" => {
            let StartArgs { request } = args(a)?;
            va_start(call, &v, request).await
        }
        "va_attach" => va_attach(call, &v),
        "va_audio" => va_audio(&v, args(a)?),
        "va_stop" => {
            v.va.stop();
            Ok(UNIT)
        }
        "va_set_muted" => {
            let MutedArgs { muted } = args(a)?;
            v.va.set_muted(muted);
            Ok(UNIT)
        }
        "va_confirm" => {
            let ConfirmArgs { id, accept } = args(a)?;
            v.va.confirm(id, accept);
            Ok(UNIT)
        }
        "va_set_screen" => {
            let ScreenArgs { screen } = args(a)?;
            v.va.set_screen(&core, screen);
            Ok(UNIT)
        }
        "va_say" => {
            let SayArgs { text } = args(a)?;
            to_json(v.va.say(text))
        }
        "va_extend" => {
            v.va.extend();
            Ok(UNIT)
        }
        "va_undo" => {
            let IdArgs { id } = args(a)?;
            to_json(v.va.undo(&core, &id).await.map_err(fail)?)
        }
        "va_log" => to_json(v.va.log()),
        "va_snapshot" => to_json(v.va.snapshot()),
        "va_active" => to_json(v.va.active()),
        "va_usage" => to_json(assistant::usage(&core)),
        "va_voices" => {
            let VoicesArgs { model } = args(a)?;
            to_json(assistant::voices(model.as_deref()))
        }
        "va_wake_status" => to_json(wake_status(&core, &v)?),
        "va_wake_audio" => wake_audio(call, &v, args(a)?).await,
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
/// (Voice events are window events, sent by the commands above.)
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use base64::Engine;
    use futures_util::{SinkExt, StreamExt};
    use kvistcode_core::{
        voice as core_voice, AuthKind, Core, CreateAccountRequest, KvistcodeEvent, Provider,
    };
    use serde_json::{json, Value};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::Message;

    use super::state;
    use crate::invoke_tests::Running;
    use crate::voice::dictation::FakeSpeech;
    use crate::DeviceLevel;

    /// A model file of the right size: enough for "downloaded" (the fake never reads it).
    fn install_model(core: &Core, id: &str) {
        let spec = core_voice::require_model(id).unwrap();
        let path = core_voice::model_path(core.data_dir(), spec);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path)
            .unwrap()
            .set_len(spec.size_bytes)
            .unwrap();
    }

    fn pcm(samples: &[f32]) -> String {
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn tone(rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| amp * (i as f32 * 0.07).sin())
            .collect()
    }

    async fn server() -> (Running, String) {
        let s = Running::start().await;
        s.remote.set_headless(true);
        let phone = s.device(DeviceLevel::Phone);
        (s, phone)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dictation_from_a_browser_is_transcribed_by_the_servers_model() {
        let (s, phone) = server().await;
        state(&s.remote)
            .engine
            .set_backend(std::sync::Arc::new(FakeSpeech(
                "hello from the browser".into(),
            )));
        let model = s.core.settings().unwrap().voice.model;

        let (code, status) = s.invoke("voice_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{status}");
        assert_eq!(status["ready"], false);

        install_model(&s.core, &model);
        let (_, status) = s.invoke("voice_status", &phone, json!({})).await;
        assert_eq!(status["ready"], true);
        assert_eq!(status["model"], model.as_str());

        let (code, started) = s.invoke("voice_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        let id = started["id"].as_str().unwrap().to_string();
        let audio = tone(16_000, 1.0, 0.3);
        for piece in audio.chunks(4_000) {
            let (code, body) = s
                .invoke(
                    "voice_audio",
                    &phone,
                    json!({ "id": id, "pcm": pcm(piece) }),
                )
                .await;
            assert_eq!(code, 200, "{body}");
        }
        let (code, said) = s.invoke("voice_stop", &phone, json!({ "id": id })).await;
        assert_eq!(code, 200, "{said}");
        assert_eq!(
            said,
            json!({ "text": "hello from the browser", "autoSend": false })
        );

        // The recording is gone; too short a recording is no text.
        let (code, _) = s
            .invoke(
                "voice_audio",
                &phone,
                json!({ "id": id, "pcm": pcm(&audio[..10]) }),
            )
            .await;
        assert_eq!(code, 404);
        let (_, started) = s.invoke("voice_start", &phone, json!({})).await;
        let id = started["id"].as_str().unwrap();
        let (_, said) = s
            .invoke(
                "voice_stop",
                &phone,
                json!({ "id": id, "pcm": pcm(&audio[..800]) }),
            )
            .await;
        assert_eq!(said["text"], "");
        // Cancelled recordings are dropped; stopping one that isn't there is no text.
        let (_, started) = s.invoke("voice_start", &phone, json!({})).await;
        let id = started["id"].as_str().unwrap();
        let (code, _) = s.invoke("voice_cancel", &phone, json!({ "id": id })).await;
        assert_eq!(code, 200);
        let (_, said) = s.invoke("voice_stop", &phone, json!({ "id": id })).await;
        assert_eq!(said["text"], "");
        let (_, started) = s.invoke("voice_start", &phone, json!({})).await;
        let id = started["id"].as_str().unwrap();
        let (code, _) = s
            .invoke(
                "voice_audio",
                &phone,
                json!({ "id": id, "pcm": "not base64!" }),
            )
            .await;
        assert_eq!(code, 400);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_links_get_no_voice_and_the_desktop_app_keeps_its_microphone() {
        let s = Running::start().await;
        let share = s.share();
        for command in ["voice_status", "voice_start", "va_start", "va_wake_status"] {
            let (code, _) = s.invoke(command, &share, json!({})).await;
            assert_eq!(code, 403, "{command}");
        }
        // Not the headless server: the desktop app records with its own microphone (its phone
        // server has no `/api/invoke` at all).
        s.remote.set_headless(false);
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s.invoke("voice_start", &phone, json!({})).await;
        assert_eq!(code, 404, "{body}");
        let (code, _) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 404);
        s.remote.set_headless(true);
        let (code, voices) = s.invoke("va_voices", &phone, json!({})).await;
        assert_eq!(code, 200);
        assert!(voices.as_array().is_some_and(|v| !v.is_empty()));
        let live = json!({ "model": "gpt-live-1.2" });
        let (_, more) = s.invoke("va_voices", &phone, live).await;
        assert!(more.as_array().unwrap().len() > voices.as_array().unwrap().len());
        let (code, usage) = s.invoke("va_usage", &phone, json!({})).await;
        assert_eq!(code, 200, "{usage}");
        let (_, active) = s.invoke("va_active", &phone, json!({})).await;
        assert_eq!(active, false);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_wake_phrase_is_heard_from_a_browser() {
        let (s, phone) = server().await;
        let phrase = s.core.settings().unwrap().voice_assistant.wake_phrase;
        state(&s.remote)
            .engine
            .set_backend(std::sync::Arc::new(FakeSpeech(format!(
                "{phrase}, what is running?"
            ))));
        let (_, status) = s.invoke("va_wake_status", &phone, json!({})).await;
        assert_eq!(status["state"], "off");
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.wake_word = true;
            })
            .unwrap();
        let (_, status) = s.invoke("va_wake_status", &phone, json!({})).await;
        assert_eq!(status["state"], "needsModel");
        install_model(&s.core, &s.core.settings().unwrap().voice.model);
        let (code, status) = s.invoke("va_wake_status", &phone, json!({})).await;
        assert_eq!(code, 200, "{status}");
        assert_eq!(status["state"], "listening");

        // Syllables, then a pause, as a browser sends them (a quarter second at a time).
        let mut audio = vec![0.0; 8_000];
        while audio.len() < 8_000 + 24_000 {
            audio.extend(tone(16_000, 0.24, 0.3));
            audio.extend(vec![0.0; 960]);
        }
        audio.extend(vec![0.0; 16_000 * 2]);
        let mut heard = Value::Null;
        for piece in audio.chunks(4_000) {
            let (code, body) = s
                .invoke(
                    "va_wake_audio",
                    &phone,
                    json!({ "listener": "tab-1", "pcm": pcm(piece) }),
                )
                .await;
            assert_eq!(code, 200, "{body}");
            assert_eq!(body["listening"], true);
            if body["heard"] == true {
                heard = body;
                break;
            }
        }
        assert_eq!(heard["request"], "what is running?", "{heard}");
        // No session to wake: the window starts one.
        assert_eq!(heard["woke"], false);
        s.stop().await;
    }

    /// Feeds a quarter second of silence from browser `listener`.
    async fn wake_feed(s: &Running, token: &str, listener: &str) -> (u16, Value) {
        s.invoke(
            "va_wake_audio",
            token,
            json!({ "listener": listener, "pcm": pcm(&[0.0; 4_000]) }),
        )
        .await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_that_leaves_frees_its_wake_listener_and_the_model_goes_when_none_listen() {
        let (s, phone) = server().await;
        let v = state(&s.remote);
        v.engine
            .set_backend(std::sync::Arc::new(FakeSpeech(String::new())));
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.wake_word = true;
            })
            .unwrap();
        install_model(&s.core, &s.core.settings().unwrap().voice.model);
        for tab in 0..super::MAX_WAKE_LISTENERS {
            let (code, body) = wake_feed(&s, &phone, &format!("tab-{tab}")).await;
            assert_eq!(code, 200, "{body}");
        }
        let (code, body) = wake_feed(&s, &phone, "reloaded").await;
        assert_eq!(code, 400, "{body}");
        assert!(body.to_string().contains("Too many browsers"), "{body}");
        // The page of tab-0 goes away (reload, close): its place is free at once.
        let (code, _) = s
            .invoke(
                "va_wake_audio",
                &phone,
                json!({ "listener": "tab-0", "stop": true }),
            )
            .await;
        assert_eq!(code, 200);
        let (code, body) = wake_feed(&s, &phone, "reloaded").await;
        assert_eq!(code, 200, "{body}");

        // Listeners that went quiet are forgotten; once none is left the model goes too.
        assert!(!v.wake.reap(Duration::from_secs(30)));
        assert_eq!(v.wake.listeners.lock().len(), super::MAX_WAKE_LISTENERS);
        assert!(v.wake.reap(Duration::ZERO));
        assert!(v.wake.listeners.lock().is_empty());
        assert!(v.wake.ear.lock().is_none());

        // Turned off while a browser still sends: nothing is kept for it.
        wake_feed(&s, &phone, "tab-1").await;
        assert_eq!(v.wake.listeners.lock().len(), 1);
        s.core
            .update_settings(|st| st.voice_assistant.wake_word = false)
            .unwrap();
        let (code, body) = wake_feed(&s, &phone, "tab-1").await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["listening"], false);
        assert!(v.wake.listeners.lock().is_empty());
        s.stop().await;
    }

    /// Tests that point the assistant at a fake OpenAI (a process-wide setting) take turns.
    static REALTIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn eventually_inactive(s: &Running, token: &str) -> bool {
        for _ in 0..100 {
            let (_, active) = s.invoke("va_active", token, json!({})).await;
            if active == false {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn removing_its_account_or_replacing_the_key_ends_a_running_assistant() {
        let _realtime = REALTIME.lock().await;
        // A fake OpenAI that takes the connection and never answers: the session stays up.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "KVISTCODE_REALTIME_URL",
            format!("ws://{}/v1/realtime", listener.local_addr().unwrap()),
        );
        let held = tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                open.push(stream);
            }
        });
        let (s, phone) = server().await;
        // CI has no Codex CLI to hand the key to; the keychain copy is what the assistant reads.
        kvistcode_core::accounts::skip_codex_login_for_tests();
        let account = s
            .core
            .create_account(CreateAccountRequest {
                provider: Provider::Codex,
                name: "OpenAI".into(),
                color: "#4FC3F7".into(),
                auth_kind: AuthKind::ApiKey,
                api_key: Some("sk-voice-first-key".into()),
                local: None,
            })
            .await
            .unwrap();
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.account_id = Some(account.id.clone());
            })
            .unwrap();

        let (code, started) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        // Renaming the account changes nothing. (The test core sends no events: the app's
        // dispatcher would pass them on like this.)
        let renamed = s
            .core
            .update_account(&account.id, "Renamed", "#4FC3F7")
            .unwrap();
        s.remote
            .publish(&KvistcodeEvent::AccountUpdated { account: renamed });
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let (_, active) = s.invoke("va_active", &phone, json!({})).await;
        assert_eq!(active, true);
        // Another key (update_account_key stores it, then reports the account updated).
        kvistcode_core::accounts::set_api_key(&account.id, "sk-voice-second-key").unwrap();
        let rekeyed = s
            .core
            .update_account(&account.id, "Renamed", "#4FC3F7")
            .unwrap();
        s.remote
            .publish(&KvistcodeEvent::AccountUpdated { account: rekeyed });
        assert!(eventually_inactive(&s, &phone).await, "a new key ends it");

        let (code, started) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        s.core.delete_account(&account.id).unwrap();
        assert!(eventually_inactive(&s, &phone).await, "removing it ends it");
        held.abort();
        s.stop().await;
    }

    type Ws = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

    async fn next_of(ws: &mut Ws, kind: &str) -> Value {
        loop {
            match ws.next().await.expect("client closed").expect("ws error") {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    if v["type"] == kind {
                        return v;
                    }
                }
                Message::Close(_) => panic!("closed before {kind}"),
                _ => {}
            }
        }
    }

    /// GPT-Live, picked in Settings, with Kvistcode's real tools behind it.
    #[tokio::test(flavor = "multi_thread")]
    async fn gpt_live_reads_and_controls_kvistcode() {
        let _realtime = REALTIME.lock().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "KVISTCODE_REALTIME_URL",
            format!("ws://{}/v1/live/sessions", listener.local_addr().unwrap()),
        );
        let fake = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let start = next_of(&mut ws, "session.start").await.to_string();
            assert!(start.contains("gpt-live-1.2") && start.contains("meridian"));
            assert!(!start.contains("sk-voice-live-key"));
            let started = json!({ "type": "session.started", "session": { "id": "s" } });
            ws.send(Message::text(started.to_string())).await.unwrap();
            let calls = [
                ("c1", "list_agents", "{}"),
                ("c2", "open", r#"{"view":"usage"}"#),
                (
                    "c3",
                    "set_speaking_style",
                    r#"{"style":"Slowly, in short sentences"}"#,
                ),
            ];
            for (call_id, name, arguments) in calls {
                let call = json!({ "type": "response.event", "delegation_id": "d",
                    "event": { "type": "response.output_item.done", "item": {
                        "type": "function_call", "id": "fc", "call_id": call_id,
                        "name": name, "arguments": arguments } } });
                ws.send(Message::text(call.to_string())).await.unwrap();
            }
            let mut answers = std::collections::HashMap::new();
            while answers.len() < 3 {
                let v = next_of(&mut ws, "response.item.create").await;
                let text = |k: &str| v["item"][k].as_str().unwrap().to_string();
                answers.insert(text("call_id"), text("output"));
            }
            next_of(&mut ws, "response.create").await;
            answers
        });

        let (s, phone) = server().await;
        kvistcode_core::accounts::skip_codex_login_for_tests();
        let account = s
            .core
            .create_account(CreateAccountRequest {
                provider: Provider::Codex,
                name: "OpenAI".into(),
                color: "#4FC3F7".into(),
                auth_kind: AuthKind::ApiKey,
                api_key: Some("sk-voice-live-key".into()),
                local: None,
            })
            .await
            .unwrap();
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.account_id = Some(account.id.clone());
                st.voice_assistant.model = "gpt-live-1.2".into();
                st.voice_assistant.voice = "meridian".into();
            })
            .unwrap();
        let (code, started) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        let answers = tokio::time::timeout(Duration::from_secs(20), fake)
            .await
            .expect("both calls were answered")
            .unwrap();
        assert!(answers["c1"].contains("agents"), "{answers:?}");
        assert!(!answers["c2"].contains("error"), "{answers:?}");
        // How it was asked to talk is kept for the next session.
        assert!(answers["c3"].contains("saved"), "{answers:?}");
        let saved = s.core.settings().unwrap().voice_assistant;
        assert_eq!(saved.speaking_style, "Slowly, in short sentences");
        assert_eq!(
            (saved.model.as_str(), saved.voice.as_str()),
            ("gpt-live-1.2", "meridian")
        );
        let (code, _) = s.invoke("va_stop", &phone, json!({})).await;
        assert_eq!(code, 200);
        assert!(eventually_inactive(&s, &phone).await);
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn talk_to_kvistcode_relays_the_browsers_audio_and_keeps_the_key() {
        let _realtime = REALTIME.lock().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "KVISTCODE_REALTIME_URL",
            format!("ws://{}/v1/realtime", listener.local_addr().unwrap()),
        );
        let fake = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut auth = String::new();
            let mut ws =
                tokio_tungstenite::accept_hdr_async(stream, |req: &Request, resp: Response| {
                    auth = req.headers()["authorization"].to_str().unwrap().to_string();
                    Ok(resp)
                })
                .await
                .unwrap();
            assert_eq!(auth, "Bearer sk-voice-test-key");
            next_of(&mut ws, "session.update").await;
            let created = json!({ "type": "session.created", "session": { "id": "s" } });
            ws.send(Message::text(created.to_string())).await.unwrap();
            // What the browser's microphone heard reaches OpenAI.
            next_of(&mut ws, "input_audio_buffer.append").await;
            let voice = super::pcm16_to_base64(&super::f32_to_i16(&tone(24_000, 0.5, 0.3)));
            for event in [
                json!({ "type": "response.created" }),
                json!({ "type": "response.output_audio.delta", "response_id": "r",
                        "item_id": "i", "output_index": 0, "content_index": 0, "delta": voice }),
            ] {
                ws.send(Message::text(event.to_string())).await.unwrap();
            }
            while let Some(Ok(m)) = ws.next().await {
                if matches!(m, Message::Close(_)) {
                    break;
                }
            }
        });

        let (s, phone) = server().await;
        // CI has no Codex CLI to hand the key to; the keychain copy is what the assistant reads.
        kvistcode_core::accounts::skip_codex_login_for_tests();
        let account = s
            .core
            .create_account(CreateAccountRequest {
                provider: Provider::Codex,
                name: "OpenAI".into(),
                color: "#4FC3F7".into(),
                auth_kind: AuthKind::ApiKey,
                api_key: Some("sk-voice-test-key".into()),
                local: None,
            })
            .await
            .unwrap();
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.account_id = Some(account.id.clone());
            })
            .unwrap();
        let mut events = s.remote.events.subscribe();

        let (code, started) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        let session = started["session"].as_str().unwrap().to_string();
        let (_, active) = s.invoke("va_active", &phone, json!({})).await;
        assert_eq!(active, true);

        let mic = pcm(&tone(24_000, 0.1, 0.2));
        let mut played = 0;
        for _ in 0..100 {
            let (code, got) = s
                .invoke(
                    "va_audio",
                    &phone,
                    json!({ "session": session, "pcm": mic }),
                )
                .await;
            assert_eq!(code, 200, "{got}");
            assert_eq!(got["active"], true);
            let out = base64::engine::general_purpose::STANDARD
                .decode(got["pcm"].as_str().unwrap())
                .unwrap();
            played += out.len() / 2;
            if played >= 6_000 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            played >= 6_000,
            "the assistant's voice reached the browser ({played})"
        );

        // Muted: the microphone is let go until unmuted.
        s.invoke("va_set_muted", &phone, json!({ "muted": true }))
            .await;
        let mut mic_open = true;
        for _ in 0..50 {
            let (_, got) = s
                .invoke("va_audio", &phone, json!({ "session": session }))
                .await;
            mic_open = got["mic"] == true;
            if !mic_open {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!mic_open);

        // A screen report and a confirmation answer are taken like the desktop's.
        let (code, _) = s
            .invoke(
                "va_set_screen",
                &phone,
                json!({ "screen": { "view": "mission" } }),
            )
            .await;
        assert_eq!(code, 200);
        let (code, _) = s
            .invoke("va_confirm", &phone, json!({ "id": "c1", "accept": false }))
            .await;
        assert_eq!(code, 200);

        s.invoke("va_stop", &phone, json!({})).await;
        let mut active = true;
        for _ in 0..50 {
            let (_, got) = s
                .invoke("va_audio", &phone, json!({ "session": session }))
                .await;
            active = got["active"] == true;
            if !active {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!active, "the session ended");

        let mut sent = Vec::new();
        while let Ok(p) = events.try_recv() {
            sent.push(p.json.clone());
        }
        assert!(
            sent.iter()
                .any(|j| j.contains("\"window_event\"") && j.contains("\"va-event\"")),
            "the session's events reach the web app"
        );
        assert!(sent.iter().all(|j| !j.contains("sk-voice-test-key")));
        fake.abort();
        s.stop().await;
    }

    #[test]
    fn a_paused_browser_may_poll_slowly_and_gets_time_to_wake() {
        let secs = Duration::from_secs;
        assert!(!super::browser_gone(secs(14), true, None));
        assert!(super::browser_gone(secs(16), true, None));
        // Paused in a hidden tab: timers once a minute.
        assert!(!super::browser_gone(secs(120), false, Some(secs(0))));
        assert!(super::browser_gone(secs(181), false, Some(secs(0))));
        // Just woken: the last poll is old, the browser is about to be told.
        assert!(!super::browser_gone(secs(60), true, Some(secs(2))));
        assert!(super::browser_gone(secs(60), true, Some(secs(16))));
    }

    /// The wake status states sent to the browsers since the last look.
    fn wake_states(
        events: &mut tokio::sync::broadcast::Receiver<std::sync::Arc<crate::Published>>,
    ) -> Vec<String> {
        let mut states = Vec::new();
        while let Ok(p) = events.try_recv() {
            let v: Value = serde_json::from_str(&p.json).unwrap();
            if v["event"] == "va-wake-status" {
                states.push(v["payload"]["state"].as_str().unwrap().to_string());
            }
        }
        states
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_answer_is_sent_again_and_another_window_can_take_over() {
        let _realtime = REALTIME.lock().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "KVISTCODE_REALTIME_URL",
            format!("ws://{}/v1/realtime", listener.local_addr().unwrap()),
        );
        let heard = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = heard.clone();
        let fake = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                next_of(&mut ws, "session.update").await;
                let created = json!({ "type": "session.created", "session": { "id": "s" } });
                ws.send(Message::text(created.to_string())).await.unwrap();
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(t) = m else { continue };
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    if v["type"] == "input_audio_buffer.append" {
                        let audio = base64::engine::general_purpose::STANDARD
                            .decode(v["audio"].as_str().unwrap())
                            .unwrap();
                        count.fetch_add(audio.len() / 2, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }
        });
        let (s, phone) = server().await;
        kvistcode_core::accounts::skip_codex_login_for_tests();
        let account = s
            .core
            .create_account(CreateAccountRequest {
                provider: Provider::Codex,
                name: "OpenAI".into(),
                color: "#4FC3F7".into(),
                auth_kind: AuthKind::ApiKey,
                api_key: Some("sk-voice-relay-key".into()),
                local: None,
            })
            .await
            .unwrap();
        s.core
            .update_settings(|st| {
                st.voice_assistant.enabled = true;
                st.voice_assistant.wake_word = true;
                st.voice_assistant.account_id = Some(account.id.clone());
            })
            .unwrap();
        install_model(&s.core, &s.core.settings().unwrap().voice.model);
        let (_, none) = s.invoke("va_attach", &phone, json!({})).await;
        assert_eq!(none["session"], Value::Null);

        let mut events = s.remote.events.subscribe();
        let (code, started) = s.invoke("va_start", &phone, json!({})).await;
        assert_eq!(code, 200, "{started}");
        let mut session = started["session"].as_str().unwrap().to_string();
        let v = state(&s.remote);
        let link = v.link.lock().clone().unwrap();
        for _ in 0..100 {
            let (_, got) = s
                .invoke("va_audio", &phone, json!({ "session": session }))
                .await;
            if got["mic"] == true && !wake_states(&mut events).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let speaker = link.io.lock().speaker.clone().expect("devices are open");

        // The answer to number 1 is lost: asked again, it is the same, and what the
        // microphone heard counts once.
        link.io.lock().out.extend([1000i16; 2400]);
        let ask = json!({ "session": session, "seq": 1, "lagMs": 300, "pcm": pcm(&[0.1; 2_400]) });
        let (code, first) = s.invoke("va_audio", &phone, ask.clone()).await;
        assert_eq!(code, 200, "{first}");
        assert!(first["pcm"].as_str().unwrap().len() >= 6400);
        // What the browser still has to play, with what it was just given.
        assert!(speaker.lag() >= Duration::from_millis(400));
        let (_, again) = s.invoke("va_audio", &phone, ask).await;
        assert_eq!(again, first);
        let (_, next) = s
            .invoke("va_audio", &phone, json!({ "session": session, "seq": 2 }))
            .await;
        assert_ne!(next["pcm"], first["pcm"]);
        for _ in 0..100 {
            if heard.load(std::sync::atomic::Ordering::SeqCst) >= 1_920 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        // 100 ms make two whole 40 ms chunks.
        assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 1_920);

        // Another window takes the audio; the first is told, and can't take it back by polling.
        let (code, taken) = s.invoke("va_attach", &phone, json!({})).await;
        assert_eq!(code, 200, "{taken}");
        assert_eq!(taken["paused"], false);
        let (_, old) = s
            .invoke("va_audio", &phone, json!({ "session": session, "seq": 3 }))
            .await;
        assert_eq!(old, json!({ "active": false, "moved": true }));
        session = taken["session"].as_str().unwrap().to_string();
        let (_, got) = s
            .invoke("va_audio", &phone, json!({ "session": session, "seq": 1 }))
            .await;
        assert_eq!(got["active"], true);
        // And is shown what the session is doing.
        let (_, now) = s.invoke("va_snapshot", &phone, json!({})).await;
        let kinds = |v: &Value| -> Vec<String> {
            let events = v.as_array().unwrap();
            events
                .iter()
                .map(|e| e["type"].as_str().unwrap_or_default().to_string())
                .collect()
        };
        assert!(kinds(&now).contains(&"state".to_string()), "{now}");
        assert!(kinds(&now).contains(&"model".to_string()), "{now}");

        // The wake phrase and the session take turns, and the browsers hear of it at once.
        wake_states(&mut events);
        for (muted, expected) in [(true, "listening"), (false, "waiting")] {
            s.invoke("va_set_muted", &phone, json!({ "muted": muted }))
                .await;
            let mut states = Vec::new();
            for _ in 0..100 {
                states.extend(wake_states(&mut events));
                if !states.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(states, [expected], "muted: {muted}");
        }
        s.invoke("va_stop", &phone, json!({})).await;
        assert!(eventually_inactive(&s, &phone).await);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(wake_states(&mut events), ["listening"]);
        let (_, over) = s
            .invoke("va_audio", &phone, json!({ "session": session, "seq": 2 }))
            .await;
        assert_eq!(over["active"], false);
        let (_, now) = s.invoke("va_snapshot", &phone, json!({})).await;
        assert_eq!(now, json!([]));
        fake.abort();
        s.stop().await;
    }
}
