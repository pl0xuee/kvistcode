//! Per-agent timeline + status bookkeeping. Protocol drivers (ACP, Codex) translate
//! wire messages into calls on `AgentCtx`, which persists items, emits UI events and
//! raises attention.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::jsonrpc::Peer;
use crate::manager::WeakCore;
use crate::model::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    Message,
    Thought,
}

/// Why the adapter process is going away, so its exit isn't reported as a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitIntent {
    None,
    Stop,
    Shutdown,
}

/// The start was abandoned because the agent was stopped, cancelled or deleted
/// (or Kvistcode is quitting). Never reported as an error.
#[derive(Debug)]
pub struct StartCancelled;

impl std::fmt::Display for StartCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the agent was stopped before it finished starting")
    }
}

impl std::error::Error for StartCancelled {}

/// A start being prepared (`AgentCtx::begin_prepare`), over when dropped.
pub struct Preparing(Arc<AgentCtx>);

impl Drop for Preparing {
    fn drop(&mut self) {
        let mut st = self.0.st.lock();
        st.preparing = false;
        st.cancelled_preparing = false;
    }
}

/// What the user asked for: text plus optional images.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// The turn this prompt belongs to. Stop/cancel invalidate it, so a prompt
    /// still waiting for its process is never sent afterwards.
    pub token: u64,
}

/// How long a message sent into the running turn waits for the agent's answer
/// (process-wide; tests shorten it).
static STEER_TIMEOUT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(30_000);

pub(crate) fn steer_timeout() -> Duration {
    Duration::from_millis(STEER_TIMEOUT_MS.load(std::sync::atomic::Ordering::Relaxed))
}

pub(crate) fn set_steer_timeout(timeout: Duration) {
    STEER_TIMEOUT_MS.store(
        timeout.as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// What became of a message sent into the running turn (steering).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steer {
    /// The agent got it in its current turn and keeps working.
    Injected,
    /// No turn was running by the time it arrived: send it as a normal prompt.
    NotRunning,
    /// This agent can't take messages mid-turn.
    Unsupported,
}

#[derive(Debug, Clone)]
pub enum TurnOutcome {
    Completed,
    /// Ended normally but with a caveat worth showing (e.g. max tokens).
    CompletedWithNote(String),
    Cancelled,
    Refused,
    Failed(String),
}

const FLUSH_EVERY: Duration = Duration::from_millis(400);
/// Streamed reply text is saved less often: each save rewrites the whole text so far.
const STREAM_FLUSH_EVERY: Duration = Duration::from_millis(1000);
/// Full re-sends of a tool call that keeps changing are limited to this rate.
const TOOL_EMIT_EVERY: Duration = Duration::from_millis(100);
const MAX_OUTPUT: usize = 64 * 1024;
/// Title of a tool call that hasn't said what it does (yet). Clients show their own
/// wording for it (from the kind or input), never this text.
pub const TOOL_PLACEHOLDER: &str = "Working…";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LenField {
    Text,
    Output,
}

/// A message sent into the running turn, from `begin_steer` until the agent shows it
/// read it or the turn ends.
struct SteerSlot {
    key: u64,
    prompt: Prompt,
    /// Its timeline item, once the agent took the message (`record_steered`).
    item: Option<String>,
    /// `Pending` until the agent shows it read it (or it went back to the queue).
    state: SteerState,
    /// A tool call finished after it was sent: the agent's next output follows reading it.
    boundary: bool,
    /// The agent produced output after it was sent.
    answered: bool,
    /// The turn ended before the message was taken (`record_steered`): whether it was
    /// stopped (`Some(true)`) or ended by itself. Applied once it is.
    late: Option<bool>,
}

/// The one-line preview of a message in a notice.
fn excerpt(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(120).collect();
    if out.len() < line.len() || text.trim().lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

/// A queued message as stored in the database (so the queue survives restarts).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StoredPrompt {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

struct CtxState {
    seq: i64,
    /// Items created or touched while this app instance has been running.
    items: HashMap<String, TimelineItem>,
    /// Item currently receiving streamed text without a provider item id.
    stream: Option<(String, StreamKind)>,
    /// Provider-side ids (tool call ids, Codex item ids, permission ids) → our item ids.
    ext: HashMap<String, String>,
    dirty: HashSet<String>,
    last_flush: Instant,
    /// Tool calls changed since their last full `ItemUpserted` (throttled).
    unsent: HashSet<String>,
    /// A timed send of `unsent` is scheduled.
    unsent_timer: bool,
    last_emit: HashMap<String, Instant>,
    turn_active: bool,
    /// Identifies the current turn; bumped whenever a turn is submitted, ends or
    /// is abandoned. A prompt runs only while its token equals this.
    turn_epoch: u64,
    /// `turn_epoch` when the current `exit_intent` was set: a turn started after that (a
    /// message sent while a stop waits for the old process) isn't the one being stopped.
    exit_epoch: u64,
    /// The driver has actually started the current turn (`begin_turn`).
    turn_begun: bool,
    /// The user asked to cancel the current turn.
    cancel_requested: bool,
    queue: VecDeque<(String, Prompt)>,
    /// The timeline item of the most recent user message (its checkpoint is taken
    /// as its turn begins).
    last_user_item: Option<String>,
    /// The running turn's prompt and the timeline `seq` right after its user message:
    /// while `seq` is unchanged the agent has produced nothing for it.
    turn_prompt: Option<(Prompt, i64)>,
    /// The next prompt to be recorded is Kvistcode's own "continue" after a usage limit, and
    /// whether the running turn's prompt was.
    next_automatic: bool,
    turn_automatic: bool,
    /// False between our own automatic compaction and usage next being seen below the line.
    compact_armed: bool,
    /// The running turn is our own automatic `/compact` (never requeued as if typed).
    turn_compacting: bool,
    /// The queue doesn't advance until the user acts (after cancel/stop/failure).
    queue_paused: bool,
    /// When the current turn started, and the agent's cost/tokens at that point.
    turn_started_at: i64,
    /// Tree of the checkpoint taken as this turn began (None: no checkpoint). The
    /// turn summary lists the files that differ from it.
    turn_tree: Option<String>,
    turn_cost_start: f64,
    turn_tokens_start: i64,
    /// Pictures the agent put in its replies this turn (a runaway agent mustn't fill the
    /// disk and every screen with them): how many, and fingerprints to skip repeats.
    turn_pictures: usize,
    turn_picture_ids: HashSet<u64>,
    /// "Send now" interrupted the turn: when it ends, run the head of the queue.
    advance_on_cancel: bool,
    pending_permissions: HashSet<String>,
    /// Requests whose answer is being written to the agent right now.
    answering: HashSet<String>,
    /// Context to prepend to the next prompt (used when a session could not be resumed).
    preamble: Option<String>,
    /// Generation whose `session/load` history replay is in progress, if any.
    replaying: Option<u64>,
    /// UTF-16 length of each streamed field, so deltas carry offsets without
    /// rescanning the text.
    lens: HashMap<(String, LenField), usize>,
    /// Which adapter process is current; exits from older ones are ignored.
    generation: u64,
    /// The generation whose handshake completed and was handed out as the agent's
    /// live process (a process that died before that never got a prompt).
    up_generation: u64,
    /// When that process came up (ms); background tasks started before it died with the old one.
    up_at: i64,
    exit_intent: ExitIntent,
    /// The current process is still in its handshake (start errors are reported
    /// by the starter, not by the exit handler).
    starting: bool,
    /// A start is being prepared: its process doesn't exist yet.
    preparing: bool,
    /// Stop/cancel arrived while the start was being prepared.
    cancelled_preparing: bool,
    /// The process of this generation is mid-handshake; killing it aborts the start.
    start_peer: Option<(u64, Arc<Peer>)>,
    /// Stop/cancel arrived while this generation was starting: don't keep it.
    cancelled_start: Option<u64>,
    /// Cost bookkeeping: providers report a running total per process.
    cost_gen: u64,
    cost_base: f64,
    cost_last: f64,
    /// Token bookkeeping for runtimes that report a running total per thread (Codex):
    /// what earlier counts added up to, and the last total seen (None: none yet).
    tokens_base: i64,
    tokens_last: Option<i64>,
    /// Messages sent into the running turn that the agent hasn't shown it read yet.
    steers: Vec<SteerSlot>,
    next_steer_key: u64,
}

/// See `AgentCtx::begin_answer`. Dropped without the request resolved (the write
/// failed): it is cancellable again, and cancelled now if its turn is over.
pub struct AnswerGuard<'a> {
    ctx: &'a AgentCtx,
    request_id: String,
}

impl Drop for AnswerGuard<'_> {
    fn drop(&mut self) {
        let over = {
            let mut st = self.ctx.st.lock();
            st.answering.remove(&self.request_id) && !st.turn_active
        };
        if over {
            self.ctx.cancel_pending(&self.request_id);
        }
    }
}

pub struct AgentCtx {
    pub agent_id: String,
    core: WeakCore,
    st: Mutex<CtxState>,
    /// Serializes ending a turn early, so a second caller (e.g. Stop racing the
    /// exit handler) returns only after the first has fully settled the agent.
    settle: Mutex<()>,
    /// Orders a process's event handling against retiring/replacing it (see
    /// `with_current_generation`). Always taken before `st`, never the other way.
    gate: Mutex<()>,
    /// Makes "read the queue, store it, show it" one step (see `publish_queue`). Taken
    /// before `st` and the agents lock, and nothing else is taken while holding it.
    publish: Mutex<()>,
}

impl AgentCtx {
    pub(crate) fn new(core: WeakCore, agent_id: String, seq: i64) -> AgentCtx {
        AgentCtx {
            agent_id,
            core,
            st: Mutex::new(CtxState {
                seq,
                items: HashMap::new(),
                stream: None,
                ext: HashMap::new(),
                dirty: HashSet::new(),
                last_flush: Instant::now(),
                unsent: HashSet::new(),
                unsent_timer: false,
                last_emit: HashMap::new(),
                turn_active: false,
                turn_epoch: 0,
                exit_epoch: 0,
                turn_begun: false,
                cancel_requested: false,
                queue: VecDeque::new(),
                last_user_item: None,
                turn_prompt: None,
                next_automatic: false,
                turn_automatic: false,
                compact_armed: true,
                turn_compacting: false,
                queue_paused: false,
                turn_started_at: 0,
                turn_tree: None,
                turn_cost_start: 0.0,
                turn_tokens_start: 0,
                turn_pictures: 0,
                turn_picture_ids: HashSet::new(),
                advance_on_cancel: false,
                pending_permissions: HashSet::new(),
                answering: HashSet::new(),
                preamble: None,
                replaying: None,
                lens: HashMap::new(),
                generation: 0,
                up_generation: 0,
                up_at: 0,
                exit_intent: ExitIntent::None,
                starting: false,
                preparing: false,
                cancelled_preparing: false,
                start_peer: None,
                cancelled_start: None,
                cost_gen: 0,
                cost_base: 0.0,
                cost_last: 0.0,
                tokens_base: 0,
                tokens_last: None,
                steers: Vec::new(),
                next_steer_key: 0,
            }),
            settle: Mutex::new(()),
            gate: Mutex::new(()),
            publish: Mutex::new(()),
        }
    }

    /// The item with its pictures moved to files, for storing and sending: the
    /// in-memory copy keeps the bytes, the stored and sent one only names the file.
    /// None when it has no inline pictures.
    fn slim(&self, item: &TimelineItem) -> Option<TimelineItem> {
        let core = self.core.upgrade()?;
        crate::pictures::slim(&crate::pictures::dir(core.data_dir()), item)
    }

    fn persist(&self, item: &TimelineItem) {
        if let Some(core) = self.core.upgrade() {
            let slim = self.slim(item);
            if let Err(e) = core.db().put_item(slim.as_ref().unwrap_or(item)) {
                tracing::warn!("persisting item: {e:#}");
            }
        }
    }

    fn persist_draft(&self, item: &TimelineItem) {
        if let Some(core) = self.core.upgrade() {
            let slim = self.slim(item);
            if let Err(e) = core.db().put_item_draft(slim.as_ref().unwrap_or(item)) {
                tracing::warn!("persisting item: {e:#}");
            }
        }
    }

    /// Stores the item and sends it to the clients in full.
    fn persist_and_emit(&self, item: &TimelineItem) {
        let slim = self.slim(item);
        let item = slim.as_ref().unwrap_or(item);
        self.persist(item);
        self.emit(KvistcodeEvent::ItemUpserted { item: item.clone() });
    }

    fn emit(&self, event: KvistcodeEvent) {
        if let Some(core) = self.core.upgrade() {
            core.emit(event);
        }
    }

    fn update_agent(&self, f: impl FnOnce(&mut Agent)) -> Option<Agent> {
        self.core.upgrade()?.update_agent(&self.agent_id, f).ok()
    }

    /// Updates the agent only when `f` reports a change (no save, no event otherwise).
    fn update_agent_if(&self, f: impl FnOnce(&mut Agent) -> bool) {
        if let Some(core) = self.core.upgrade() {
            core.update_agent_if(&self.agent_id, f);
        }
    }

    /// Updates the agent; `f` learns whether a turn is running *at that moment*
    /// (checked under the agent lock), so a late "idle" can't overwrite the
    /// "working" of a turn that started meanwhile.
    pub(crate) fn update_agent_settled(&self, f: impl FnOnce(&mut Agent, bool)) -> Option<Agent> {
        self.update_agent(|a| {
            let active = self.st.lock().turn_active;
            f(a, active)
        })
    }

    /// The agent is in a mode the user picked as "Run without asking" but whose agent still
    /// asks for some actions (Antigravity's "auto"), so Kvistcode answers those for the user.
    pub fn answers_permissions_itself(&self) -> bool {
        use crate::model::Provider;
        let Some(core) = self.core.upgrade() else {
            return false;
        };
        let Ok(a) = core.agent(&self.agent_id) else {
            return false;
        };
        match a.provider {
            // Its own auto/yolo, or Full access (its accept-edits mode, which has no sandbox).
            Provider::Gemini => a.config_options.iter().any(|o| {
                o.id == "mode"
                    && (matches!(o.current_value.as_str(), "auto" | "yolo")
                        || (crate::manager::full_access(&a)
                            && crate::manager::is_gemini_edit_mode(&o.current_value)))
            }),
            // These CLIs have no mode of their own for this (or only an optional "auto"), so
            // Kvistcode answers for the user. Leaving a native "auto" mode means they want asking.
            Provider::Opencode | Provider::Cursor | Provider::Custom => {
                core.runs_without_asking(&a)
                    && a.config_options
                        .iter()
                        .filter(|o| o.id == "mode" || o.category.as_deref() == Some("mode"))
                        .all(|o| {
                            o.current_value.eq_ignore_ascii_case("auto")
                                || !o
                                    .options
                                    .iter()
                                    .any(|c| c.value.eq_ignore_ascii_case("auto"))
                        })
            }
            _ => false,
        }
    }

    fn agent_snapshot(&self) -> Option<Agent> {
        self.core.upgrade()?.agent(&self.agent_id).ok()
    }

    fn attention(&self, reason: AttentionReason, body: String, request_id: Option<&str>) {
        if let Some(core) = self.core.upgrade() {
            let title = core
                .agent(&self.agent_id)
                .map(|a| a.title)
                .unwrap_or_else(|_| "Agent".into());
            core.emit(KvistcodeEvent::Attention {
                agent_id: self.agent_id.clone(),
                reason,
                title,
                body,
                request_id: request_id.map(str::to_string),
            });
        }
    }

    // ---- replay / preamble --------------------------------------------------

    /// Marks `generation` as replaying history (or done, for the same generation).
    pub fn set_replaying(&self, generation: u64, on: bool) {
        let mut st = self.st.lock();
        if on {
            st.replaying = Some(generation);
        } else if st.replaying == Some(generation) {
            st.replaying = None;
        }
    }

    pub fn replaying(&self) -> bool {
        self.st.lock().replaying.is_some()
    }

    pub fn set_preamble(&self, text: String) {
        self.st.lock().preamble = Some(text);
    }

    pub fn take_preamble(&self) -> Option<String> {
        self.st.lock().preamble.take()
    }

    /// Puts a preamble back after the prompt carrying it failed to send (unless a
    /// newer one was set meanwhile).
    pub fn restore_preamble(&self, text: String) {
        let mut st = self.st.lock();
        if st.preamble.is_none() {
            st.preamble = Some(text);
        }
    }

    // ---- items --------------------------------------------------------------

    /// Persists and sends the full item, resetting its delta offsets.
    fn emit_item_locked(&self, st: &mut CtxState, id: &str) {
        st.lens.remove(&(id.to_string(), LenField::Text));
        st.lens.remove(&(id.to_string(), LenField::Output));
        st.dirty.remove(id);
        st.unsent.remove(id);
        if let Some(item) = st.items.get(id) {
            self.persist_and_emit(item);
            st.last_emit.insert(id.to_string(), Instant::now());
        }
    }

    /// Sends tool calls whose last change was held back by the throttle.
    fn send_unsent_locked(&self, st: &mut CtxState) {
        for id in st.unsent.drain().collect::<Vec<_>>() {
            self.emit_item_locked(st, &id);
        }
    }

    fn flush_locked(&self, st: &mut CtxState) {
        self.send_unsent_locked(st);
        for id in st.dirty.drain().collect::<Vec<_>>() {
            if let Some(item) = st.items.get(&id) {
                self.persist(item);
            }
        }
        st.last_flush = Instant::now();
    }

    /// The periodic save while text streams: the streaming item is stored without
    /// re-indexing its search text (the final write does that), everything else in full.
    fn flush_streaming_locked(&self, st: &mut CtxState) {
        self.send_unsent_locked(st);
        let streaming = st.stream.as_ref().map(|(id, _)| id.clone());
        for id in st.dirty.drain().collect::<Vec<_>>() {
            if let Some(item) = st.items.get(&id) {
                if streaming.as_deref() == Some(id.as_str()) {
                    self.persist_draft(item);
                } else {
                    self.persist(item);
                }
            }
        }
        st.last_flush = Instant::now();
    }

    pub fn flush(&self) {
        let mut st = self.st.lock();
        self.flush_locked(&mut st);
    }

    /// Ends the current text stream, sending its full final item so clients that
    /// missed deltas (e.g. while reloading a timeline) end up with the exact text.
    fn end_stream_locked(&self, st: &mut CtxState) {
        if let Some((id, _)) = st.stream.take() {
            st.dirty.remove(&id);
            if let Some(item) = st.items.get(&id) {
                self.persist_and_emit(item);
            }
        }
    }

    fn push_locked(&self, st: &mut CtxState, body: ItemBody) -> String {
        self.end_stream_locked(st);
        self.flush_locked(st);
        st.seq += 1;
        let item = TimelineItem {
            id: uuid::Uuid::new_v4().to_string(),
            agent_id: self.agent_id.clone(),
            seq: st.seq,
            ts: now_ms(),
            body,
        };
        let id = item.id.clone();
        self.persist_and_emit(&item);
        st.items.insert(id.clone(), item);
        st.last_emit.insert(id.clone(), Instant::now());
        id
    }

    /// Appends a new item and ends any in-progress text stream.
    pub fn push(&self, body: ItemBody) -> String {
        let mut st = self.st.lock();
        self.end_stream_locked(&mut st);
        self.push_locked(&mut st, body)
    }

    pub fn notice(&self, level: NoticeLevel, text: impl Into<String>) {
        self.push(ItemBody::Notice {
            level,
            text: text.into(),
            resend: None,
        });
    }

    fn update_locked(&self, st: &mut CtxState, id: &str, f: impl FnOnce(&mut ItemBody)) {
        if let Some(item) = st.items.get_mut(id) {
            f(&mut item.body);
            self.emit_item_locked(st, id);
        }
    }

    /// Streams text into the current message/thought. `ext_id` (Codex item ids)
    /// pins the delta to a specific item; without it consecutive chunks of the same
    /// kind are merged.
    /// A picture in the agent's reply: its own message item, so the text before and
    /// after it stays in order around it.
    pub fn add_message_image(&self, image: Attachment) {
        use std::hash::{Hash, Hasher};
        let mut st = self.st.lock();
        if st.replaying.is_some() {
            return;
        }
        // The same picture again, or more than a turn can sensibly show: skipped (once
        // over the limit the user is told).
        let mut h = std::collections::hash_map::DefaultHasher::new();
        image.data.hash(&mut h);
        if !st.turn_picture_ids.insert(h.finish()) {
            return;
        }
        st.turn_pictures += 1;
        if st.turn_pictures > crate::files::MAX_MESSAGE_PICTURES_PER_TURN {
            let first_over = st.turn_pictures == crate::files::MAX_MESSAGE_PICTURES_PER_TURN + 1;
            drop(st);
            if first_over {
                self.notice(
                    NoticeLevel::Warn,
                    format!(
                        "The agent sent more than {} pictures in one turn; the rest aren't shown.",
                        crate::files::MAX_MESSAGE_PICTURES_PER_TURN
                    ),
                );
            }
            return;
        }
        self.end_stream_locked(&mut st);
        self.push_locked(
            &mut st,
            ItemBody::AgentMessage {
                text: String::new(),
                images: vec![image],
            },
        );
    }

    pub fn append_text(&self, kind: StreamKind, ext_id: Option<&str>, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let mut st = self.st.lock();
        if st.replaying.is_some() {
            return;
        }
        let existing = match ext_id {
            Some(ext) => st.ext.get(ext).cloned(),
            None => st
                .stream
                .as_ref()
                .filter(|(_, k)| *k == kind)
                .map(|(id, _)| id.clone()),
        };
        let id = match existing {
            Some(id) if st.items.contains_key(&id) => id,
            _ => {
                let body = match kind {
                    StreamKind::Message => ItemBody::AgentMessage {
                        text: String::new(),
                        images: Vec::new(),
                    },
                    StreamKind::Thought => ItemBody::Thought {
                        text: String::new(),
                    },
                };
                let id = self.push_locked(&mut st, body);
                if let Some(ext) = ext_id {
                    st.ext.insert(ext.to_string(), id.clone());
                }
                id
            }
        };
        // The stream moves on without ending (Codex items interleave): the item it leaves
        // may have been saved as a draft, so store it in full now.
        if let Some((prev, _)) = st.stream.take().filter(|(prev, _)| *prev != id) {
            st.dirty.remove(&prev);
            if let Some(item) = st.items.get(&prev) {
                self.persist(item);
            }
        }
        st.stream = Some((id.clone(), kind));
        let mut offset = None;
        let CtxState { items, lens, .. } = &mut *st;
        if let Some(item) = items.get_mut(&id) {
            if let ItemBody::AgentMessage { text, .. } | ItemBody::Thought { text } = &mut item.body
            {
                let len = lens
                    .entry((id.clone(), LenField::Text))
                    .or_insert_with(|| text.encode_utf16().count());
                offset = Some(*len);
                *len += delta.encode_utf16().count();
                text.push_str(delta);
            }
        }
        st.dirty.insert(id.clone());
        self.emit(KvistcodeEvent::TextDelta {
            agent_id: self.agent_id.clone(),
            item_id: id,
            field: DeltaField::Text,
            delta: delta.to_string(),
            offset: offset.unwrap_or(0),
        });
        if st.last_flush.elapsed() > STREAM_FLUSH_EVERY {
            self.flush_streaming_locked(&mut st);
        }
        if kind == StreamKind::Message {
            drop(st);
            self.touch_preview(None);
        }
    }

    /// Replaces the full text of a streamed item (Codex sends the final text on completion).
    pub fn finish_text(&self, kind: StreamKind, ext_id: &str, full: &str) {
        let mut st = self.st.lock();
        let Some(id) = st.ext.get(ext_id).cloned() else {
            drop(st);
            if !full.is_empty() {
                self.append_text(kind, Some(ext_id), full);
            }
            return;
        };
        let changed = matches!(
            st.items.get(&id).map(|i| &i.body),
            Some(ItemBody::AgentMessage { text, .. } | ItemBody::Thought { text }) if text != full
        );
        if changed && !full.is_empty() {
            let full = full.to_string();
            self.update_locked(&mut st, &id, |b| {
                if let ItemBody::AgentMessage { text, .. } | ItemBody::Thought { text } = b {
                    *text = full;
                }
            });
        }
        if st.stream.as_ref().is_some_and(|(s, _)| *s == id) {
            self.end_stream_locked(&mut st);
        }
    }

    /// Creates the tool call item on first sight, then applies `patch`.
    ///
    /// A change that only extends the call's output is sent as an output delta;
    /// other changes re-send the whole item, at most every 100 ms per item
    /// (the final state, a terminal status, is always sent at once).
    pub fn tool_call(&self, ext_id: &str, patch: impl FnOnce(&mut ItemBody)) {
        let mut st = self.st.lock();
        if st.replaying.is_some() {
            return;
        }
        let id = match st.ext.get(ext_id).cloned() {
            Some(id) if st.items.contains_key(&id) => id,
            _ => {
                // The first report already carries the title, kind and input: apply it
                // before the item is shown, so it is never sent as a bare placeholder
                // (the throttle would hold the real title back until the next event).
                let mut body = ItemBody::ToolCall {
                    tool_call_id: ext_id.to_string(),
                    title: TOOL_PLACEHOLDER.into(),
                    tool_kind: ToolKind::Other,
                    status: ToolStatus::Pending,
                    locations: Vec::new(),
                    diffs: Vec::new(),
                    output: String::new(),
                    command: None,
                    images: Vec::new(),
                    subagent: None,
                    parent_tool_call_id: None,
                };
                patch(&mut body);
                if let ItemBody::ToolCall { output, .. } = &mut body {
                    truncate_output(output);
                }
                self.end_stream_locked(&mut st);
                let id = self.push_locked(&mut st, body);
                st.ext.insert(ext_id.to_string(), id);
                return;
            }
        };
        let Some(item) = st.items.get_mut(&id) else {
            return;
        };
        let before = tool_shape(&item.body);
        let old_output = match &item.body {
            ItemBody::ToolCall { output, .. } => output.clone(),
            _ => String::new(),
        };
        let old_len = old_output.len();
        patch(&mut item.body);
        let mut appended: Option<String> = None;
        if let ItemBody::ToolCall { output, .. } = &mut item.body {
            truncate_output(output);
            // A delta is only exact when the old output is a prefix of the new one
            // (a rewrite or a truncation that happens to grow must be sent whole).
            if output.len() > old_len
                && output.is_char_boundary(old_len)
                && output.as_bytes().starts_with(old_output.as_bytes())
            {
                appended = Some(output[old_len..].to_string());
            }
        }
        let after = tool_shape(&item.body);
        let terminal = matches!(
            &item.body,
            ItemBody::ToolCall {
                status: ToolStatus::Completed | ToolStatus::Failed,
                ..
            }
        );
        let same_shape = before == after;
        // Was the old output a prefix of the new one? (Only then is a delta exact.)
        let extends = same_shape && appended.is_some() && !st.unsent.contains(&id);
        if extends && !terminal {
            let delta = appended.unwrap_or_default();
            self.emit_output_delta_locked(&mut st, &id, old_len, &delta);
            return;
        }
        let recent = st
            .last_emit
            .get(&id)
            .is_some_and(|t| t.elapsed() < TOOL_EMIT_EVERY);
        if terminal || !recent {
            self.emit_item_locked(&mut st, &id);
        } else {
            st.dirty.insert(id.clone());
            st.unsent.insert(id);
            self.schedule_unsent_locked(&mut st);
        }
    }

    /// Sends held-back tool calls once the throttle window has passed, so a change
    /// never waits for the tool's next event (which can be minutes away).
    fn schedule_unsent_locked(&self, st: &mut CtxState) {
        if st.unsent_timer {
            return;
        }
        let (Some(core), Ok(rt)) = (self.core.upgrade(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        st.unsent_timer = true;
        let agent_id = self.agent_id.clone();
        // Weak: a pending send never keeps a closing core alive.
        let weak = core.weak();
        drop(core);
        drop(rt.spawn(async move {
            tokio::time::sleep(TOOL_EMIT_EVERY).await;
            if let Some(ctx) = weak.upgrade().and_then(|c| c.existing_ctx(&agent_id)) {
                ctx.send_unsent();
            }
        }));
    }

    /// Sends the tool calls the throttle held back.
    pub(crate) fn send_unsent(&self) {
        let mut st = self.st.lock();
        st.unsent_timer = false;
        self.send_unsent_locked(&mut st);
    }

    /// Sends `delta` (appended at byte `old_len` of the output) as a text delta.
    fn emit_output_delta_locked(&self, st: &mut CtxState, id: &str, old_len: usize, delta: &str) {
        let key = (id.to_string(), LenField::Output);
        let offset = match st.lens.get(&key) {
            Some(n) => *n,
            None => match st.items.get(id).map(|i| &i.body) {
                Some(ItemBody::ToolCall { output, .. }) => output[..old_len].encode_utf16().count(),
                _ => 0,
            },
        };
        st.lens.insert(key, offset + delta.encode_utf16().count());
        st.dirty.insert(id.to_string());
        self.emit(KvistcodeEvent::TextDelta {
            agent_id: self.agent_id.clone(),
            item_id: id.to_string(),
            field: DeltaField::Output,
            delta: delta.to_string(),
            offset,
        });
        if st.last_flush.elapsed() > FLUSH_EVERY {
            self.flush_locked(st);
        }
    }

    pub fn append_tool_output(&self, ext_id: &str, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let mut st = self.st.lock();
        let Some(id) = st.ext.get(ext_id).cloned() else {
            return;
        };
        // A held-back full update goes first, so the delta's offset matches.
        if st.unsent.contains(&id) {
            self.emit_item_locked(&mut st, &id);
        }
        let (old_len, appended) = match st.items.get_mut(&id).map(|i| &mut i.body) {
            Some(ItemBody::ToolCall { output, .. }) if output.len() < MAX_OUTPUT => {
                let n = output.len();
                let room = MAX_OUTPUT - n;
                let appended = if delta.len() > room {
                    let mut cut = room;
                    while cut > 0 && !delta.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let mut s = String::with_capacity(cut + 24);
                    s.push_str(&delta[..cut]);
                    s.push_str("\n… (output truncated)");
                    s
                } else {
                    delta.to_string()
                };
                output.push_str(&appended);
                (n, appended)
            }
            _ => return,
        };
        self.emit_output_delta_locked(&mut st, &id, old_len, &appended);
    }

    /// Whether `tool_call_body` would find something, without cloning the body.
    pub fn has_tool_call(&self, ext_id: &str) -> bool {
        let st = self.st.lock();
        st.ext
            .get(ext_id)
            .is_some_and(|id| st.items.contains_key(id))
    }

    pub fn tool_call_body(&self, ext_id: &str) -> Option<ItemBody> {
        let st = self.st.lock();
        let id = st.ext.get(ext_id)?;
        st.items.get(id).map(|i| i.body.clone())
    }

    /// One plan item per turn, updated in place.
    pub fn plan(&self, entries: Vec<PlanEntry>) {
        let mut st = self.st.lock();
        if st.replaying.is_some() {
            return;
        }
        match st.ext.get("__plan__").cloned() {
            Some(id) if st.items.contains_key(&id) => {
                self.update_locked(&mut st, &id, |b| {
                    if let ItemBody::Plan { entries: e } = b {
                        *e = entries;
                    }
                });
            }
            _ => {
                self.end_stream_locked(&mut st);
                let id = self.push_locked(&mut st, ItemBody::Plan { entries });
                st.ext.insert("__plan__".into(), id);
            }
        }
    }

    // ---- permissions --------------------------------------------------------

    pub fn permission_requested(
        &self,
        request_id: &str,
        title: String,
        tool_kind: Option<ToolKind>,
        command: Option<String>,
        diffs: Vec<FileDiff>,
        options: Vec<PermissionOption>,
    ) {
        self.permission_requested_with_plan(
            request_id, title, tool_kind, command, diffs, options, None,
        );
    }

    /// `permission_requested` for an approval that carries a plan to read first.
    #[allow(clippy::too_many_arguments)]
    pub fn permission_requested_with_plan(
        &self,
        request_id: &str,
        title: String,
        tool_kind: Option<ToolKind>,
        command: Option<String>,
        diffs: Vec<FileDiff>,
        options: Vec<PermissionOption>,
        plan: Option<String>,
    ) {
        let pending = {
            let mut st = self.st.lock();
            self.end_stream_locked(&mut st);
            let id = self.push_locked(
                &mut st,
                ItemBody::Permission {
                    request_id: request_id.to_string(),
                    title: title.clone(),
                    tool_kind,
                    command,
                    diffs,
                    options,
                    resolution: None,
                    plan,
                },
            );
            st.ext.insert(format!("perm:{request_id}"), id);
            st.pending_permissions.insert(request_id.to_string());
            st.pending_permissions.len() as i64
        };
        self.update_agent(|a| {
            a.status = AgentStatus::NeedsPermission;
            a.pending_permissions = pending;
            a.unread = true;
            a.last_activity_at = now_ms();
        });
        self.attention(AttentionReason::Permission, title, Some(request_id));
    }

    /// The agent asks the user something (see `ItemBody::Question`). It waits like
    /// an approval: counted in `pending_permissions`, "needs you", and an alert.
    pub fn question_requested(
        &self,
        request_id: &str,
        message: String,
        source: Option<String>,
        fields: Vec<QuestionField>,
    ) {
        let pending = {
            let mut st = self.st.lock();
            self.end_stream_locked(&mut st);
            let id = self.push_locked(
                &mut st,
                ItemBody::Question {
                    request_id: request_id.to_string(),
                    message: message.clone(),
                    source,
                    fields,
                    resolution: None,
                    answers: None,
                },
            );
            st.ext.insert(format!("question:{request_id}"), id);
            st.pending_permissions.insert(request_id.to_string());
            st.pending_permissions.len() as i64
        };
        self.update_agent(|a| {
            a.status = AgentStatus::NeedsPermission;
            a.pending_permissions = pending;
            a.unread = true;
            a.last_activity_at = now_ms();
        });
        self.attention(AttentionReason::Permission, message, Some(request_id));
    }

    /// Closes every approval and question still open (their process is gone).
    fn cancel_all_pending(&self) {
        let ids: Vec<String> = self.st.lock().pending_permissions.iter().cloned().collect();
        for id in ids {
            self.cancel_pending(&id);
        }
    }

    /// Closes an approval or question that can't be answered anymore.
    fn cancel_pending(&self, request_id: &str) {
        let question = {
            let st = self.st.lock();
            // Being answered: the agent may already have the answer (and have ended
            // the turn on it); the answerer records how it ended.
            if st.answering.contains(request_id) {
                return;
            }
            st.ext.contains_key(&format!("question:{request_id}"))
        };
        if question {
            self.question_resolved(request_id, "cancelled", None);
        } else {
            self.permission_resolved(request_id, "cancelled");
        }
    }

    /// The user's answer to `request_id` is about to be written to the agent. Until
    /// the guard is dropped or the request resolved, the request isn't cancelled by
    /// the turn ending: the agent can reply to the answer and finish the turn before
    /// the write call returns, and the answer must not then be recorded as
    /// "cancelled". None if the request isn't (or isn't only) waiting for this answer.
    pub fn begin_answer(&self, request_id: &str) -> Option<AnswerGuard<'_>> {
        let mut st = self.st.lock();
        if !st.pending_permissions.contains(request_id) || !st.answering.insert(request_id.into()) {
            return None;
        }
        Some(AnswerGuard {
            ctx: self,
            request_id: request_id.into(),
        })
    }

    /// The fields of a question still waiting for an answer.
    pub fn pending_question_fields(&self, request_id: &str) -> Option<Vec<QuestionField>> {
        let st = self.st.lock();
        let id = st.ext.get(&format!("question:{request_id}"))?;
        match &st.items.get(id)?.body {
            ItemBody::Question { fields, .. } => Some(fields.clone()),
            _ => None,
        }
    }

    /// Records how a question ended: "answered" (with the answers), "skipped" or
    /// "cancelled".
    pub fn question_resolved(
        &self,
        request_id: &str,
        resolution: &str,
        answers: Option<serde_json::Map<String, serde_json::Value>>,
    ) {
        let pending = {
            let mut st = self.st.lock();
            if let Some(id) = st.ext.remove(&format!("question:{request_id}")) {
                let resolution = resolution.to_string();
                self.update_locked(&mut st, &id, |b| {
                    if let ItemBody::Question {
                        resolution: r,
                        answers: a,
                        ..
                    } = b
                    {
                        *r = Some(resolution);
                        *a = answers;
                    }
                });
            }
            st.pending_permissions.remove(request_id);
            st.answering.remove(request_id);
            st.pending_permissions.len() as i64
        };
        self.update_agent_settled(|a, turn_active| {
            a.pending_permissions = pending;
            if pending == 0 && a.status == AgentStatus::NeedsPermission {
                a.status = if turn_active {
                    AgentStatus::Working
                } else {
                    AgentStatus::Idle
                };
            }
        });
    }

    pub fn permission_resolved(&self, request_id: &str, resolution: &str) {
        let pending = {
            let mut st = self.st.lock();
            if let Some(id) = st.ext.remove(&format!("perm:{request_id}")) {
                let resolution = resolution.to_string();
                self.update_locked(&mut st, &id, |b| {
                    if let ItemBody::Permission { resolution: r, .. } = b {
                        *r = Some(resolution);
                    }
                });
            }
            st.pending_permissions.remove(request_id);
            st.answering.remove(request_id);
            st.pending_permissions.len() as i64
        };
        self.update_agent_settled(|a, turn_active| {
            a.pending_permissions = pending;
            if pending == 0 && a.status == AgentStatus::NeedsPermission {
                a.status = if turn_active {
                    AgentStatus::Working
                } else {
                    AgentStatus::Idle
                };
            }
        });
    }

    // ---- process lifecycle ----------------------------------------------------

    /// A start was asked for and is being prepared (its process comes later, see
    /// `begin_start`). Until then, or until the returned guard is dropped,
    /// `request_cancel_start` can call it off.
    pub fn begin_prepare(self: &Arc<Self>) -> Preparing {
        let mut st = self.st.lock();
        st.preparing = true;
        st.cancelled_preparing = false;
        Preparing(self.clone())
    }

    /// Whether the start being prepared was called off.
    pub fn prepare_cancelled(&self) -> bool {
        self.st.lock().cancelled_preparing
    }

    /// A new adapter process is starting. Returns its generation.
    pub fn begin_start(&self) -> u64 {
        let _gate = self.gate.lock();
        let mut st = self.st.lock();
        st.generation += 1;
        st.exit_intent = ExitIntent::None;
        st.starting = true;
        st.replaying = None;
        st.start_peer = None;
        // Called off just before its process was there to be killed.
        st.preparing = false;
        if std::mem::take(&mut st.cancelled_preparing) {
            st.cancelled_start = Some(st.generation);
        }
        st.generation
    }

    /// `begin_start` for a process whose handshake can be aborted by killing `peer`.
    pub fn begin_start_with(&self, peer: Arc<Peer>) -> u64 {
        let generation = self.begin_start();
        self.st.lock().start_peer = Some((generation, peer));
        generation
    }

    /// The handshake for `generation` finished (successfully or not).
    pub fn end_start(&self, generation: u64) {
        let mut st = self.st.lock();
        if st.generation == generation {
            st.starting = false;
        }
        if st
            .start_peer
            .as_ref()
            .is_some_and(|(g, _)| *g == generation)
        {
            st.start_peer = None;
        }
    }

    /// The process of `generation` finished starting and is now the agent's live one.
    pub fn mark_up(&self, generation: u64) {
        let mut st = self.st.lock();
        st.up_generation = generation;
        st.up_at = now_ms();
    }

    /// When the agent's live process came up (ms), 0 before the first one did.
    pub fn up_since(&self) -> i64 {
        self.st.lock().up_at
    }

    /// Whether `generation` is still the agent's current process. Only a hint
    /// (it can change right after); to act on it, use `with_current_generation`.
    pub fn is_current(&self, generation: u64) -> bool {
        self.st.lock().generation == generation
    }

    /// Runs `f` (an event of process `generation` being applied: items appended,
    /// permissions shown, ...) only if that process is still the current one, and
    /// returns None otherwise.
    ///
    /// Invariant: "still current" and everything `f` does are one step with respect
    /// to `retire_generation`/`begin_start`, which take the same gate. Once a stop
    /// has retired the process, none of its events is mid-application and none will
    /// start, so nothing from it can land after the user message of the next turn.
    /// Checking `is_current` and then appending through separate lock acquisitions
    /// does not give that. `f` is synchronous (so the gate is never held across an
    /// `.await`) and must not call `retire_generation`, `begin_start` or this again.
    pub fn with_current_generation<R>(&self, generation: u64, f: impl FnOnce() -> R) -> Option<R> {
        let _gate = self.gate.lock();
        if self.st.lock().generation != generation {
            return None;
        }
        Some(f())
    }

    /// The current process was stopped and its effects already settled: anything
    /// it still reports (late exit, failed prompt, queued output) is ignored.
    pub fn retire_generation(&self, generation: u64) {
        // Waits for the event of this process being applied right now, if any.
        let _gate = self.gate.lock();
        let mut st = self.st.lock();
        // Only the process being stopped; a newer one must not be retired.
        if st.generation != generation {
            return;
        }
        st.generation += 1;
        st.exit_intent = ExitIntent::None;
        st.starting = false;
        st.replaying = None;
        st.start_peer = None;
    }

    /// Abandons the in-progress start, if there is one. Returns whether there was.
    /// The process keeps running until `kill_starting_peer`.
    pub fn request_cancel_start(&self) -> bool {
        let mut st = self.st.lock();
        if st.starting {
            st.cancelled_start = Some(st.generation);
        }
        if st.preparing {
            st.cancelled_preparing = true;
        }
        st.starting || st.preparing
    }

    /// Whether the start of `generation` was abandoned (stop/cancel/delete).
    pub fn start_cancelled(&self, generation: u64) -> bool {
        self.st.lock().cancelled_start == Some(generation)
    }

    /// Whether the most recent start was abandoned. For a handshake that failed
    /// (its process was killed by the cancel) before a driver existed.
    pub fn latest_start_cancelled(&self) -> bool {
        let st = self.st.lock();
        st.cancelled_start == Some(st.generation)
    }

    /// Kills the process that is still in its handshake (after
    /// `request_cancel_start`), so the pending request fails at once instead of
    /// waiting out its timeout. Returns whether there was one.
    pub async fn kill_starting_peer(&self) -> bool {
        let peer = {
            let mut st = self.st.lock();
            match st.start_peer.take() {
                Some((generation, peer)) => {
                    st.cancelled_start = Some(generation);
                    Some(peer)
                }
                None => None,
            }
        };
        match peer {
            Some(peer) => {
                peer.kill().await;
                true
            }
            None => false,
        }
    }

    /// Records why the current process is about to go away.
    pub fn set_exit_intent(&self, intent: ExitIntent) {
        let mut st = self.st.lock();
        st.exit_intent = intent;
        st.exit_epoch = st.turn_epoch;
    }

    // ---- turns --------------------------------------------------------------

    /// A new token for the turn about to run (invalidates older ones).
    fn next_token_locked(st: &mut CtxState) -> u64 {
        st.turn_epoch += 1;
        st.turn_begun = false;
        st.cancel_requested = false;
        st.advance_on_cancel = false;
        // A compaction that was stopped never reaches the place that clears this; the next
        // turn is the user's own and must be requeued if it goes unheard.
        st.turn_compacting = false;
        st.turn_epoch
    }

    /// Records the user's prompt. Returns the prompt to send now, or None if a turn
    /// is already running (the prompt is queued and sent when the turn ends).
    /// Submits a prompt to run right away: if a turn is active, places it at the front of
    /// the queue and marks `advance_on_cancel = true` so cancelling the active turn runs it
    /// next (returns `(None, true)`); otherwise starts it immediately (`(Some(prompt), false)`).
    pub fn submit_interrupt_prompt(
        &self,
        text: &str,
        attachments: Vec<Attachment>,
    ) -> (Option<Prompt>, bool) {
        let mut prompt = Prompt {
            text: text.to_string(),
            attachments,
            token: 0,
        };
        let result = {
            let mut st = self.st.lock();
            st.queue_paused = false;
            if st.turn_active {
                st.queue
                    .push_front((uuid::Uuid::new_v4().to_string(), prompt));
                st.advance_on_cancel = true;
                (None, true)
            } else {
                st.turn_active = true;
                prompt.token = Self::next_token_locked(&mut st);
                st.next_automatic = false;
                self.record_prompt_locked(&mut st, &prompt);
                (Some(prompt), false)
            }
        };
        self.publish_queue();
        result
    }

    pub fn submit_prompt(&self, text: &str, attachments: Vec<Attachment>) -> Option<Prompt> {
        self.submit_prompt_as(text, attachments, false, true, true)
    }

    /// `submit_prompt` for Kvistcode's own "continue" after a usage limit reset: shown in the
    /// timeline as automatic, and never queued (None when a turn is running, so it is dropped).
    pub fn submit_automatic_prompt(&self, text: &str) -> Option<Prompt> {
        self.submit_prompt_as(text, Vec::new(), true, true, false)
    }

    /// `submit_prompt` for Kvistcode's own "continue" (after a restart, or on another
    /// account): dropped when a turn is running (the user got there first), and a queue
    /// on hold stays on hold (only the user lets it run).
    pub fn submit_internal_prompt(&self, text: &str) -> Option<Prompt> {
        self.submit_prompt_as(text, Vec::new(), false, false, false)
    }

    /// `submit_internal_prompt` for a "continue" the user asked for (Continue on an
    /// interrupted agent) or one that carries their work on to another account: a queue
    /// on hold runs after it.
    pub fn submit_continue_prompt(&self, text: &str) -> Option<Prompt> {
        self.submit_prompt_as(text, Vec::new(), false, true, false)
    }

    fn submit_prompt_as(
        &self,
        text: &str,
        attachments: Vec<Attachment>,
        automatic: bool,
        resume_queue: bool,
        queue_if_busy: bool,
    ) -> Option<Prompt> {
        let mut prompt = Prompt {
            text: text.to_string(),
            attachments,
            token: 0,
        };
        {
            let mut st = self.st.lock();
            if st.turn_active && !queue_if_busy {
                return None;
            }
            if st.turn_active {
                // Shown above the composer until it runs, not in the timeline yet.
                st.queue
                    .push_back((uuid::Uuid::new_v4().to_string(), prompt));
                drop(st);
                self.publish_queue();
                return None;
            }
            st.turn_active = true;
            prompt.token = Self::next_token_locked(&mut st);
            // Sending a new message resumes a paused queue (it runs after this).
            if resume_queue {
                st.queue_paused = false;
            }
            st.next_automatic = automatic;
            self.record_prompt_locked(&mut st, &prompt);
        }
        self.publish_queue();
        Some(prompt)
    }

    /// Adds the prompt to the timeline (when it actually starts running).
    fn record_prompt_locked(&self, st: &mut CtxState, prompt: &Prompt) {
        self.end_stream_locked(st);
        let automatic = std::mem::take(&mut st.next_automatic);
        st.turn_automatic = automatic;
        let id = self.push_locked(
            st,
            ItemBody::UserMessage {
                text: prompt.text.clone(),
                attachments: prompt.attachments.clone(),
                mid_turn: false,
                automatic,
                steer: None,
            },
        );
        st.last_user_item = Some(id);
        st.turn_prompt = Some((prompt.clone(), st.seq));
    }

    /// Snapshots the agent's folder just before the turn's prompt is forwarded to
    /// the agent (so the files are saved before the agent can change them). Never
    /// fails the turn: a problem only means this message has no checkpoint.
    /// Rewrites one timeline item in place (no-op if it is gone).
    pub(crate) fn update_item(&self, id: &str, f: impl FnOnce(&mut ItemBody)) {
        let mut st = self.st.lock();
        self.update_locked(&mut st, id, f);
    }

    pub(crate) fn set_turn_tree(&self, tree: Option<String>) {
        self.st.lock().turn_tree = tree;
    }

    pub async fn checkpoint_before_turn(&self) {
        let item = self.st.lock().last_user_item.clone();
        if let Some(core) = self.core.upgrade() {
            core.checkpoint_for_turn(&self.agent_id, item).await;
        }
    }

    fn publish_queue(&self) {
        // One publisher at a time, reading the queue inside: two threads that each read
        // it and then store it could otherwise store an older reading last (a prompt put
        // back by a dying process vanishing from the list and the saved queue).
        let _publishing = self.publish.lock();
        let (queue, paused, stored) = {
            let st = self.st.lock();
            let queue: Vec<QueuedPrompt> = st
                .queue
                .iter()
                .map(|(id, p)| QueuedPrompt {
                    id: id.clone(),
                    text: p.text.clone(),
                    attachments: p.attachments.len(),
                })
                .collect();
            let stored: Vec<StoredPrompt> = st
                .queue
                .iter()
                .map(|(id, p)| StoredPrompt {
                    id: id.clone(),
                    text: p.text.clone(),
                    attachments: p.attachments.clone(),
                })
                .collect();
            (queue, st.queue_paused && !st.queue.is_empty(), stored)
        };
        if let Some(core) = self.core.upgrade() {
            if let Err(e) = core.db().put_queue(&self.agent_id, &stored) {
                tracing::warn!("saving the queue: {e:#}");
            }
        }
        self.update_agent(|a| {
            a.queued_prompts = queue.len() as i64;
            a.queue = queue;
            a.queue_paused = paused;
        });
    }

    /// Puts back the queue saved by a previous run, paused (nothing runs until
    /// the user acts).
    pub fn restore_queue(&self, saved: Vec<StoredPrompt>) {
        if saved.is_empty() {
            return;
        }
        let n = saved.len();
        let mut lost = 0;
        {
            let mut st = self.st.lock();
            for mut p in saved {
                lost += self.refill_pictures(&mut p.attachments);
                st.queue.push_back((
                    p.id,
                    Prompt {
                        text: p.text,
                        attachments: p.attachments,
                        token: 0,
                    },
                ));
            }
            st.queue_paused = true;
        }
        self.publish_queue();
        let text = if n == 1 {
            "1 queued message was kept from before Kvistcode closed. It's on hold: send it, edit it or remove it from the queue above the composer.".to_string()
        } else {
            format!("{n} queued messages were kept from before Kvistcode closed. They're on hold: send, edit or remove them from the queue above the composer.")
        };
        self.notice(NoticeLevel::Info, text);
        self.pictures_lost(lost);
    }

    fn refill_pictures(&self, list: &mut Vec<Attachment>) -> usize {
        match self.core.upgrade() {
            Some(core) => crate::pictures::refill(&crate::pictures::dir(core.data_dir()), list),
            None => 0,
        }
    }

    /// Says that pictures of a message kept from before a restart can't be read any more.
    fn pictures_lost(&self, lost: usize) {
        if lost > 0 {
            self.notice(
                NoticeLevel::Warn,
                "A picture in a queued message is no longer available and was left out. Attach it again if the agent needs it.",
            );
        }
    }

    /// Removes a queued message (to edit or discard it); returns it.
    pub fn remove_queued(&self, id: &str) -> Option<Prompt> {
        let removed = {
            let mut st = self.st.lock();
            let pos = st.queue.iter().position(|(qid, _)| qid == id)?;
            st.queue.remove(pos).map(|(_, p)| p)
        };
        self.publish_queue();
        removed
    }

    /// Drops every queued message. Returns how many there were.
    pub fn clear_queue(&self) -> usize {
        let n = {
            let mut st = self.st.lock();
            let n = st.queue.len();
            st.queue.clear();
            st.queue_paused = false;
            n
        };
        self.publish_queue();
        n
    }

    /// Unpauses the queue. If no turn is running, its head starts now and is
    /// returned (the caller runs it).
    pub fn resume_queue(&self) -> Option<Prompt> {
        let next = {
            let mut st = self.st.lock();
            st.queue_paused = false;
            if st.turn_active {
                None
            } else {
                match st.queue.pop_front() {
                    Some((_, mut p)) => {
                        st.turn_active = true;
                        p.token = Self::next_token_locked(&mut st);
                        self.record_prompt_locked(&mut st, &p);
                        Some(p)
                    }
                    None => None,
                }
            }
        };
        self.publish_queue();
        next
    }

    /// Runs a queued message next. Returns it if no turn is running (the caller
    /// starts it now). While a turn runs the message moves to the front of the queue,
    /// to run the moment the turn ends; with `interrupt`, `true` is returned in the
    /// second slot too, meaning the caller should cancel the current turn. Without
    /// it nothing running is ever stopped.
    pub fn send_queued_now(&self, id: &str, interrupt: bool) -> Option<(Option<Prompt>, bool)> {
        let result = {
            let mut st = self.st.lock();
            let pos = st.queue.iter().position(|(qid, _)| qid == id)?;
            let mut item = st.queue.remove(pos)?;
            st.queue_paused = false;
            if st.turn_active {
                st.queue.push_front(item);
                st.advance_on_cancel = interrupt;
                (None, interrupt)
            } else {
                st.turn_active = true;
                item.1.token = Self::next_token_locked(&mut st);
                self.record_prompt_locked(&mut st, &item.1);
                (Some(item.1), false)
            }
        };
        self.publish_queue();
        Some(result)
    }

    /// Takes a queued message out to steer it into the running turn, with its place
    /// in the queue (for `put_back_queued`). `None` when it isn't queued or no turn
    /// is running.
    pub fn take_queued_for_steer(&self, id: &str) -> Option<(usize, Prompt)> {
        let taken = {
            let mut st = self.st.lock();
            if !st.turn_active {
                return None;
            }
            let pos = st.queue.iter().position(|(qid, _)| qid == id)?;
            let (_, prompt) = st.queue.remove(pos)?;
            (pos, prompt)
        };
        self.publish_queue();
        Some(taken)
    }

    /// The text of a queued message.
    pub fn queued_text(&self, id: &str) -> Option<String> {
        let st = self.st.lock();
        st.queue
            .iter()
            .find(|(qid, _)| qid == id)
            .map(|(_, p)| p.text.clone())
    }

    /// Returns a message whose steer didn't land to its place in the queue.
    pub fn put_back_queued(&self, pos: usize, id: &str, prompt: Prompt) {
        {
            let mut st = self.st.lock();
            let pos = pos.min(st.queue.len());
            st.queue.insert(pos, (id.to_string(), prompt));
        }
        self.publish_queue();
    }

    /// A message is about to be sent into the running turn: returns the key the
    /// driver reports its reading under. Follow with `record_steered` once the agent
    /// took it, or `steer_dropped` if it didn't.
    pub fn begin_steer(&self, prompt: &Prompt) -> u64 {
        let mut st = self.st.lock();
        st.next_steer_key += 1;
        let key = st.next_steer_key;
        st.steers.push(SteerSlot {
            key,
            prompt: prompt.clone(),
            item: None,
            state: SteerState::Pending,
            boundary: false,
            answered: false,
            late: None,
        });
        key
    }

    /// The message of `begin_steer` didn't go into the turn (the caller sends or
    /// queues it some other way). True when the user stopped that turn meanwhile: the
    /// message must wait on hold then, not start the agent again.
    pub fn steer_dropped(&self, key: u64) -> bool {
        let mut st = self.st.lock();
        let at = st.steers.iter().position(|s| s.key == key);
        at.is_some_and(|i| st.steers.remove(i).late == Some(true))
    }

    /// Shows a message the running turn took in (steering) where it was sent, as
    /// waiting to be read until the driver says it was. It isn't the turn's own
    /// prompt, so checkpoints keep pointing at that.
    pub fn record_steered(&self, key: u64, prompt: &Prompt) {
        let mut requeue = None;
        {
            let mut st = self.st.lock();
            let mut pos = st.steers.iter().position(|s| s.key == key);
            if pos.is_none() {
                // Not from `begin_steer`: tracked from now on.
                st.steers.push(SteerSlot {
                    key,
                    prompt: prompt.clone(),
                    item: None,
                    state: SteerState::Pending,
                    boundary: false,
                    answered: false,
                    late: None,
                });
                let n = st.steers.len() - 1;
                if !st.turn_active {
                    st.steers[n].late = Some(false);
                }
                pos = Some(st.steers.len() - 1);
            }
            let (state, late) = pos
                .map(|i| (st.steers[i].state, st.steers[i].late))
                .unwrap_or((SteerState::Pending, None));
            let state = match (state, late) {
                (SteerState::Pending, Some(true)) => SteerState::NotDelivered,
                (SteerState::Pending, Some(false)) => SteerState::Requeued,
                (s, _) => s,
            };
            // Still nothing from the agent since the turn's own message: this one isn't
            // from the agent either (see `unheard` in `finish_turn`).
            let seq = st.seq;
            let unheard = st.turn_prompt.as_ref().is_some_and(|(_, s)| *s == seq);
            let id = self.push_locked(
                &mut st,
                ItemBody::UserMessage {
                    text: prompt.text.clone(),
                    attachments: prompt.attachments.clone(),
                    mid_turn: true,
                    automatic: false,
                    steer: Some(state),
                },
            );
            let seq = st.seq;
            if let Some((_, s)) = st.turn_prompt.as_mut().filter(|_| unheard) {
                *s = seq;
            }
            match (state, pos) {
                (SteerState::Pending, Some(i)) => st.steers[i].item = Some(id),
                _ => {
                    if let Some(i) = pos {
                        st.steers.remove(i);
                    }
                    if late.is_some() && state == SteerState::Requeued {
                        requeue = Some(prompt.clone());
                    } else if state == SteerState::NotDelivered {
                        Self::not_delivered_locked(self, &mut st, &id, &prompt.text);
                    }
                }
            }
        }
        // The turn it went into ended as it was being sent: it runs after all, on hold.
        if let Some(prompt) = requeue {
            self.requeue_paused_at(0, prompt);
        }
    }

    fn not_delivered_locked(&self, st: &mut CtxState, item: &str, text: &str) {
        self.push_locked(
            st,
            ItemBody::Notice {
                level: NoticeLevel::Warn,
                text: format!(
                    "Your message wasn't read before the turn stopped: \u{201c}{}\u{201d}",
                    excerpt(text)
                ),
                resend: Some(item.to_string()),
            },
        );
    }

    /// Sets what became of a steered message, on its item.
    fn set_steer_locked(&self, st: &mut CtxState, item: &str, state: SteerState) {
        self.update_locked(st, item, |b| {
            if let ItemBody::UserMessage { steer, .. } = b {
                *steer = Some(state);
            }
        });
    }

    /// Settles the steered message `key` (read, or put back in the queue by the driver).
    fn settle_steer(&self, key: u64, state: SteerState) {
        let mut st = self.st.lock();
        let Some(i) = st.steers.iter().position(|s| s.key == key) else {
            return;
        };
        if st.steers[i].state != SteerState::Pending {
            return;
        }
        match st.steers[i].item.clone() {
            Some(item) => {
                st.steers.remove(i);
                self.set_steer_locked(&mut st, &item, state);
            }
            // Not shown yet: `record_steered` shows it this way.
            None => st.steers[i].state = state,
        }
    }

    /// The agent showed it read the steered message `key`.
    pub fn steer_read(&self, key: u64) {
        self.settle_steer(key, SteerState::Read);
    }

    /// The agent refused the steered message `key`, which went back to the queue.
    pub fn steer_requeued(&self, key: u64) {
        self.settle_steer(key, SteerState::Requeued);
    }

    fn read_where_locked(&self, st: &mut CtxState, f: impl Fn(&SteerSlot) -> bool) {
        let mut read = Vec::new();
        st.steers.retain(|s| match &s.item {
            Some(item) if s.state == SteerState::Pending && f(s) => {
                read.push(item.clone());
                false
            }
            _ => true,
        });
        for item in read {
            self.set_steer_locked(st, &item, SteerState::Read);
        }
    }

    /// A tool call finished: messages sent before it are read with the agent's next output.
    pub fn steer_boundary(&self) {
        let mut st = self.st.lock();
        for s in st.steers.iter_mut().filter(|s| s.item.is_some()) {
            s.boundary = true;
        }
    }

    /// The agent produced output: the messages it took in at a step boundary are read.
    pub fn steer_output(&self) {
        let mut st = self.st.lock();
        if st.steers.is_empty() {
            return;
        }
        self.read_where_locked(&mut st, |s| s.boundary);
        for s in st.steers.iter_mut().filter(|s| s.item.is_some()) {
            s.answered = true;
        }
    }

    /// The turn completed answering the messages sent into it (all of them, or with
    /// `require_output` the ones the agent produced output after).
    pub fn steers_answered(&self, require_output: bool) {
        let mut st = self.st.lock();
        self.read_where_locked(&mut st, |s| !require_output || s.answered);
    }

    /// The agent recorded a user message with `text` (Codex): the oldest steered
    /// message it matches is read.
    pub fn steer_read_matching(&self, text: &str) {
        let mut st = self.st.lock();
        let text = text.trim();
        let hit = st.steers.iter().find(|s| {
            s.item.is_some()
                && s.state == SteerState::Pending
                && !s.prompt.text.trim().is_empty()
                && text.contains(s.prompt.text.trim())
        });
        if let Some(key) = hit.map(|s| s.key) {
            self.read_where_locked(&mut st, |s| s.key == key);
        }
    }

    /// The turn is over: messages sent into it that the agent never read go back to the
    /// front of the queue, in the order sent (`stopped`: the user stopped it, so they
    /// are marked not delivered instead, with a notice to send them again). Messages
    /// still being sent are settled when they are taken (`record_steered`).
    fn sweep_steers_locked(&self, st: &mut CtxState, stopped: bool) {
        let mut requeue = Vec::new();
        let mut lost = Vec::new();
        for mut s in std::mem::take(&mut st.steers) {
            match s.item.take() {
                None => {
                    if s.state == SteerState::Pending {
                        s.late = Some(stopped);
                    }
                    st.steers.push(s);
                }
                Some(item) if s.state == SteerState::Pending => {
                    if stopped {
                        lost.push((item, s.prompt.text));
                    } else {
                        requeue.push((item, s.prompt));
                    }
                }
                Some(_) => {}
            }
        }
        for (i, (item, prompt)) in requeue.into_iter().enumerate() {
            self.set_steer_locked(st, &item, SteerState::Requeued);
            let at = i.min(st.queue.len());
            st.queue
                .insert(at, (uuid::Uuid::new_v4().to_string(), prompt));
        }
        for (item, text) in lost {
            self.set_steer_locked(st, &item, SteerState::NotDelivered);
            self.not_delivered_locked(st, &item, &text);
        }
    }

    /// After a restart: messages sent into a turn that ended with the old process,
    /// never read, go back to the front of the queue, on hold (`items`: their timeline
    /// items, oldest first).
    pub(crate) fn requeue_unread_from_before(&self, items: Vec<TimelineItem>) {
        let mut n = 0;
        let mut lost = 0;
        {
            let mut st = self.st.lock();
            for mut item in items {
                let ItemBody::UserMessage {
                    text,
                    attachments,
                    steer,
                    ..
                } = &mut item.body
                else {
                    continue;
                };
                if *steer != Some(SteerState::Pending) {
                    continue;
                }
                *steer = Some(SteerState::Requeued);
                // Stored without their bytes (see `slim`); the queue needs them.
                let mut attachments = attachments.clone();
                lost += self.refill_pictures(&mut attachments);
                let prompt = Prompt {
                    text: text.clone(),
                    attachments,
                    token: 0,
                };
                st.queue
                    .insert(n, (uuid::Uuid::new_v4().to_string(), prompt));
                n += 1;
                self.persist_and_emit(&item);
            }
            if n > 0 {
                st.queue_paused = true;
            }
        }
        if n == 0 {
            return;
        }
        self.publish_queue();
        self.notice(
            NoticeLevel::Info,
            if n == 1 {
                "A message you sent while it was working wasn't read before Kvistcode closed. It's back in the queue, on hold.".to_string()
            } else {
                format!("{n} messages you sent while it was working weren't read before Kvistcode closed. They're back in the queue, on hold.")
            },
        );
        self.pictures_lost(lost);
    }

    /// Sets what became of a steered message from an earlier turn (`item`: as stored).
    pub(crate) fn set_stored_steer(&self, mut item: TimelineItem, state: SteerState) {
        let mut st = self.st.lock();
        if st.items.contains_key(&item.id) {
            self.set_steer_locked(&mut st, &item.id, state);
            return;
        }
        if let ItemBody::UserMessage { steer, .. } = &mut item.body {
            *steer = Some(state);
        }
        self.persist_and_emit(&item);
    }

    /// Whether the queue is on hold (after a stop or an error).
    pub fn is_queue_paused(&self) -> bool {
        let st = self.st.lock();
        st.queue_paused && !st.queue.is_empty()
    }

    /// Puts a message the agent never got back in the queue at `at` (0 is the front),
    /// on hold, so a failed delivery doesn't lose it.
    pub fn requeue_paused_at(&self, at: usize, prompt: Prompt) {
        {
            let mut st = self.st.lock();
            let at = at.min(st.queue.len());
            st.queue
                .insert(at, (uuid::Uuid::new_v4().to_string(), prompt));
            st.queue_paused = true;
        }
        self.publish_queue();
    }

    /// Pauses the queue after an abnormal end so nothing runs unexpectedly.
    fn pause_queue_locked(st: &mut CtxState) -> usize {
        if !st.queue.is_empty() {
            st.queue_paused = true;
        }
        st.queue.len()
    }

    pub fn is_turn_active(&self) -> bool {
        self.st.lock().turn_active
    }

    /// Whether an approval or question is still waiting (its card is open).
    pub fn is_pending(&self, request_id: &str) -> bool {
        self.st.lock().pending_permissions.contains(request_id)
    }

    /// The current turn's token, if a turn is running.
    pub fn active_turn(&self) -> Option<u64> {
        let st = self.st.lock();
        st.turn_active.then_some(st.turn_epoch)
    }

    /// Whether the prompt with `token` may still run.
    pub fn prompt_is_current(&self, token: u64) -> bool {
        let st = self.st.lock();
        st.turn_active && st.turn_epoch == token
    }

    /// A turn is running but its driver hasn't started it yet.
    pub fn turn_pending(&self) -> bool {
        let st = self.st.lock();
        st.turn_active && !st.turn_begun
    }

    /// Records that the user asked to cancel the current turn.
    pub fn note_cancel(&self) {
        let mut st = self.st.lock();
        if st.turn_active {
            st.cancel_requested = true;
        }
    }

    pub fn cancel_was_requested(&self) -> bool {
        self.st.lock().cancel_requested
    }

    /// The driver is about to send the prompt with `token`. Returns false (and
    /// changes nothing) if that turn was stopped, cancelled or replaced meanwhile.
    pub fn begin_turn(&self, token: u64) -> bool {
        let (cost, tokens) = self
            .agent_snapshot()
            .map(|a| (a.cost_usd, a.tokens_used))
            .unwrap_or_default();
        {
            let mut st = self.st.lock();
            if !st.turn_active || st.turn_epoch != token || st.turn_begun {
                return false;
            }
            st.turn_begun = true;
            st.turn_started_at = now_ms();
            st.turn_cost_start = cost;
            st.turn_tokens_start = tokens;
            st.turn_pictures = 0;
            st.turn_picture_ids.clear();
            // Persist anything still buffered before dropping it from memory.
            self.flush_locked(&mut st);
            self.end_stream_locked(&mut st);
            // Earlier turns are finished: drop their in-memory bookkeeping. Not a tool
            // call still running (the agent carries on with it into this turn, e.g. one
            // it started on its own): forgotten, its next report would start a second,
            // untitled row and leave this one running forever.
            let pending: HashSet<String> = st.pending_permissions.clone();
            st.items.retain(|_, item| match &item.body {
                ItemBody::Permission { request_id, .. } | ItemBody::Question { request_id, .. } => {
                    pending.contains(request_id)
                }
                ItemBody::ToolCall { status, .. } => {
                    matches!(status, ToolStatus::Pending | ToolStatus::InProgress)
                }
                _ => false,
            });
            let CtxState { items, ext, .. } = &mut *st;
            ext.retain(|k, id| {
                if let Some(req) = k
                    .strip_prefix("perm:")
                    .or_else(|| k.strip_prefix("question:"))
                {
                    return pending.contains(req);
                }
                matches!(items.get(id), Some(i) if matches!(i.body, ItemBody::ToolCall { .. }))
            });
            st.lens.clear();
            st.last_emit.clear();
            st.unsent.clear();
        }
        // Unless the turn already ended meanwhile (the process exited right after
        // `begin_turn` took the lock): "working" must not outlive its turn.
        self.update_agent_settled(|a, active| {
            if !active {
                return;
            }
            a.status = AgentStatus::Working;
            a.running = true;
            a.rate_limited = false;
            a.limit_resets_at = None;
            // Starting a turn is the answer to a spending-limit hold.
            a.budget_hold = None;
            a.last_activity_at = now_ms();
        });
        true
    }

    /// Ends the turn. Returns the next queued prompt if there is one (the caller
    /// should start it immediately).
    pub fn turn_finished(&self, outcome: TurnOutcome) -> Option<Prompt> {
        self.finish_turn(None, None, outcome, false)
    }

    /// `turn_finished` reported by the process of `generation`: ignored if that
    /// process was retired meanwhile (checked atomically with the turn state).
    pub fn turn_finished_by(&self, generation: u64, outcome: TurnOutcome) -> Option<Prompt> {
        self.finish_turn(Some(generation), None, outcome, false)
    }

    /// `turn_finished_by` for the task that sent the prompt with `token`: it can
    /// only end its own turn. A task whose process died can report that late, after
    /// the exit handler has already ended the turn and the user's next message has
    /// started one on the same (dead) process; that report must not fail the new turn.
    pub fn turn_finished_for(
        &self,
        generation: u64,
        token: u64,
        outcome: TurnOutcome,
    ) -> Option<Prompt> {
        self.finish_turn(Some(generation), Some(token), outcome, false)
    }

    /// The process of `generation` went away under the turn with `token` (`None`:
    /// whichever turn is running). The turn fails, and if the agent produced nothing
    /// for it, its prompt may never have arrived, so it goes back to the front of the
    /// queue, on hold, rather than being lost.
    pub fn turn_lost_with_process(
        &self,
        generation: u64,
        token: Option<u64>,
        msg: String,
        requeue_unheard: bool,
    ) {
        self.finish_turn(
            Some(generation),
            token,
            TurnOutcome::Failed(msg),
            requeue_unheard,
        );
        // `begin_turn` can have set "running" after the exit was handled: a dead
        // process can't be running.
        self.with_current_generation(generation, || {
            self.update_agent(|a| {
                a.running = false;
                a.sandbox_active = None;
            })
        });
    }

    /// At a turn boundary: the spending limit the agent must wait at, if one is hit.
    /// Read before the turn state is locked (it looks at every agent's spend).
    fn budget_gate(&self, outcome: &TurnOutcome) -> Option<crate::budget::BudgetHold> {
        if matches!(outcome, TurnOutcome::Failed(_) | TurnOutcome::Cancelled) {
            return None;
        }
        let completed = matches!(
            outcome,
            TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
        );
        self.core.upgrade()?.budget_gate(&self.agent_id, completed)
    }

    /// The "compact automatically" line, the agent's context use and whether it offers
    /// `/compact`; None unless the turn completed normally and the setting is on.
    #[allow(clippy::type_complexity)]
    fn auto_compact_inputs(
        &self,
        outcome: &TurnOutcome,
    ) -> Option<(Option<u8>, Option<i64>, Option<i64>, bool)> {
        if !matches!(
            outcome,
            TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
        ) {
            return None;
        }
        let core = self.core.upgrade()?;
        let pct = core.settings().ok()?.auto_compact_percent?;
        let a = core.agent(&self.agent_id).ok()?;
        let has = a.available_commands.iter().any(|c| c.name == "compact");
        Some((Some(pct), a.context_used, a.context_size, has))
    }

    fn finish_turn(
        &self,
        generation: Option<u64>,
        token: Option<u64>,
        outcome: TurnOutcome,
        requeue_unheard: bool,
    ) -> Option<Prompt> {
        let hold = self.budget_gate(&outcome);
        let auto_compact = self.auto_compact_inputs(&outcome);
        let mut compacting: Option<u32> = None;
        // The queue id of the message `next` came from, kept if it goes back.
        let mut next_id: Option<String> = None;
        let mut requeued = false;
        let stale: Vec<String>;
        let dropped: usize;
        let mut next: Option<Prompt>;
        let summary;
        let launches: Vec<(WorkflowLaunch, bool)>;
        let tasks: Vec<crate::background::TaskLaunch>;
        let finish_epoch: u64;
        let turn_tree: Option<String>;
        let was_automatic;
        {
            let mut st = self.st.lock();
            if !st.turn_active
                || generation.is_some_and(|g| g != st.generation)
                || token.is_some_and(|t| t != st.turn_epoch)
            {
                return None;
            }
            was_automatic = st.turn_automatic;
            // A turn that ended because we stopped the process wasn't a failure.
            if st.exit_intent != ExitIntent::None
                && matches!(outcome, TurnOutcome::Failed(_) | TurnOutcome::Cancelled)
            {
                let intent = st.exit_intent;
                drop(st);
                self.end_turn_early_for(generation, intent);
                return None;
            }
            self.flush_locked(&mut st);
            self.end_stream_locked(&mut st);
            stale = st.pending_permissions.iter().cloned().collect();
            let advance_on_cancel = std::mem::take(&mut st.advance_on_cancel);
            let completed = matches!(
                outcome,
                TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
            );
            // Computed now, from this turn's items (the next turn clears them).
            summary = completed.then(|| self.turn_summary_locked(&st)).flatten();
            launches = if completed {
                crate::workflow::recent_launches(st.items.values(), st.turn_started_at, now_ms())
            } else {
                Vec::new()
            };
            tasks = if completed {
                crate::background::launches(st.items.values(), st.up_at, now_ms())
            } else {
                Vec::new()
            };
            turn_tree = st.turn_tree.take();
            // Messages sent into the turn that it never read: the user stopped it, or they
            // run next.
            let stopped = matches!(outcome, TurnOutcome::Cancelled)
                && (st.cancel_requested || advance_on_cancel);
            self.sweep_steers_locked(&mut st, stopped);
            let normal = !matches!(outcome, TurnOutcome::Failed(_) | TurnOutcome::Cancelled);
            // Nothing more runs on a process that is being taken down (a stop that landed as
            // the turn finished): the queue goes on hold instead.
            let advance = st.exit_intent == ExitIntent::None
                && (normal || (matches!(outcome, TurnOutcome::Cancelled) && advance_on_cancel));
            // A spending limit stops the queue from carrying on (the messages stay queued).
            next = if advance && !st.queue_paused && hold.is_none() {
                st.queue.pop_front().map(|(id, p)| {
                    next_id = Some(id);
                    p
                })
            } else {
                None
            };
            // Between turns only: a finished turn with room to carry on may first compact.
            if advance && !st.queue_paused && hold.is_none() {
                if let Some((pct, used, size, has)) = auto_compact {
                    compacting = crate::token_saver::auto_compact_due(
                        pct,
                        used,
                        size,
                        has,
                        &mut st.compact_armed,
                    );
                }
            }
            if compacting.is_some() {
                let compact = Prompt {
                    text: "/compact".into(),
                    attachments: Vec::new(),
                    token: 0,
                };
                if let Some(queued) = next.replace(compact) {
                    let id = next_id
                        .take()
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                    st.queue.push_front((id, queued));
                }
                // Not `next_automatic`: that marks the resume after a rate limit (its own note and
                // limit handling). The notice below says where this `/compact` came from.
            }
            // Nothing from the agent after the user's message: it may never have got it. Our own
            // `/compact` is not the user's message: it is never put back in their queue.
            let ours = std::mem::take(&mut st.turn_compacting);
            let unheard = st
                .turn_prompt
                .take()
                .filter(|(_, seq)| *seq == st.seq && !ours)
                .map(|(p, _)| p);
            // This turn is over either way; its token is spent.
            finish_epoch = Self::next_token_locked(&mut st);
            if next.is_none() {
                st.turn_active = false;
                dropped = Self::pause_queue_locked(&mut st);
            } else {
                dropped = 0;
            }
            // Decided under the same lock as the turn's end, so it is always the
            // prompt of the turn that just ended, and only once.
            if requeue_unheard && next.is_none() {
                if let Some(prompt) = unheard {
                    st.queue
                        .push_front((uuid::Uuid::new_v4().to_string(), prompt));
                    st.queue_paused = true;
                    requeued = true;
                }
            }
        }
        for id in &stale {
            self.cancel_pending(id);
        }
        if matches!(
            outcome,
            TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
        ) {
            if let Some(core) = self.core.upgrade() {
                core.budget_turn_done(&self.agent_id);
            }
        }
        // What the finished turn did comes before whatever runs next.
        match &outcome {
            TurnOutcome::CompletedWithNote(note) => self.notice(NoticeLevel::Warn, note.clone()),
            TurnOutcome::Refused => self.notice(
                NoticeLevel::Warn,
                "The model declined to continue this request.",
            ),
            _ => {}
        }
        if let Some((files, tool_calls, commands, duration_ms, cost0, tokens0)) = summary {
            let (cost, tokens) = self
                .agent_snapshot()
                .map(|a| (a.cost_usd, a.tokens_used))
                .unwrap_or_default();
            let tool_files = files.clone();
            let id = self.push(ItemBody::TurnSummary {
                duration_ms,
                files,
                tool_calls,
                commands,
                cost_usd: (cost - cost0).max(0.0),
                tokens: (tokens - tokens0).max(0),
            });
            // Files changed through shell commands never show up as edit calls, so
            // the folder itself is compared with how it was when the turn began.
            if let (Some(tree), Some(core), Ok(rt)) = (
                turn_tree,
                self.core.upgrade(),
                tokio::runtime::Handle::try_current(),
            ) {
                let agent_id = self.agent_id.clone();
                rt.spawn(async move {
                    core.refine_turn_summary(&agent_id, &id, &tree, tool_files)
                        .await;
                });
            }
        }
        if let Some(mut next) = next {
            // Advance to the queued prompt, unless a stop got in meanwhile.
            let started = {
                let mut st = self.st.lock();
                if st.turn_active
                    && st.turn_epoch == finish_epoch
                    && st.exit_intent == ExitIntent::None
                {
                    st.ext.remove("__plan__");
                    next.token = Self::next_token_locked(&mut st);
                    // Said only once it really starts (a stop in between drops it).
                    if let Some(pct) = compacting {
                        self.push_locked(
                            &mut st,
                            ItemBody::Notice {
                                level: NoticeLevel::Info,
                                text: format!(
                                    "Compacting automatically: the context is {pct}% full"
                                ),
                                resend: None,
                            },
                        );
                    }
                    self.record_prompt_locked(&mut st, &next);
                    st.turn_compacting = compacting.is_some();
                    true
                } else {
                    false
                }
            };
            if started {
                self.publish_queue();
                return Some(next);
            }
            // Stopped in between: keep the message, on hold, at the front.
            {
                let mut st = self.st.lock();
                if compacting.is_some() {
                    // Our own compaction is dropped; the message it was ahead of is already queued.
                    st.compact_armed = true;
                } else {
                    let id = next_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                    st.queue.push_front((id, next));
                }
                st.queue_paused = true;
            }
            self.publish_queue();
            return None;
        }
        if dropped > 0 {
            self.notice(NoticeLevel::Info, paused_notice(dropped));
        }
        if dropped > 0 || requeued {
            self.publish_queue();
        }
        // Not if a message was sent since the turn ended: it already answered the hold.
        let held = match (hold, self.core.upgrade()) {
            (Some(hold), Some(core)) => core.budget_hold_agent_if(&self.agent_id, hold, || {
                let st = self.st.lock();
                !st.turn_active && st.turn_epoch == finish_epoch
            }),
            _ => false,
        };
        // The agent is idle now: helpers merge into it, or it merges into its main.
        if let (Some(core), Ok(rt)) = (self.core.upgrade(), tokio::runtime::Handle::try_current()) {
            let id = self.agent_id.clone();
            let completed = matches!(
                outcome,
                TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
            );
            if completed {
                // Its own task: a slow sign-in check never holds up what follows the turn.
                let (core, id) = (core.clone(), id.clone());
                rt.spawn(async move { core.recheck_account_after_turn(&id).await });
            }
            rt.spawn(async move {
                core.on_turn_idle(&id).await;
                core.refresh_account_usage_for_agent(&id).await;
                if completed && !held {
                    core.maybe_run_auto_review(&id).await;
                }
            });
        }
        // Any end but a usage limit closes the wait for one (a failed resume that hits the limit
        // again is handled below, as part of the same episode).
        if !matches!(&outcome, TurnOutcome::Failed(m) if is_rate_limit(m)) {
            if let Some(core) = self.core.upgrade() {
                core.limit_wait_ended(&self.agent_id);
            }
        }
        match &outcome {
            TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_) => {
                let agent = self.update_agent_settled(|a, active| {
                    if !active {
                        a.status = AgentStatus::Idle;
                    }
                    a.unread = true;
                    a.last_activity_at = now_ms();
                });
                // A workflow, command or helper the agent launched may outlive its turn: then the alert says so
                // instead of reading as "everything is done", and still says what the agent did.
                let said = agent.and_then(|a| a.last_message);
                let body = match self
                    .core
                    .upgrade()
                    .and_then(|core| core.turn_end_note(&self.agent_id, &launches, &tasks))
                {
                    Some(note) => crate::workflow::turn_end_alert_body(&note, said.as_deref()),
                    None => said.unwrap_or_else(|| "Finished".into()),
                };
                // A held agent already asked for you; "finished" on top would be noise.
                if hold.is_none() {
                    self.attention(AttentionReason::Done, body, None);
                }
            }
            TurnOutcome::Cancelled => {
                self.notice(NoticeLevel::Info, "Turn cancelled");
                self.update_agent_settled(|a, active| {
                    if !active {
                        a.status = AgentStatus::Idle;
                    }
                });
            }
            TurnOutcome::Refused => {
                self.update_agent_settled(|a, active| {
                    if !active {
                        a.status = AgentStatus::Idle;
                    }
                    a.unread = true;
                });
            }
            TurnOutcome::Failed(msg) => {
                self.notice(NoticeLevel::Error, msg.clone());
                if requeued {
                    self.notice(
                        NoticeLevel::Info,
                        "The agent exited before answering. Your message is back in the queue in case it never arrived; send it again to retry.",
                    );
                }
                let limited = is_rate_limit(msg);
                self.update_agent_settled(|a, active| {
                    if !active {
                        a.status = AgentStatus::Error;
                        a.rate_limited = limited;
                    }
                    a.unread = true;
                });
                if limited {
                    if let Some(core) = self.core.upgrade() {
                        core.limit_hit(&self.agent_id, msg, was_automatic);
                        if let Ok(rt) = tokio::runtime::Handle::try_current() {
                            let id = self.agent_id.clone();
                            rt.spawn(async move { core.on_rate_limited(&id).await });
                        }
                    }
                }
                self.attention(
                    AttentionReason::Error,
                    msg.chars().take(200).collect(),
                    None,
                );
            }
        }
        None
    }

    /// The "review" of a turn that did real work (tool calls): files, steps,
    /// commands, duration and the cost/tokens baseline. Pure Q&A turns return
    /// None so the timeline doesn't fill with empty summaries. Only the agent's
    /// own steps count; a sub-agent's tool calls and commands are part of the
    /// sub-agent call that ran them (its files still count as edited).
    #[allow(clippy::type_complexity)]
    fn turn_summary_locked(&self, st: &CtxState) -> Option<(Vec<String>, i64, i64, i64, f64, i64)> {
        let mut files: Vec<String> = Vec::new();
        let (mut tool_calls, mut commands) = (0i64, 0i64);
        let mut items: Vec<&TimelineItem> = st.items.values().collect();
        items.sort_by_key(|i| i.seq);
        for item in items {
            if let ItemBody::ToolCall {
                tool_kind,
                status,
                locations,
                diffs,
                parent_tool_call_id,
                ..
            } = &item.body
            {
                if parent_tool_call_id.is_none() {
                    tool_calls += 1;
                    if *tool_kind == ToolKind::Execute {
                        commands += 1;
                    }
                }
                let edited = matches!(
                    tool_kind,
                    ToolKind::Edit | ToolKind::Delete | ToolKind::Move
                );
                if edited && *status == ToolStatus::Completed {
                    for p in locations.iter().chain(diffs.iter().map(|d| &d.path)) {
                        if !files.contains(p) {
                            files.push(p.clone());
                        }
                    }
                }
            }
        }
        if tool_calls == 0 {
            return None;
        }
        Some((
            files,
            tool_calls,
            commands,
            now_ms() - st.turn_started_at,
            st.turn_cost_start,
            st.turn_tokens_start,
        ))
    }

    /// Ends a running turn because the user stopped the agent (or the app is
    /// shutting down). Same result no matter which event notices first.
    pub fn end_turn_early(&self, intent: ExitIntent) {
        self.end_turn_early_for(None, intent);
    }

    /// `end_turn_early` on behalf of the process of `generation` (ignored if it was
    /// retired meanwhile — a newer turn must not be ended by an old process).
    fn end_turn_early_for(&self, generation: Option<u64>, intent: ExitIntent) {
        let _settling = self.settle.lock();
        let (stale, dropped) = {
            let mut st = self.st.lock();
            if generation.is_some_and(|g| g != st.generation) {
                return;
            }
            // The stopped turn already ended and the user's next message started a new one
            // while the old process went away: that one isn't being stopped.
            if st.turn_active
                && st.exit_intent != ExitIntent::None
                && st.turn_epoch != st.exit_epoch
            {
                return;
            }
            if !st.turn_active {
                // Nothing running, but a request can still be open (an MCP form that
                // arrived between turns): whoever asked is gone.
                drop(st);
                self.cancel_all_pending();
                return;
            }
            self.flush_locked(&mut st);
            st.turn_active = false;
            Self::next_token_locked(&mut st);
            self.end_stream_locked(&mut st);
            // On a shutdown they stay waiting to be read: the next start puts them back.
            if intent == ExitIntent::Shutdown {
                st.steers.clear();
            } else {
                self.sweep_steers_locked(&mut st, true);
            }
            let dropped = Self::pause_queue_locked(&mut st);
            (
                st.pending_permissions.iter().cloned().collect::<Vec<_>>(),
                dropped,
            )
        };
        // Final status first: resolving the approvals below must not flash "idle",
        // and a concurrent stop that finds the turn already ended sees it settled.
        let status = match intent {
            ExitIntent::Shutdown => AgentStatus::Interrupted,
            _ => AgentStatus::Stopped,
        };
        self.update_agent_settled(|a, active| {
            if !active {
                a.status = status;
            }
            a.pending_permissions = 0;
            if dropped > 0 {
                a.queue_paused = true;
            }
        });
        for id in stale {
            self.cancel_pending(&id);
        }
        if dropped > 0 {
            self.publish_queue();
        }
        if intent != ExitIntent::Shutdown {
            if dropped > 0 {
                self.notice(NoticeLevel::Info, paused_notice(dropped));
            }
            self.notice(NoticeLevel::Info, "Agent stopped");
            // A stopped agent is idle like one whose turn finished: a helper that was waiting
            // for it merges now.
            if let (Some(core), Ok(rt)) =
                (self.core.upgrade(), tokio::runtime::Handle::try_current())
            {
                let id = self.agent_id.clone();
                rt.spawn(async move { core.on_turn_idle(&id).await });
            }
        }
    }

    /// The adapter process for `generation` went away.
    pub fn process_exited(&self, generation: u64, detail: String) {
        // Like any event of the process: not to be interleaved with its retirement.
        let _gate = self.gate.lock();
        let (current, intent, busy, starting, cancelled, was_up) = {
            let mut st = self.st.lock();
            if st.replaying == Some(generation) {
                st.replaying = None;
            }
            let current = st.generation == generation;
            let starting = current && st.starting;
            if starting {
                st.starting = false;
            }
            let cancelled = st.cancelled_start == Some(generation);
            let was_up = st.up_generation == generation;
            (
                current,
                st.exit_intent,
                st.turn_active,
                starting,
                cancelled,
                was_up,
            )
        };
        if let Some(core) = self.core.upgrade() {
            core.driver_exited(&self.agent_id);
        }
        // A newer process owns the agent now; this exit is old news.
        if !current {
            return;
        }
        self.update_agent(|a| {
            a.running = false;
            a.sandbox_active = None;
        });
        // Starting: the starter sees the failed handshake and reports it.
        // Cancelled mid-start (Stop, cancel, "send now"): killing it was the point;
        // whoever cancelled settles the turn (the exit can land after the starter
        // has already given up, so `starting` alone doesn't cover it).
        if starting || cancelled {
            return;
        }
        match intent {
            ExitIntent::None if busy => {
                let mut msg = "The agent process exited unexpectedly.".to_string();
                if !detail.trim().is_empty() {
                    msg.push_str("\n\n");
                    msg.push_str(detail.trim());
                }
                // A process that died before producing anything for the turn may
                // never have got the message: it goes back on hold in the queue rather
                // than being lost (only if the process had come up: a start that never
                // got that far is retried from the timeline, and briefed, so queueing
                // it too would run it twice).
                self.finish_turn(Some(generation), None, TurnOutcome::Failed(msg), was_up);
                // `begin_turn` can have raced the exit handler and set this again.
                self.update_agent(|a| {
                    a.running = false;
                    a.sandbox_active = None;
                });
            }
            ExitIntent::Stop | ExitIntent::Shutdown => {
                self.end_turn_early_for(Some(generation), intent)
            }
            ExitIntent::None => {
                // Idle: nothing was lost, but say so instead of failing silently later.
                self.cancel_all_pending();
                self.notice(
                    NoticeLevel::Info,
                    "The agent process exited; it will restart with your next message.",
                );
            }
        }
    }

    // ---- agent-level metadata ----------------------------------------------

    fn touch_preview(&self, _: Option<()>) {
        let preview = {
            let st = self.st.lock();
            st.stream.as_ref().and_then(|(id, kind)| {
                (*kind == StreamKind::Message)
                    .then(|| st.items.get(id))
                    .flatten()
                    .and_then(|i| match &i.body {
                        ItemBody::AgentMessage { text, .. } => Some(preview_of(text)),
                        _ => None,
                    })
            })
        };
        if let Some(p) = preview {
            if let Some(core) = self.core.upgrade() {
                core.set_preview_quiet(&self.agent_id, p);
            }
        }
    }

    /// Context window use and cost. `cost_usd` is the running total the current
    /// process reports; the agent's cost is the sum over all its processes
    /// (each starts counting from zero).
    pub fn usage(
        &self,
        context_used: Option<i64>,
        context_size: Option<i64>,
        cost_usd: Option<f64>,
    ) {
        // Fast path: nothing to update when context hasn't changed and no cost arrived.
        if cost_usd.is_none() {
            let Some(agent) = self.agent_snapshot() else {
                return;
            };
            if context_used.is_none_or(|v| agent.context_used == Some(v))
                && context_size.is_none_or(|v| agent.context_size == Some(v))
            {
                return;
            }
        }
        // Lock order matches `update_agent_settled` (`agents` -> `st`) so concurrent
        // cost updates compute exact deltas without double-counting or regressing totals.
        let mut cost_delta = 0.0;
        self.update_agent_if(|a| {
            let mut changed = false;
            if context_used.is_some() && a.context_used != context_used {
                a.context_used = context_used;
                changed = true;
            }
            if context_size.is_some() && a.context_size != context_size {
                a.context_size = context_size;
                changed = true;
            }
            if let Some(c) = cost_usd {
                let mut st = self.st.lock();
                if st.cost_gen != st.generation {
                    st.cost_gen = st.generation;
                    st.cost_base = a.cost_usd;
                    st.cost_last = 0.0;
                }
                if c < st.cost_last {
                    // The process restarted its count; keep what it had reported.
                    st.cost_base += st.cost_last;
                }
                st.cost_last = c;
                let total = st.cost_base + c;
                if total > a.cost_usd + 1e-12 {
                    cost_delta = total - a.cost_usd;
                    a.cost_usd = total;
                    changed = true;
                }
            }
            changed
        });
        if cost_delta > 0.0 {
            if let Some(core) = self.core.upgrade() {
                core.budget_observe(&self.agent_id, cost_delta, 0.0);
            }
        }
    }

    pub fn add_tokens(&self, tokens: i64) {
        if tokens != 0 {
            self.update_agent(|a| a.tokens_used += tokens);
            self.budget_tokens(tokens);
        }
    }

    /// The runtime's running token total for its conversation. A total that goes down
    /// started over (a fresh thread after a restart, a switched account): what came
    /// before is kept, so the agent's count never shrinks and nothing is counted twice
    /// toward the spending limits.
    pub fn set_tokens(&self, total: i64) {
        let mut delta = 0i64;
        self.update_agent_if(|a| {
            let mut st = self.st.lock();
            let st = &mut *st;
            let tokens = running_tokens(
                &mut st.tokens_base,
                &mut st.tokens_last,
                a.tokens_used,
                total,
            );
            if tokens > a.tokens_used {
                delta = tokens - a.tokens_used;
                a.tokens_used = tokens;
            }
            delta > 0
        });
        if delta > 0 {
            self.budget_tokens(delta);
        }
    }

    /// Counts a token increase toward the spending limits.
    fn budget_tokens(&self, delta: i64) {
        if let (true, Some(core)) = (delta > 0, self.core.upgrade()) {
            core.budget_observe(&self.agent_id, 0.0, delta as f64);
        }
    }

    pub fn set_title_suggestion(&self, title: &str) {
        if let Some(core) = self.core.upgrade() {
            core.suggest_title(&self.agent_id, title);
        }
    }

    pub fn account_usage(&self, usage: AccountUsage) {
        if let Some(core) = self.core.upgrade() {
            core.set_agent_account_usage(&self.agent_id, usage);
        }
    }

    pub fn set_commands(&self, commands: Vec<SlashCommand>) {
        self.update_agent(|a| a.available_commands = commands);
    }

    /// Whether the running agent takes messages into its current turn.
    pub fn set_steerable(&self, steerable: bool) {
        self.update_agent(|a| a.steerable = steerable);
    }

    /// The pickers the agent shows now.
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.core
            .upgrade()
            .and_then(|c| c.agent(&self.agent_id).ok())
            .map(|a| a.config_options)
            .unwrap_or_default()
    }

    pub fn set_config_options(&self, options: Vec<ConfigOption>) {
        self.update_agent(|a| a.config_options = options);
    }

    pub fn set_config_value(&self, option_id: &str, value: &str) {
        self.update_agent(|a| {
            if let Some(o) = a.config_options.iter_mut().find(|o| o.id == option_id) {
                o.current_value = value.to_string();
            }
        });
    }
}

/// Everything about a tool call except its output, for "did only the output
/// grow?" checks.
type ToolShape = (
    String,
    ToolKind,
    ToolStatus,
    usize,
    usize,
    usize,
    bool,
    bool,
);

/// The turn summary's file list: the files the agent's edit calls named, plus those
/// found changed on disk (absolute paths), without listing a file twice.
pub(crate) fn merge_changed_files(tool_files: &[String], changed: &[String]) -> Vec<String> {
    let mut out = tool_files.to_vec();
    for f in changed {
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

fn tool_shape(b: &ItemBody) -> Option<ToolShape> {
    match b {
        ItemBody::ToolCall {
            title,
            tool_kind,
            status,
            locations,
            diffs,
            images,
            command,
            subagent,
            parent_tool_call_id,
            ..
        } => Some((
            format!("{title}\u{0}{}", command.as_deref().unwrap_or("")),
            *tool_kind,
            *status,
            locations.len(),
            diffs.len(),
            images.len(),
            subagent.is_some(),
            parent_tool_call_id.is_some(),
        )),
        _ => None,
    }
}

/// The agent's token count after a runtime reported `total` for its conversation; `old`
/// is the agent's count so far. `base` and `last` carry what earlier totals added up to.
fn running_tokens(base: &mut i64, last: &mut Option<i64>, old: i64, total: i64) -> i64 {
    let total = total.max(0);
    match *last {
        // First total this run: carry on from what the agent already had (the thread
        // may count from zero or from where it left off; either way, never go back).
        None => *base = old.saturating_sub(total).max(0),
        // The count started over: keep what the previous one reached.
        Some(prev) if total < prev => *base = base.saturating_add(prev),
        Some(_) => {}
    }
    *last = Some(total);
    base.saturating_add(total)
}

fn paused_notice(n: usize) -> String {
    if n == 1 {
        "1 queued message is on hold. Send it, edit it or remove it from the queue above the composer.".into()
    } else {
        format!("{n} queued messages are on hold. Send, edit or remove them from the queue above the composer.")
    }
}

/// Heuristic for "this account hit its usage/rate limit" across providers.
pub fn is_rate_limit(msg: &str) -> bool {
    let m = msg.to_lowercase();
    [
        "rate limit",
        "rate_limit",
        "ratelimit",
        "rate-limited",
        "usage limit",
        "too many requests",
        "status 429",
        "status: 429",
        "status code 429",
        "code 429",
        "error 429",
        "http 429",
        "429 too many",
        "exceeded your current quota",
        "insufficient_quota",
        "quota exceeded",
        "resource_exhausted",
        "resource exhausted",
        "hit your limit",
        "reached your limit",
        "limit reached",
        "out of credits",
        "credit balance is too low",
        "insufficient credits",
        "insufficient balance",
    ]
    .iter()
    .any(|p| m.contains(p))
}

fn truncate_output(output: &mut String) {
    if output.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !output.is_char_boundary(cut) {
            cut -= 1;
        }
        output.truncate(cut);
        output.push_str("\n… (output truncated)");
    }
}

pub fn preview_of(text: &str) -> String {
    // Whitespace-collapsed, reading only as much of `text` as the preview needs
    // (this runs on every streamed chunk of long messages).
    const MAX: usize = 160;
    let mut flat = String::new();
    let mut count = 0;
    'words: for word in text.split_whitespace() {
        if count > 0 {
            flat.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count > MAX {
                break 'words;
            }
            flat.push(c);
            count += 1;
        }
    }
    if count > MAX {
        let s: String = flat.chars().take(MAX - 3).collect();
        format!("{s}…")
    } else {
        flat
    }
}

/// The option that allows a request once (else for the session), for approvals Kvistcode
/// answers itself while an agent runs without asking.
pub fn auto_allow_option(options: &[PermissionOption]) -> Option<String> {
    [
        PermissionOptionKind::AllowOnce,
        PermissionOptionKind::AllowAlways,
    ]
    .iter()
    .find_map(|kind| options.iter().find(|o| o.kind == *kind))
    .map(|o| o.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_matches_full_flatten() {
        let reference = |text: &str| {
            let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if flat.chars().count() > 160 {
                let s: String = flat.chars().take(157).collect();
                format!("{s}…")
            } else {
                flat
            }
        };
        let long_word = "x".repeat(400);
        let cases = [
            String::new(),
            "  hello \n\n world  ".to_string(),
            "a".repeat(160),
            "a".repeat(161),
            format!("{} b", "a".repeat(159)),
            format!("{} b", "a".repeat(160)),
            format!("{} bc", "a".repeat(158)),
            long_word,
            "héllo wörld 🎉 ".repeat(40),
        ];
        for case in &cases {
            assert_eq!(preview_of(case), reference(case), "{case:?}");
        }
    }

    fn ctx() -> AgentCtx {
        AgentCtx::new(WeakCore::dangling(), "agent".into(), 0)
    }

    /// Starts the turn of a freshly submitted prompt.
    fn run(ctx: &AgentCtx, text: &str) -> Prompt {
        let p = ctx.submit_prompt(text, vec![]).expect("runs now");
        assert!(ctx.begin_turn(p.token));
        p
    }

    #[test]
    fn a_start_can_be_called_off_before_its_process_exists() {
        let ctx = Arc::new(ctx());
        assert!(!ctx.request_cancel_start());
        let preparing = ctx.begin_prepare();
        assert!(!ctx.prepare_cancelled());
        assert!(ctx.request_cancel_start());
        assert!(ctx.prepare_cancelled());
        // The process was spawned at that very moment: it counts as called off too.
        let generation = ctx.begin_start();
        assert!(ctx.start_cancelled(generation));
        ctx.end_start(generation);
        // Up: from here on Stop has a process to shut down.
        assert!(!ctx.request_cancel_start());
        drop(preparing);
        // The next start isn't affected.
        let _preparing = ctx.begin_prepare();
        assert!(!ctx.prepare_cancelled());
        assert!(!ctx.start_cancelled(ctx.begin_start()));
    }

    /// The CI failure: stop, then a new prompt is accepted before the killed
    /// process's exit is processed. That late exit must not end the new turn.
    #[test]
    fn late_exit_of_a_stopped_process_is_ignored() {
        let ctx = ctx();
        let old = ctx.begin_start();
        ctx.end_start(old);
        run(&ctx, "one");

        // stop_agent: settle immediately and retire the old process.
        ctx.set_exit_intent(ExitIntent::Stop);
        ctx.end_turn_early(ExitIntent::Stop);
        ctx.retire_generation(old);
        assert!(!ctx.is_turn_active());

        // New prompt accepted before the new process registers…
        let two = ctx.submit_prompt("two", vec![]).unwrap();
        // …and only now does the old process's exit arrive.
        ctx.process_exited(old, String::new());
        assert!(ctx.is_turn_active(), "the late exit ended the new turn");
        assert!(!ctx.is_current(old));

        // The new process is unaffected by the old generation.
        let new = ctx.begin_start();
        assert!(ctx.is_current(new));
        ctx.end_start(new);
        assert!(ctx.begin_turn(two.token));
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        assert!(!ctx.is_turn_active());
    }

    /// A retired process's late "stopped/failed" report must not end the new turn.
    #[test]
    fn stale_report_from_a_retired_process_is_ignored() {
        let ctx = ctx();
        let old = ctx.begin_start();
        ctx.end_start(old);
        run(&ctx, "one");
        ctx.set_exit_intent(ExitIntent::Stop);
        ctx.end_turn_early(ExitIntent::Stop);
        ctx.retire_generation(old);
        assert!(ctx.submit_prompt("two", vec![]).is_some());
        assert!(ctx
            .turn_finished_by(old, TurnOutcome::Failed("agent process exited".into()))
            .is_none());
        ctx.process_exited(old, String::new());
        assert!(ctx.is_turn_active(), "the old process ended the new turn");
    }

    /// Kinds of the timeline items, oldest first.
    fn kinds(ctx: &AgentCtx) -> Vec<String> {
        let st = ctx.st.lock();
        let mut items: Vec<_> = st.items.values().collect();
        items.sort_by_key(|i| i.seq);
        items
            .iter()
            .map(|i| match &i.body {
                ItemBody::UserMessage { text, .. } => format!("user: {text}"),
                b => b.kind_str().to_string(),
            })
            .collect()
    }

    /// The flaky-CI race, forced: an event of the old process has passed the
    /// "still current" check and is being applied when Stop retires it and the next
    /// prompt is accepted. Retiring must wait for that event, so it lands before the
    /// new user message, never after it.
    #[test]
    fn retire_waits_for_the_event_being_applied() {
        use std::sync::mpsc;
        let ctx = Arc::new(ctx());
        let old = ctx.begin_start();
        ctx.end_start(old);
        run(&ctx, "one");
        ctx.set_exit_intent(ExitIntent::Stop);
        ctx.end_turn_early(ExitIntent::Stop);

        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let handler = {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                ctx.with_current_generation(old, || {
                    started_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                    ctx.append_text(StreamKind::Thought, None, "late");
                })
            })
        };
        started_rx.recv().unwrap();
        let stopper = {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                ctx.retire_generation(old);
                ctx.submit_prompt("two", vec![]).expect("runs now");
            })
        };
        // The stopper can't get past the event that is mid-application.
        std::thread::sleep(Duration::from_millis(150));
        assert!(!stopper.is_finished(), "retire did not wait for the event");
        go_tx.send(()).unwrap();
        assert_eq!(handler.join().unwrap(), Some(()));
        stopper.join().unwrap();

        assert_eq!(kinds(&ctx), ["notice", "thought", "user: two"]);
        // Anything the old process reports from here on is dropped untouched.
        let ran = ctx.with_current_generation(old, || {
            ctx.append_text(StreamKind::Thought, None, "later");
        });
        assert_eq!(ran, None);
        assert_eq!(kinds(&ctx), ["notice", "thought", "user: two"]);
    }

    fn queued_texts(ctx: &AgentCtx) -> Vec<String> {
        ctx.st
            .lock()
            .queue
            .iter()
            .map(|(_, p)| p.text.clone())
            .collect()
    }

    /// The known residual of the crash race: the dead process's two reporters (its
    /// exit handler and the task waiting on the prompt) both fail the turn. The
    /// second, late one must not fail the turn the user's next message started on
    /// the same process generation.
    #[test]
    fn late_prompt_failure_does_not_fail_the_next_turn() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        ctx.mark_up(g);
        let one = run(&ctx, "one");
        // The exit handler gets there first and fails the turn.
        ctx.process_exited(g, String::new());
        assert!(!ctx.is_turn_active());
        // The user types again; it starts a turn (the old process isn't replaced yet).
        let two = ctx.submit_prompt("two", vec![]).expect("runs now");
        assert!(ctx.begin_turn(two.token));
        // The first prompt's task now reports its failure.
        ctx.turn_lost_with_process(g, Some(one.token), "session/prompt failed".into(), true);
        assert!(ctx.is_turn_active(), "a stale report ended the new turn");
        assert_eq!(ctx.active_turn(), Some(two.token));
        // "one" was never answered: it waits in the queue (it runs after "two"), once.
        assert_eq!(queued_texts(&ctx), ["one"]);
    }

    /// A process that dies under a turn before saying anything may never have got the
    /// message: it is kept, on hold, exactly once however the death is noticed.
    #[test]
    fn unanswered_prompt_is_kept_once_when_its_process_dies() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        ctx.mark_up(g);
        let p = run(&ctx, "hello");
        // The task waiting on the prompt notices first, then the exit handler.
        ctx.turn_lost_with_process(
            g,
            Some(p.token),
            "writing to agent: Broken pipe".into(),
            true,
        );
        ctx.process_exited(g, String::new());
        assert_eq!(queued_texts(&ctx), ["hello"]);
        assert!(!ctx.is_turn_active());

        // An agent that had already answered something is not asked again.
        let g2 = ctx.begin_start();
        ctx.end_start(g2);
        ctx.mark_up(g2);
        ctx.clear_queue();
        let p = run(&ctx, "again");
        ctx.append_text(StreamKind::Message, None, "partial");
        ctx.turn_lost_with_process(g2, Some(p.token), "gone".into(), true);
        assert!(queued_texts(&ctx).is_empty());
    }

    /// A message sent into the turn isn't an answer from the agent: the turn's own message
    /// is still unheard when the process dies, and both are kept in order.
    #[test]
    fn a_message_sent_into_the_turn_does_not_hide_an_unheard_prompt() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        ctx.mark_up(g);
        let first = run(&ctx, "first");
        let more = Prompt {
            text: "more".into(),
            attachments: vec![],
            token: 0,
        };
        let key = ctx.begin_steer(&more);
        ctx.record_steered(key, &more);
        ctx.turn_lost_with_process(g, Some(first.token), "gone".into(), true);
        assert_eq!(queued_texts(&ctx), ["first", "more"]);
        assert!(ctx.st.lock().queue_paused);
    }

    /// Stop lands just as the turn ends by itself: the queue must not start its next message
    /// on the process that is being taken down.
    #[test]
    fn a_stop_as_the_turn_finishes_holds_the_queue() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        ctx.mark_up(g);
        run(&ctx, "one");
        assert!(ctx.submit_prompt("two", vec![]).is_none());
        ctx.set_exit_intent(ExitIntent::Stop);
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        assert!(!ctx.is_turn_active());
        assert_eq!(queued_texts(&ctx), ["two"]);
        assert!(ctx.st.lock().queue_paused);
    }

    /// A message on its way into a turn the user stops waits on hold; one whose turn ended
    /// by itself is sent the normal way.
    #[test]
    fn a_dropped_steer_says_whether_the_user_stopped_the_turn() {
        let more = Prompt {
            text: "more".into(),
            attachments: vec![],
            token: 0,
        };
        let ctx = ctx();
        run(&ctx, "one");
        let key = ctx.begin_steer(&more);
        ctx.note_cancel();
        assert!(ctx.turn_finished(TurnOutcome::Cancelled).is_none());
        assert!(ctx.steer_dropped(key));

        run(&ctx, "two");
        let key = ctx.begin_steer(&more);
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        assert!(!ctx.steer_dropped(key));
    }

    /// A process that never finished starting is retried from the timeline; its
    /// prompt must not also be queued.
    #[test]
    fn prompt_of_a_process_that_never_came_up_is_not_queued() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        run(&ctx, "hello");
        ctx.process_exited(g, String::new());
        assert!(queued_texts(&ctx).is_empty());
    }

    /// An exit during the handshake is reported by the starter, not here.
    #[test]
    fn exit_while_starting_does_not_end_the_turn() {
        let ctx = ctx();
        assert!(ctx.submit_prompt("hi", vec![]).is_some());
        let g = ctx.begin_start();
        ctx.process_exited(g, "boom".into());
        assert!(ctx.is_turn_active(), "fail_start owns this report");
    }

    /// Stopping is idempotent: the second path to notice it does nothing.
    #[test]
    fn stop_settles_exactly_once() {
        let ctx = ctx();
        let g = ctx.begin_start();
        ctx.end_start(g);
        run(&ctx, "hi");
        ctx.set_exit_intent(ExitIntent::Stop);
        ctx.end_turn_early(ExitIntent::Stop);
        // The prompt task's failure and the exit both arrive afterwards.
        assert!(ctx
            .turn_finished(TurnOutcome::Failed("agent process exited".into()))
            .is_none());
        ctx.process_exited(g, String::new());
        assert!(!ctx.is_turn_active());
    }

    /// H1: a prompt parked while its process starts must not run after Stop, even
    /// if another prompt was sent (and started) in between.
    #[test]
    fn stop_invalidates_a_prompt_waiting_to_start() {
        let ctx = ctx();
        let a = ctx.submit_prompt("A", vec![]).unwrap();
        ctx.end_turn_early(ExitIntent::Stop);
        let b = ctx.submit_prompt("B", vec![]).unwrap();
        assert!(!ctx.prompt_is_current(a.token));
        assert!(!ctx.begin_turn(a.token), "the stopped prompt ran");
        assert!(ctx.begin_turn(b.token));
        assert!(!ctx.begin_turn(b.token), "a turn begins once");
    }

    /// M7: "send now" that loses the race to a normal finish must not make a
    /// later cancel advance the queue.
    #[test]
    fn advance_on_cancel_does_not_outlive_its_turn() {
        let ctx = ctx();
        run(&ctx, "one");
        assert!(ctx.submit_prompt("queued", vec![]).is_none());
        let id = ctx.st.lock().queue[0].0.clone();
        assert!(matches!(ctx.send_queued_now(&id, true), Some((None, true))));
        // The turn completes on its own before the cancel lands: head runs.
        let next = ctx.turn_finished(TurnOutcome::Completed).expect("advances");
        assert!(ctx.begin_turn(next.token));
        assert!(ctx.submit_prompt("later", vec![]).is_none());
        // A plain cancel of this turn must leave "later" queued (paused).
        assert!(ctx.turn_finished(TurnOutcome::Cancelled).is_none());
        assert_eq!(ctx.st.lock().queue.len(), 1);
        assert!(ctx.st.lock().queue_paused);
    }

    /// M1/L2: a turn cancelled before its driver started it can still advance.
    #[test]
    fn cancel_before_begin_advances_with_send_now() {
        let ctx = ctx();
        let first = ctx.submit_prompt("first", vec![]).unwrap();
        assert!(ctx.submit_prompt("second", vec![]).is_none());
        let id = ctx.st.lock().queue[0].0.clone();
        ctx.send_queued_now(&id, true);
        assert!(ctx.turn_pending());
        let next = ctx
            .turn_finished(TurnOutcome::Cancelled)
            .expect("runs next");
        assert_eq!(next.text, "second");
        assert!(!ctx.begin_turn(first.token));
        assert!(ctx.begin_turn(next.token));
    }

    /// "Send now" without `interrupt` never stops the turn: the message just moves to
    /// the front, and nothing advances on a later cancel.
    #[test]
    fn send_now_without_interrupt_only_reorders() {
        let ctx = ctx();
        run(&ctx, "one");
        assert!(ctx.submit_prompt("a", vec![]).is_none());
        assert!(ctx.submit_prompt("b", vec![]).is_none());
        let b = ctx.st.lock().queue[1].0.clone();
        assert!(matches!(
            ctx.send_queued_now(&b, false),
            Some((None, false))
        ));
        let texts: Vec<String> = ctx
            .st
            .lock()
            .queue
            .iter()
            .map(|(_, p)| p.text.clone())
            .collect();
        assert_eq!(texts, ["b", "a"]);
        assert!(!ctx.st.lock().advance_on_cancel);
        // The turn ends: the moved message runs first.
        let next = ctx.turn_finished(TurnOutcome::Completed).expect("advances");
        assert_eq!(next.text, "b");
    }

    /// A turn that ends in an error keeps what was queued (paused), in order.
    #[test]
    fn queue_survives_a_failed_turn() {
        let ctx = ctx();
        run(&ctx, "one");
        assert!(ctx.submit_prompt("a", vec![]).is_none());
        assert!(ctx.submit_prompt("b", vec![]).is_none());
        assert!(ctx
            .turn_finished(TurnOutcome::Failed("boom".into()))
            .is_none());
        let texts: Vec<String> = ctx
            .st
            .lock()
            .queue
            .iter()
            .map(|(_, p)| p.text.clone())
            .collect();
        assert_eq!(texts, ["a", "b"]);
        assert!(ctx.st.lock().queue_paused);
        let next = ctx.resume_queue().expect("resuming runs the head");
        assert_eq!(next.text, "a");
    }

    #[test]
    fn resume_and_clear_queue() {
        let ctx = ctx();
        run(&ctx, "one");
        ctx.submit_prompt("two", vec![]);
        ctx.submit_prompt("three", vec![]);
        assert!(ctx.turn_finished(TurnOutcome::Cancelled).is_none());
        assert!(ctx.st.lock().queue_paused);
        let next = ctx.resume_queue().expect("head runs");
        assert_eq!(next.text, "two");
        assert!(ctx.begin_turn(next.token));
        assert_eq!(ctx.clear_queue(), 1);
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
    }

    /// The agent can reply to an answer and end the turn before the write that
    /// carried the answer returns; the answer must still be recorded as answered.
    #[test]
    fn an_answer_being_written_survives_the_turn_ending() {
        let ctx = ctx();
        run(&ctx, "one");
        ctx.permission_requested("p1", "x".into(), None, None, vec![], vec![]);
        let answering = ctx.begin_answer("p1").expect("pending");
        assert!(ctx.begin_answer("p1").is_none(), "answered once");
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        ctx.permission_resolved("p1", "yes");
        drop(answering);
        let resolution = ctx.st.lock().items.values().find_map(|i| match &i.body {
            ItemBody::Permission { resolution, .. } => Some(resolution.clone()),
            _ => None,
        });
        assert_eq!(resolution, Some(Some("yes".to_string())));

        // A failed write: cancellable again, and cancelled now as its turn is over.
        run(&ctx, "two");
        ctx.permission_requested("p2", "y".into(), None, None, vec![], vec![]);
        let answering = ctx.begin_answer("p2").expect("pending");
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        assert!(ctx.st.lock().pending_permissions.contains("p2"));
        drop(answering);
        assert!(ctx.st.lock().pending_permissions.is_empty());
    }

    /// L1: per-turn bookkeeping is dropped when a new turn begins.
    #[test]
    fn bookkeeping_is_freed_between_turns() {
        let ctx = ctx();
        run(&ctx, "one");
        ctx.append_text(StreamKind::Message, None, "hello");
        ctx.tool_call("t1", |_| {});
        ctx.append_tool_output("t1", "out");
        ctx.tool_call("t1", |b| {
            if let ItemBody::ToolCall { status, .. } = b {
                *status = ToolStatus::Completed;
            }
        });
        ctx.permission_requested("p1", "x".into(), None, None, vec![], vec![]);
        ctx.permission_resolved("p1", "yes");
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        run(&ctx, "two");
        let st = ctx.st.lock();
        assert!(st.lens.is_empty());
        assert!(st.ext.is_empty(), "{:?}", st.ext);
        assert!(st.items.is_empty());
    }

    /// A tool call still running when the next turn begins stays one row: its later
    /// reports (which carry only what changed) update it instead of starting an
    /// untitled second one.
    #[test]
    fn a_tool_still_running_carries_over_into_the_next_turn() {
        let ctx = ctx();
        run(&ctx, "one");
        ctx.tool_call("t1", |b| {
            if let ItemBody::ToolCall {
                title,
                tool_kind,
                command,
                ..
            } = b
            {
                *title = "sleep 600".into();
                *tool_kind = ToolKind::Execute;
                *command = Some("sleep 600".into());
            }
        });
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        run(&ctx, "two");
        ctx.tool_call("t1", |b| {
            if let ItemBody::ToolCall { status, output, .. } = b {
                *status = ToolStatus::Completed;
                *output = "done".into();
            }
        });
        let st = ctx.st.lock();
        let calls: Vec<_> = st
            .items
            .values()
            .filter_map(|i| match &i.body {
                ItemBody::ToolCall { title, status, .. } => Some((title.clone(), *status)),
                _ => None,
            })
            .collect();
        assert_eq!(
            calls,
            vec![("sleep 600".to_string(), ToolStatus::Completed)]
        );
    }

    /// M2: the finished turn's summary and notes come before the queued prompt
    /// it advances to.
    #[test]
    fn summary_comes_before_the_next_queued_prompt() {
        let ctx = ctx();
        run(&ctx, "one");
        ctx.tool_call("t1", |b| {
            if let ItemBody::ToolCall { status, .. } = b {
                *status = ToolStatus::Completed;
            }
        });
        assert!(ctx.submit_prompt("two", vec![]).is_none());
        let next = ctx
            .turn_finished(TurnOutcome::CompletedWithNote("max tokens".into()))
            .expect("advances");
        let st = ctx.st.lock();
        let mut items: Vec<&TimelineItem> = st.items.values().collect();
        items.sort_by_key(|i| i.seq);
        let kinds: Vec<&str> = items.iter().map(|i| i.body.kind_str()).collect();
        assert_eq!(
            kinds,
            ["tool_call", "notice", "turn_summary", "user_message"]
        );
        drop(st);
        assert!(ctx.begin_turn(next.token));
    }

    /// A tool output that was rewritten (not just appended to) is sent whole.
    #[test]
    fn rewritten_tool_output_is_not_sent_as_a_tail_delta() {
        let set = |text: &'static str| {
            move |b: &mut ItemBody| {
                if let ItemBody::ToolCall { output, .. } = b {
                    *output = text.to_string();
                }
            }
        };
        let has_delta = |ctx: &AgentCtx| {
            let st = ctx.st.lock();
            let id = st.ext.get("t1").cloned().unwrap();
            st.lens.contains_key(&(id, LenField::Output))
        };
        let ctx = ctx();
        run(&ctx, "one");
        let wait = || std::thread::sleep(Duration::from_millis(120));
        ctx.tool_call("t1", set("abcd"));
        wait();
        ctx.tool_call("t1", set("abcdef")); // sent whole (it was held back)
        ctx.tool_call("t1", set("abcdefg"));
        assert!(has_delta(&ctx), "an append is a delta");
        let ctx = ctx_after_run();
        ctx.tool_call("t1", set("abcd"));
        wait();
        ctx.tool_call("t1", set("abcde"));
        ctx.tool_call("t1", set("wxyzuvw"));
        assert!(!has_delta(&ctx), "a rewrite must send the full item");
    }

    fn ctx_after_run() -> AgentCtx {
        let c = ctx();
        run(&c, "one");
        c
    }

    #[test]
    fn rate_limit_phrasings() {
        assert!(is_rate_limit("Credit balance is too low"));
        assert!(is_rate_limit("RESOURCE_EXHAUSTED: quota"));
        assert!(!is_rate_limit("Exited with status (429) in file.rs:429"));
    }

    struct NullSink;
    impl crate::EventSink for NullSink {
        fn emit(&self, _: KvistcodeEvent) {}
    }

    /// Two Codex items stream interleaved. A flush while the first is the stream item
    /// stores it as a draft; when the stream moves to the second the first must still
    /// end up stored in full and searchable.
    #[test]
    fn an_item_the_stream_leaves_is_stored_in_full() {
        let data = crate::testutil::scratch("stream-switch");
        let core = crate::Core::open(data, std::sync::Arc::new(NullSink)).unwrap();
        let ctx = AgentCtx::new(core.weak(), "agent".into(), 0);
        ctx.append_text(StreamKind::Message, Some("a"), "alpha");
        ctx.append_text(StreamKind::Message, Some("b"), "beta");
        ctx.append_text(StreamKind::Message, Some("a"), " first");
        std::thread::sleep(STREAM_FLUSH_EVERY + Duration::from_millis(100));
        // Flushes while A streams: A is saved as a draft.
        ctx.append_text(StreamKind::Message, Some("a"), " second");
        assert!(core.db().search("second").unwrap().is_empty());
        ctx.append_text(StreamKind::Message, Some("b"), " more");
        assert_eq!(core.db().search("second").unwrap().len(), 1);
    }

    /// Codex reports a running total per thread. A fresh thread (after a restart that
    /// couldn't resume, or a switched account) counts from zero again: the agent's
    /// count must not drop, and the climb back must not be counted twice.
    #[test]
    fn a_running_token_total_that_starts_over_keeps_what_came_before() {
        let (mut base, mut last) = (0, None);
        let mut agent = 0;
        for total in [1_000, 5_000, 9_000] {
            agent = running_tokens(&mut base, &mut last, agent, total);
        }
        assert_eq!(agent, 9_000);
        // A new thread: 300 tokens in, the agent is 300 further on.
        agent = running_tokens(&mut base, &mut last, agent, 300);
        assert_eq!(agent, 9_300);
        agent = running_tokens(&mut base, &mut last, agent, 2_000);
        assert_eq!(agent, 11_000);

        // After an app restart the first total is either a resumed thread's (where it
        // left off, or a bit more) or a fresh one's; never lower than before.
        let (mut base, mut last) = (0, None);
        assert_eq!(running_tokens(&mut base, &mut last, 11_000, 11_500), 11_500);
        assert_eq!(running_tokens(&mut base, &mut last, 11_500, 12_000), 12_000);
        let (mut base, mut last) = (0, None);
        assert_eq!(running_tokens(&mut base, &mut last, 11_000, 400), 11_000);
        assert_eq!(running_tokens(&mut base, &mut last, 11_000, 1_400), 12_000);
    }

    /// Kvistcode's own "continue" never lets a queue on hold run, and is dropped (not
    /// queued) when the user already started a turn.
    #[test]
    fn an_internal_prompt_keeps_the_queue_on_hold_and_never_queues() {
        let ctx = ctx();
        ctx.restore_queue(vec![StoredPrompt {
            id: "q".into(),
            text: "held".into(),
            attachments: vec![],
        }]);
        let p = ctx.submit_internal_prompt("continue").expect("runs now");
        assert!(ctx.begin_turn(p.token));
        assert!(ctx.st.lock().queue_paused, "still on hold");
        assert!(ctx.submit_internal_prompt("continue again").is_none());
        assert_eq!(ctx.st.lock().queue.len(), 1, "dropped, not queued");
        assert!(ctx.turn_finished(TurnOutcome::Completed).is_none());
        assert_eq!(ctx.st.lock().queue[0].1.text, "held");
    }

    /// A "continue" the user asked for (or after an account switch) lets a queue on hold
    /// run after it, and is dropped (not queued) when a turn is already running.
    #[test]
    fn a_continue_prompt_releases_the_held_queue() {
        let ctx = ctx();
        ctx.restore_queue(vec![StoredPrompt {
            id: "q".into(),
            text: "held".into(),
            attachments: vec![],
        }]);
        assert!(ctx.st.lock().queue_paused);
        let p = ctx.submit_continue_prompt("continue").expect("runs now");
        assert!(ctx.begin_turn(p.token));
        assert!(!ctx.st.lock().queue_paused, "no longer on hold");
        assert!(ctx.submit_continue_prompt("continue again").is_none());
        assert_eq!(ctx.st.lock().queue.len(), 1, "dropped, not queued");
        let next = ctx
            .turn_finished(TurnOutcome::Completed)
            .expect("the held message runs next");
        assert_eq!(next.text, "held");
    }

    /// "Send now" with interrupt on a turn whose driver hasn't started it yet: starting it
    /// must not forget the interrupt, so the cancel still moves on to the message.
    #[test]
    fn send_now_survives_the_turn_starting() {
        let ctx = ctx();
        let first = ctx.submit_prompt("first", vec![]).unwrap();
        assert!(ctx.submit_prompt("second", vec![]).is_none());
        let id = ctx.st.lock().queue[0].0.clone();
        assert!(matches!(ctx.send_queued_now(&id, true), Some((None, true))));
        assert!(ctx.begin_turn(first.token));
        let next = ctx
            .turn_finished(TurnOutcome::Cancelled)
            .expect("the cancel moves on to the message");
        assert_eq!(next.text, "second");
    }

    #[test]
    fn submit_interrupt_prompt_advances_after_cancel_instead_of_pausing_queue() {
        let ctx = ctx();
        let first = ctx.submit_prompt("first", vec![]).unwrap();
        assert!(ctx.begin_turn(first.token));
        assert!(matches!(
            ctx.submit_interrupt_prompt("urgent", vec![]),
            (None, true)
        ));
        let next = ctx
            .turn_finished(TurnOutcome::Cancelled)
            .expect("interrupt prompt runs immediately after cancel");
        assert_eq!(next.text, "urgent");
        assert!(!ctx.st.lock().queue_paused);
    }

    #[test]
    fn append_tool_output_caps_oversized_single_delta() {
        let ctx = ctx();
        ctx.tool_call("t1", |b| {
            if let ItemBody::ToolCall { title, .. } = b {
                *title = "Run cmd".into();
            }
        });
        let huge = "x".repeat(MAX_OUTPUT * 2);
        ctx.append_tool_output("t1", &huge);
        let Some(ItemBody::ToolCall { output, .. }) = ctx.tool_call_body("t1") else {
            panic!("expected tool call");
        };
        assert!(output.len() <= MAX_OUTPUT + 64, "len={}", output.len());
        assert!(output.ends_with("output truncated)"));
    }
}
