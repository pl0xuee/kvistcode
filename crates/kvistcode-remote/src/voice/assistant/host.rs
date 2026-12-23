//! Executes the assistant's tools against the running app, through the same `Core`
//! calls the UI uses, so they behave exactly like clicking.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kvistcode_core::worktree_hooks::WorktreeSetupStatus;
use kvistcode_core::{
    Account, Agent, AgentStatus, BusySend, ConfigOption, Core, CreateAgentRequest, CustomAgent,
    ItemBody, NoticeLevel, Provider, QuestionField, TimelineItem, ToolStatus, VoiceAgentMode,
};
use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::pr_status::PrCache;

use super::news::{self, Feed, Kind, SideAnswer};
use super::session::{
    ActionLog, News, PendingAction, ToolFuture, ToolHost, ToolOutcome, VaEvent, VaSink,
};
use super::tools::{
    self, basename, clean, ending, project_key, AgentRef, Choice, Listing, Numbering, OpenView,
    OrderKey, QueueAction, Resolved, StartOptions, ToolCall, When,
};
use super::undo::{self, Undo, UndoLog};

/// Highlighted text handed to the model is cut to this many characters.
const MAX_SELECTION_CHARS: usize = 500;
/// A voice-started agent with the same project and prompt inside this window is the
/// same request retried (a tool timeout makes the model ask again), not a new one.
const DUPLICATE_WINDOW: Duration = Duration::from_secs(120);
/// The same message to the same agent this soon is a retry, whatever was said in between.
const RESEND_WINDOW: Duration = Duration::from_secs(10);
/// How long a stop may take before the answer is "it is stopping".
const STOP_WAIT: Duration = Duration::from_secs(3);
/// How long to wait for a started agent to say which model it runs, when one was asked for.
const MODEL_WAIT: Duration = Duration::from_secs(5);
/// Pull requests and git are asked at most this long for a project's status.
const STATUS_WAIT: Duration = Duration::from_secs(4);
/// The part of a timeline the tools read: its last turn or so.
const RECENT_ITEMS: usize = 300;
/// Longest message or plan of one agent handed to the model.
const MAX_MESSAGE_CHARS: usize = 1200;
/// Lists stop here, so the whole result stays under `tools::MAX_RESULT_CHARS`.
const MAX_LIST_CHARS: usize = 5000;
/// Actions that only show something: "undo" doesn't mean them.
const SHOWS_ONLY: &[&str] = &["open", "request_approval_review"];
/// Waiting messages listed of one agent.
const MAX_QUEUE_ROWS: usize = 8;
/// Actions that give an agent work: its news is then the user's own.
const GIVES_WORK: &[&str] = &[
    "start_agent",
    "send_message",
    "answer_question",
    "follow_up_on",
    "run_review",
    "worktree_setup",
    "hand_off",
    "start_helper",
    "run_automation",
    "start_from_work",
];
/// How long a spending limit or a queued message takes to show after a start or a message.
const SETTLE_WAIT: Duration = Duration::from_millis(400);
/// How often the agent is looked at while waiting for one of these.
const LOOK_AGAIN: Duration = Duration::from_millis(80);
/// Longest answer to a side question told to the user.
const MAX_SIDE_ANSWER: usize = 900;

/// What the tools remember from one session to the next, while Kvistcode runs.
#[derive(Default)]
pub struct HostMemory {
    /// What "agent 2" and "project 3" mean: the last lists given to the model.
    pub numbers: Mutex<Numbering>,
    /// What "message 2" means: the waiting messages of an agent as last given to the model.
    queues: Mutex<HashMap<String, Listing>>,
    /// What can be taken back (the panel has an Undo button for it).
    pub undo: Mutex<UndoLog>,
    /// Numbers of automations and backlog cards, and what `work.rs` started lately.
    pub work: Mutex<super::work::WorkMemory>,
    /// (request, when, agent id) of the agents started lately.
    pub(super) recent: Mutex<Vec<(String, Instant, String)>>,
    /// Requests whose agent is being created right now.
    starting: Mutex<HashSet<String>>,
    /// Agents the user started or gave work by voice.
    mine: Mutex<HashSet<String>>,
    /// Agents the user was told about, and their last activity at the time.
    mentioned: Mutex<HashMap<String, i64>>,
}

impl HostMemory {
    /// The conversation is forgotten: numbers and "that" mean nothing any more. What the user
    /// started stays theirs, and a start under way keeps its protection against a repeat.
    pub fn clear(&self) {
        *self.numbers.lock() = Numbering::default();
        self.queues.lock().clear();
        *self.undo.lock() = UndoLog::default();
        *self.work.lock() = Default::default();
        self.recent.lock().clear();
        self.mentioned.lock().clear();
    }

    /// The user gave this agent work by voice: its news may be said aloud.
    pub fn mark_mine(&self, agent_id: &str) {
        self.mine.lock().insert(agent_id.to_string());
    }
}

/// What belongs to one turn of the user.
#[derive(Default)]
struct Turn {
    /// Turns so far.
    count: u64,
    /// The agent on screen when they began to speak, or that was opened for them since.
    focus: Option<String>,
    /// Agent and text of the messages sent, in which turn and when.
    sent: Vec<(String, u64, Instant)>,
    /// Questions the model has read, and in which turn it first did.
    read_out: HashMap<String, u64>,
    /// Agents whose result is in the reply being spoken, and their last activity.
    reading: Vec<(String, i64)>,
    /// The turn in which "undo that" met a failed action: nothing more is undone in it.
    ask_first: Option<u64>,
}

#[derive(Clone)]
pub struct KvistcodeTools {
    /// The host's pull request cache.
    pub(super) pr: PrCache,
    pub(super) core: Core,
    sink: Arc<dyn VaSink>,
    /// What the window shows, as last reported by the UI.
    pub(super) screen: Arc<Mutex<super::ScreenContext>>,
    turn: Arc<Mutex<Turn>>,
    /// What the agents did in the background (shared with the app, which feeds it).
    pub(super) news: Arc<Mutex<Feed>>,
    /// What outlives the session (shared with the app).
    pub(super) memory: Arc<HostMemory>,
}

impl KvistcodeTools {
    pub fn new(
        pr: PrCache,
        core: Core,
        sink: Arc<dyn VaSink>,
        screen: Arc<Mutex<super::ScreenContext>>,
        news: Arc<Mutex<Feed>>,
        memory: Arc<HostMemory>,
    ) -> Self {
        KvistcodeTools {
            pr,
            core,
            sink,
            screen,
            turn: Arc::default(),
            news,
            memory,
        }
    }
}

impl ToolHost for KvistcodeTools {
    fn call(&self, name: String, arguments: String) -> ToolFuture {
        let host = self.clone();
        Box::pin(async move {
            match tools::parse_call(&name, &arguments) {
                Err(e) => fail(&e),
                Ok(call) => {
                    let outcome = host.run(&name, call).await;
                    host.settle(outcome)
                }
            }
        })
    }

    fn timeout(&self, name: &str) -> Duration {
        match name {
            // A worktree and a fetch come first.
            "start_agent" => Duration::from_secs(120),
            // It may start the agent's process.
            "change_agent" => Duration::from_secs(75),
            "send_message" | "manage_queue" => Duration::from_secs(40),
            _ => super::work::timeout(name).unwrap_or(super::session::TOOL_TIMEOUT),
        }
    }

    fn news_note(&self, may_speak: bool) -> Option<News> {
        let now = Instant::now();
        let (opening, answer) = {
            let mut news = self.news.lock();
            let opening = news.take_opening();
            let answer = may_speak.then(|| news.take_side_answer()).flatten();
            if !opening && answer.is_none() && !news.ready(now, may_speak) {
                return None;
            }
            (opening, answer)
        };
        if let Some(a) = answer {
            if opening {
                self.news.lock().open_again();
            }
            return Some(self.side_answer_note(&a));
        }
        let ordered = self.ordered_agents().ok()?;
        if opening {
            let count = |f: fn(u8) -> bool| ordered.iter().filter(|a| f(order_rank(a))).count();
            let text = news::start_note(count(|r| r < 4), count(|r| r == 4))?;
            return Some(News {
                text,
                data: None,
                say: false,
            });
        }
        let focus = self.live_screen_agent();
        let speak_up = self
            .core
            .settings()
            .map(|s| s.voice_assistant.speak_up)
            .unwrap_or_default();
        let mine = self.memory.mine.lock().clone();
        let (due, say) = self.news.lock().due(
            now,
            may_speak,
            focus.as_deref(),
            |id, kind| {
                ordered
                    .iter()
                    .find(|a| a.id == id)
                    .is_some_and(|a| still_so(a, kind))
            },
            |id, kind| kind.speaks(speak_up, mine.contains(id)),
        )?;
        // Numbers the model already has stay as they are, even once stale: renewing the list
        // here would quietly give numbers it remembers (and was told to list again for) to
        // other agents. With no list yet, the numbers are the order the user sees, as
        // `agent_by_number` uses. An agent it has no number for is not guessed.
        if !self.memory.numbers.lock().agents.is_set() {
            self.number_agents(&ordered);
        }
        let rows = self.news_rows(due, &ordered);
        if say {
            self.mention(rows.iter().map(|(a, _)| a));
        }
        let items: Vec<_> = rows
            .into_iter()
            .map(|(a, kind)| (self.agent_number(&a.id), kind))
            .collect();
        (!items.is_empty()).then(|| News {
            text: news::note_text(&items, say),
            data: None,
            say,
        })
    }

    fn turn_started(&self) {
        let focus = self.live_screen_agent();
        let mut turn = self.turn.lock();
        turn.count += 1;
        turn.focus = focus;
        // A reply that was cut off wasn't heard.
        turn.reading.clear();
    }

    fn reply_spoken(&self) {
        let heard = std::mem::take(&mut self.turn.lock().reading);
        for (id, activity) in heard {
            // It did something since: that is not read yet.
            if self
                .core
                .agent(&id)
                .is_ok_and(|a| a.unread && a.last_activity_at == activity)
            {
                if let Err(e) = self.core.mark_read(&id) {
                    tracing::warn!("could not mark an agent read: {e:#}");
                }
            }
        }
    }
}

/// Whether news of `a` still holds when it is passed on.
fn still_so(a: &Agent, kind: Kind) -> bool {
    match kind {
        Kind::NeedsYou => waits(a),
        Kind::Errored | Kind::RateLimited => a.rate_limited || a.status == AgentStatus::Error,
        Kind::Finished | Kind::TurnOnly => !a.status.is_busy(),
        Kind::Resumed => a.status.is_busy(),
    }
}

/// The agent can't go on without the user: an approval, a question or a spending limit.
fn waits(a: &Agent) -> bool {
    a.pending_permissions > 0
        || a.status == AgentStatus::NeedsPermission
        || a.budget_hold.is_some()
        || needs_trust(a)
}

/// The id of an agent started from this exact request within [`DUPLICATE_WINDOW`].
pub fn find_duplicate(
    recent: &mut Vec<(String, Instant, String)>,
    key: &str,
    now: Instant,
) -> Option<String> {
    recent.retain(|(_, at, _)| now.duration_since(*at) < DUPLICATE_WINDOW);
    recent
        .iter()
        .find(|(k, _, _)| k == key)
        .map(|(_, _, id)| id.clone())
}

pub(super) fn ok(data: Value) -> ToolOutcome {
    ToolOutcome {
        output: tools::wrap_data(data),
        action: None,
        pending: None,
    }
}

pub(super) fn fail(msg: &str) -> ToolOutcome {
    ToolOutcome::error(msg)
}

/// A side effect the user must confirm on screen before it runs.
pub(super) fn propose(kind: &str, summary: String, run: ToolFuture) -> ToolOutcome {
    ToolOutcome {
        output: String::new(),
        action: None,
        pending: Some(PendingAction {
            kind: kind.into(),
            summary,
            run,
            always_confirm: false,
        }),
    }
}

pub(super) fn done(
    data: Value,
    kind: &str,
    summary: String,
    agent_id: Option<String>,
) -> ToolOutcome {
    ToolOutcome {
        output: tools::wrap_data(data),
        action: Some(ActionLog {
            id: uuid::Uuid::new_v4().to_string(),
            kind: kind.into(),
            summary: clean(&summary, 160),
            agent_id,
            ok: true,
            detail: None,
            can_undo: false,
            undone: false,
        }),
        pending: None,
    }
}

/// An action that didn't work: the model gets the reason, and the panel a row that says so.
pub(super) fn failed(
    kind: &str,
    summary: String,
    msg: &str,
    agent_id: Option<String>,
) -> ToolOutcome {
    let mut out = done(Value::Null, kind, summary, agent_id);
    out.output = tools::wrap_error(msg);
    if let Some(a) = &mut out.action {
        a.ok = false;
        a.detail = Some(clean(msg, 300));
    }
    out
}

impl ToolOutcome {
    /// The whole text behind the action, for the panel to unfold.
    pub(super) fn with_detail(mut self, text: &str) -> Self {
        if let Some(a) = &mut self.action {
            a.detail = Some(clean(text, MAX_SHOWN_PROMPT));
        }
        self
    }

    /// The text of something that failed, under the reason, so it isn't lost.
    pub(super) fn with_more(mut self, text: &str) -> Self {
        if let Some(d) = self.action.as_mut().and_then(|a| a.detail.as_mut()) {
            d.push_str("\n\n");
            d.push_str(&clean(text, MAX_SHOWN_PROMPT));
        }
        self
    }
}

/// As many `rows` as fit in `max` characters, and how many were left out.
pub(super) fn fit(rows: Vec<Value>, max: usize) -> (Vec<Value>, usize) {
    let total = rows.len();
    let mut used = 0;
    let shown: Vec<Value> = rows
        .into_iter()
        .take_while(|r| {
            used += r.to_string().chars().count() + 1;
            used <= max
        })
        .collect();
    let left = total - shown.len();
    (shown, left)
}

/// Without what says nothing (null, 0, false, empty), so a list stays short.
fn terse(mut row: Value) -> Value {
    if let Value::Object(o) = &mut row {
        o.retain(|_, v| match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::Array(a) => !a.is_empty(),
            Value::String(s) => !s.is_empty(),
            Value::Object(_) => true,
        });
    }
    row
}

/// Makes one agent's details fit in `max` characters: first without what matters least, then
/// with shorter texts.
fn shorten(data: &mut Value, max: usize) {
    let long = |d: &Value| d.to_string().chars().count() > max;
    tools::sanitize(data, MAX_MESSAGE_CHARS + 100);
    for key in ["otherCommands", "filesChanged", "waitingMessages", "task"] {
        if !long(data) {
            return;
        }
        if let Some(o) = data.as_object_mut() {
            o.remove(key);
            o.insert("leftOut".into(), json!("Some details, to keep this short."));
        }
    }
    for text in [600, 300, 100] {
        if !long(data) {
            return;
        }
        tools::sanitize(data, text);
    }
}

/// Permission mode of the agents the assistant starts (`CreateAgentRequest`), unless the user
/// chose their own default for them (`VoiceAgentMode`).
pub const ASSISTANT_AGENT_MODE: &str = "ask";
/// Longest prompt or message shown on the confirmation card (and then sent).
const MAX_SHOWN_PROMPT: usize = 4000;

pub(super) fn provider_label(p: Provider) -> &'static str {
    match p {
        Provider::Claude => "Claude",
        Provider::Codex => "Codex",
        Provider::Grok => "Grok",
        Provider::Opencode => "OpenCode",
        Provider::Cursor => "Cursor",
        Provider::Gemini => "Gemini",
        Provider::Local => "Local",
        Provider::Custom => "Custom",
    }
}

/// Which of `names` the user's words mean. They heard no numbers for these, so "the second"
/// only counts when the name says so. `Err` is for the user: which `what` there are.
fn pick_named(names: &[&str], said: &str, what: &str) -> Result<usize, String> {
    let options: Vec<_> = names.iter().map(|n| (*n, *n)).collect();
    let words = tools::tokens(said);
    let has_a_word = |i: usize| tools::tokens(names[i]).iter().any(|w| words.contains(w));
    let several = match tools::choose(&options, said) {
        Choice::One(i) if has_a_word(i) => return Ok(i),
        Choice::None => false,
        _ => true,
    };
    let list = clean(&names.join(", "), 200);
    Err(if several {
        format!("Which {what}? Ask the user. There are: {list}.")
    } else {
        format!("There is no such {what}. There are: {list}. Ask the user which one.")
    })
}

/// The provider, account and custom agent a `start_agent` call means. `account` is an account's
/// name or words of it, or for a custom agent those of the custom agent. `Err` is for the user.
pub(super) fn pick_start(
    provider: &str,
    account: Option<&str>,
    accounts: &[Account],
    custom: &[CustomAgent],
) -> Result<(Provider, String, Option<String>), String> {
    let provider = Provider::parse(provider).unwrap_or(Provider::Claude);
    let mine: Vec<_> = accounts.iter().filter(|a| a.provider == provider).collect();
    let system = || mine.iter().find(|a| a.is_system).or(mine.first()).copied();
    if provider == Provider::Custom {
        let enabled: Vec<_> = custom.iter().filter(|c| c.enabled).collect();
        let names: Vec<_> = enabled.iter().map(|c| c.name.as_str()).collect();
        let def = match account {
            _ if enabled.is_empty() => None,
            Some(said) => Some(enabled[pick_named(&names, said, "custom agent")?]),
            None if enabled.len() == 1 => Some(enabled[0]),
            None => {
                return Err(format!(
                    "Which custom agent? Name one in account: {}.",
                    names.join(", ")
                ));
            }
        };
        let Some(def) = def else {
            return Err("No such custom agent is set up. Add one in Settings → Providers.".into());
        };
        let Some(chosen) = system() else {
            return Err("No custom agent account is set up.".into());
        };
        return Ok((provider, chosen.id.clone(), Some(def.id.clone())));
    }
    let chosen = match account {
        Some(said) if !mine.is_empty() => {
            let names: Vec<_> = mine.iter().map(|a| a.name.as_str()).collect();
            let what = format!("{} account", provider_label(provider));
            Some(mine[pick_named(&names, said, &what)?])
        }
        _ => system(),
    };
    match chosen {
        Some(a) => Ok((provider, a.id.clone(), None)),
        None => Err(format!(
            "No {} account is set up.",
            provider_label(provider)
        )),
    }
}

/// Why an agent wants the user, if it does. Mirrors the window's own `needsAttention`, so the
/// assistant and the sidebar agree; paused queued messages are one more reason.
pub fn needs_you(a: &Agent) -> Option<String> {
    if a.archived {
        return None;
    }
    if a.status == AgentStatus::NeedsPermission || a.pending_permissions > 0 {
        return Some(format!(
            "waiting for approval ({})",
            a.pending_permissions.max(1)
        ));
    }
    if needs_trust(a) {
        return Some("waiting for approval to run its worktree setup".into());
    }
    if a.budget_hold.is_some() {
        return Some("stopped at a spending limit".into());
    }
    if a.queue_paused && a.queued_prompts > 0 {
        return Some("queued messages paused".into());
    }
    // "Done" in triage dismisses the rest until the agent does something new.
    if a.acknowledged_at.is_some_and(|t| t >= a.last_activity_at) {
        return None;
    }
    if a.rate_limited {
        return Some("hit its rate limit".into());
    }
    if a.status == AgentStatus::Error {
        return Some("error".into());
    }
    if a.unread
        && matches!(
            a.status,
            AgentStatus::Idle | AgentStatus::Stopped | AgentStatus::Interrupted
        )
    {
        return Some("finished, not yet read".into());
    }
    None
}

/// For a helper agent: the main agent it works for, by its number in `listed` (when it is
/// in the list) and its title.
fn helper_of(a: &Agent, listed: &[Agent]) -> Option<Value> {
    let parent = a.parent_id.as_deref()?;
    let i = listed.iter().position(|x| x.id == parent)?;
    let number = (i < tools::MAX_LISTED_AGENTS).then_some(i + 1);
    Some(json!({ "number": number, "title": listed[i].title }))
}

/// Waiting for the user to trust the repo's worktree setup script.
fn needs_trust(a: &Agent) -> bool {
    a.worktree_setup
        .as_ref()
        .is_some_and(|w| w.status == WorktreeSetupStatus::NeedsTrust)
}

/// Where an agent sorts in the sidebar: 0..=4 it needs the user (most urgent first), 5 working,
/// 6 the rest. Mirrors the window's own `needsAttention`.
fn order_rank(a: &Agent) -> u8 {
    if a.pending_permissions > 0 || a.status == AgentStatus::NeedsPermission || needs_trust(a) {
        return 0;
    }
    if a.budget_hold.is_some() {
        return 1;
    }
    let dismissed = a.acknowledged_at.is_some_and(|t| t >= a.last_activity_at);
    if !dismissed {
        if a.rate_limited {
            return 2;
        }
        if a.status == AgentStatus::Error {
            return 3;
        }
        if a.unread
            && matches!(
                a.status,
                AgentStatus::Idle | AgentStatus::Stopped | AgentStatus::Interrupted
            )
        {
            return 4;
        }
    }
    if matches!(a.status, AgentStatus::Working | AgentStatus::Starting) {
        5
    } else {
        6
    }
}

/// Sub-agents still working: in-flight calls, plus background ones while the turn runs.
pub fn running_subagents(items: &[TimelineItem], agent_running: bool) -> usize {
    items
        .iter()
        .filter(|i| match &i.body {
            ItemBody::ToolCall {
                subagent: Some(s),
                status,
                ..
            } if !s.control => {
                matches!(status, ToolStatus::Pending | ToolStatus::InProgress)
                    || (s.background && agent_running)
            }
            _ => false,
        })
        .count()
}

pub(super) fn ago(now: i64, then: i64) -> String {
    let s = ((now - then) / 1000).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// How an account is paid for: "subscription", "api" (billed per token on a key) or "local" (free).
fn billing_mode(a: &kvistcode_core::Account) -> &'static str {
    if a.provider == kvistcode_core::Provider::Local {
        "local"
    } else if a.auth_kind == kvistcode_core::AuthKind::ApiKey {
        "api"
    } else {
        "subscription"
    }
}

/// Today's spend against the daily cost limit; `leftUsd` is null when no limit is set.
fn daily_budget(s: &kvistcode_core::budget::BudgetStatus) -> Value {
    let cents = |v: f64| (v * 100.0).round() / 100.0;
    let limit = s.daily_budget_usd.filter(|b| *b > 0.0);
    json!({
        "spentTodayUsd": cents(s.today_usd),
        "limitUsd": limit.map(cents),
        "leftUsd": limit.map(|b| cents((b - s.today_usd).max(0.0))),
    })
}

/// Said with the usage numbers so the model doesn't mistake the daily budget for a bill.
const USAGE_NOTE: &str = "Cost is the API-equivalent estimate; subscriptions are limited by the \
percent used, not by cost. dailyBudget counts every agent's usage at API prices, subscription agents \
included, so it is not what any key is billed; the assistant's own OpenAI spend is the month ledger \
(shown in the assistant panel). The remaining prepaid credit on an API key can't be read.";

/// "in 2 h" for a reset time (or "now" when it has passed).
fn ago_until(now: i64, at: i64) -> String {
    let s = ((at - now) / 1000).max(0);
    match s {
        0 => "now".into(),
        1..=3599 => format!("in {} min", (s + 59) / 60),
        3600..=86_399 => format!("in {} h", s / 3600),
        _ => format!("in {} days", s / 86_400),
    }
}

/// A start under way; dropped when it ended, however it did.
pub(super) struct Starting {
    memory: Arc<HostMemory>,
    key: String,
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.memory.starting.lock().remove(&self.key);
    }
}

fn still_starting() -> ToolOutcome {
    ok(json!({
        "started": false, "stillStarting": true,
        "note": "An identical request is starting this agent right now. Don't start it again; list_agents shows it in a moment."
    }))
}

/// What an agent may do on its own, for its permission mode.
fn access_words(mode: &str) -> &'static str {
    match mode {
        "ask" => "asks before acting",
        "full" => "full access, never asks",
        _ => "acts without asking",
    }
}

fn access_of(a: &Agent, default: &str) -> &'static str {
    access_words(a.permission_mode.as_deref().unwrap_or(default))
}

/// What keeps a new agent from beginning, if anything does.
pub(super) fn start_waits(a: &Agent) -> Option<String> {
    if let Some(h) = &a.budget_hold {
        return Some(format!("a spending limit ({})", limit_words(h)));
    }
    let setup = a.worktree_setup.as_ref()?;
    match setup.status {
        WorktreeSetupStatus::NeedsTrust => Some(
            "the user's approval of the project's setup script, on screen (request_approval_review opens it)".into(),
        ),
        WorktreeSetupStatus::Failed => Some("its worktree setup, which failed".into()),
        WorktreeSetupStatus::Running => None,
    }
}

/// "daily limit: 5.02 of 5 US dollars".
fn limit_words(h: &kvistcode_core::budget::BudgetHold) -> String {
    use kvistcode_core::budget::{BudgetMetric, BudgetScope};
    let scope = match h.scope {
        BudgetScope::Daily => "daily",
        BudgetScope::Project => "project",
        BudgetScope::Agent => "agent",
    };
    let (unit, round) = match h.metric {
        BudgetMetric::Cost => ("US dollars", 100.0),
        BudgetMetric::Tokens => ("tokens", 1.0),
        BudgetMetric::Turns => ("turns", 1.0),
    };
    let n = |v: f64| (v * round).round() / round;
    format!("{scope} limit: {} of {} {unit}", n(h.spent), n(h.cap))
}

/// Why a question can't be answered by voice.
fn on_screen_only(source: Option<&str>, fields: &[QuestionField]) -> Option<&'static str> {
    if fields.iter().any(|f| f.secret) {
        return Some(
            "It asks for something secret, so it is answered on screen only; request_approval_review opens it.",
        );
    }
    source.map(|_| {
        "A connected tool asks this, not the agent itself, so it is answered on screen only; request_approval_review opens it."
    })
}

fn is_model(o: &ConfigOption) -> bool {
    o.id == "model" || o.category.as_deref() == Some("model")
}

fn is_effort(o: &ConfigOption) -> bool {
    o.id.to_lowercase().contains("effort") || o.category.as_deref() == Some("thought_level")
}

/// The name of what the agent has now for an option.
fn option_now(a: &Agent, is_it: fn(&ConfigOption) -> bool) -> Option<String> {
    let o = a.config_options.iter().find(|o| is_it(o))?;
    let name = o.options.iter().find(|c| c.value == o.current_value);
    Some(name.map_or(&o.current_value, |c| &c.name).clone())
}

/// The value and name of the choice the user means, or the real choices to ask about.
fn pick_choice(o: &ConfigOption, said: &str) -> Result<(String, String), Box<ToolOutcome>> {
    let choices: Vec<(&str, &str)> = o
        .options
        .iter()
        .map(|c| (c.value.as_str(), c.name.as_str()))
        .collect();
    match tools::choose(&choices, said) {
        Choice::One(i) => Ok((o.options[i].value.clone(), o.options[i].name.clone())),
        _ => Err(Box::new(ok(json!({
            "changed": false,
            "why": format!("There is no clear match for that {}. Ask the user which one they mean.", clean(&o.name, 40).to_lowercase()),
            "choices": choices.iter().take(15).map(|(_, n)| n).collect::<Vec<_>>(),
        })))),
    }
}

/// The waiting message the user means: by number, by words, or the only one.
/// The waiting message the words mean. `told`: the ids of the waiting messages as the model was
/// last told them, if it was. Its numbers mean those: the queue moves on by itself.
fn pick_queued<'a>(
    a: &'a Agent,
    said: Option<&str>,
    told: Option<&Listing>,
) -> Result<&'a kvistcode_core::QueuedPrompt, &'static str> {
    const WHICH: &str = "Ask the user which waiting message they mean, then give its number.";
    let found = match said {
        None if a.queue.len() == 1 => a.queue.first(),
        None => None,
        Some(q) => match tools::parse_number(q, "message") {
            Some(n) => match told.map(|t| t.get(n, Instant::now())) {
                None => n.checked_sub(1).and_then(|i| a.queue.get(i)),
                Some(Ok(id)) => {
                    let still = a.queue.iter().find(|m| m.id == id);
                    return still.ok_or(
                        "Nothing was done: the message with that number isn't waiting any more. Say so. These wait now.",
                    );
                }
                Some(Err(_)) => None,
            },
            None => {
                let q = q.trim().to_lowercase();
                let mut hits = a
                    .queue
                    .iter()
                    .filter(|m| m.text.to_lowercase().contains(&q));
                match (hits.next(), hits.next()) {
                    (Some(one), None) => Some(one),
                    _ => None,
                }
            }
        },
    };
    found.ok_or(WHICH)
}

/// What became of waiting messages that were to go on: of `sent`, or without it of the whole
/// queue. `old`: what waited before. The state for the model, and how the action log begins
/// when it isn't simply done.
fn queue_state(
    a: &Agent,
    sent: Option<&kvistcode_core::QueuedPrompt>,
    old: &[kvistcode_core::QueuedPrompt],
) -> (&'static str, Option<&'static str>) {
    // One put back on hold has a new id.
    let waits = sent.is_none_or(|s| {
        a.queue
            .iter()
            .any(|q| q.id == s.id || (q.text == s.text && !old.iter().any(|o| o.id == q.id)))
    });
    if a.budget_hold.is_some() {
        (
            "on hold: the agent is at a spending limit, which only the user can lift on screen",
            Some("On hold at a spending limit for"),
        )
    } else if waits && a.queue_paused && !a.queue.is_empty() {
        (
            "on hold: the agent didn't take it and its queue is paused",
            Some("Still on hold for"),
        )
    } else if sent.is_none() {
        ("the queue goes on", None)
    } else if waits {
        (
            "next in line, not sent yet: it runs when the current turn ends",
            Some("Next in line for"),
        )
    } else {
        ("sent: the agent has it", None)
    }
}

fn queue_rows(a: &Agent) -> Vec<Value> {
    let row = |(i, q): (usize, &kvistcode_core::QueuedPrompt)| json!({ "number": i + 1, "text": clean(&q.text, 120) });
    let rows = a.queue.iter().enumerate().take(MAX_QUEUE_ROWS);
    rows.map(row).collect()
}

/// Why the agent is stuck, for the user to act on; `None` when it isn't. `items`: the end of
/// its timeline.
fn blocked_reason(a: &Agent, items: &[TimelineItem]) -> Option<Value> {
    if let Some(s) = &a.worktree_setup {
        return match s.status {
            WorktreeSetupStatus::NeedsTrust => Some(json!({
                "why": "It never started: the project's setup script waits for approval on screen (request_approval_review opens it).",
                "script": s.setup_command,
            })),
            WorktreeSetupStatus::Failed => Some(json!({
                "why": "It never started: setting up its worktree failed.",
                "error": s.error,
                "output": s.output.as_deref().map(|o| ending(o, 300)),
            })),
            WorktreeSetupStatus::Running => None,
        };
    }
    if let Some(h) = &a.budget_hold {
        return Some(json!({
            "why": "It stopped at a spending limit. Only the user can let it go on, on screen.",
            "limit": limit_words(h),
        }));
    }
    if a.rate_limited {
        use kvistcode_core::limit_resume::LimitResumeState;
        let resumes = a
            .limit_resume
            .as_ref()
            .is_some_and(|r| r.state == LimitResumeState::Waiting);
        return Some(json!({
            "why": "Its account hit its usage limit.",
            "resetsIn": a.limit_resets_at.map(|t| ago_until(kvistcode_core::now_ms(), t)),
            "goesOnByItself": resumes,
        }));
    }
    if a.status == AgentStatus::Error {
        let said = items.iter().rev().find_map(|i| match &i.body {
            ItemBody::Notice { level, text, .. } if *level != NoticeLevel::Info => Some(text),
            _ => None,
        });
        return Some(json!({
            "why": "It ran into an error.",
            "error": said.map(|t| ending(t, 400)),
        }));
    }
    None
}

/// The items of the agent's last turn: from the user's last message that began one.
fn last_turn(items: &[TimelineItem]) -> &[TimelineItem] {
    let from = items
        .iter()
        .rposition(|i| {
            matches!(
                i.body,
                ItemBody::UserMessage {
                    mid_turn: false,
                    ..
                }
            )
        })
        .unwrap_or(0);
    &items[from..]
}

/// Whether a command checks the work: tests, a type check, a linter or a build.
fn is_check(command: &str) -> bool {
    const WORDS: &[&str] = &[
        "test",
        "tests",
        "pytest",
        "jest",
        "vitest",
        "playwright",
        "clippy",
        "tsc",
        "lint",
        "eslint",
        "ruff",
        "mypy",
        "check",
        "typecheck",
        "build",
        "ctest",
        "rspec",
        "phpunit",
    ];
    command
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| WORDS.contains(&w.to_ascii_lowercase().as_str()))
}

fn command_row(i: &TimelineItem) -> Option<Value> {
    let ItemBody::ToolCall {
        command: Some(c),
        status,
        output,
        ..
    } = &i.body
    else {
        return None;
    };
    let last = output.lines().rev().find(|l| !l.trim().is_empty());
    Some(terse(json!({
        "command": clean(c, 120),
        "result": match status {
            ToolStatus::Completed => "succeeded",
            ToolStatus::Failed => "failed",
            ToolStatus::Pending | ToolStatus::InProgress => "still running",
        },
        "lastLine": last.map(|l| clean(l.trim(), 160)),
    })))
}

/// How the last turn went, in plain words.
fn outcome(a: &Agent, items: &[TimelineItem]) -> &'static str {
    let asked = items
        .iter()
        .any(|i| matches!(i.body, ItemBody::UserMessage { .. }));
    match a.status {
        AgentStatus::NeedsPermission => "waiting for the user",
        AgentStatus::Starting | AgentStatus::Working => "still working",
        _ if start_waits(a).is_some() || a.rate_limited || a.status == AgentStatus::Error => {
            "stuck, see blocked"
        }
        AgentStatus::Interrupted => "cut off before it was finished",
        _ if items.iter().any(
            |i| matches!(&i.body, ItemBody::Notice { text, .. } if text == "Turn cancelled"),
        ) =>
        {
            "stopped by the user before it was finished"
        }
        _ if !asked && items.is_empty() => "not given a task yet",
        _ => "finished its turn",
    }
}

fn pr_json(p: &crate::pr_status::PrInfo) -> Value {
    json!({ "number": p.number, "state": p.state, "review": p.review,
            "mergeable": p.mergeable, "checks": p.summary })
}

impl KvistcodeTools {
    async fn run(&self, name: &str, call: ToolCall) -> ToolOutcome {
        match call {
            ToolCall::ListAgents => self.list_agents(),
            ToolCall::GetAgent { agent } => self.get_agent(&agent).await,
            ToolCall::StartAgent {
                provider,
                project,
                prompt,
                account,
                options,
            } => {
                self.start_agent(&provider, &project, &prompt, account.as_deref(), options)
                    .await
            }
            ToolCall::SendMessage { agent, text, when } => {
                self.send_message(&agent, &text, when).await
            }
            ToolCall::AnswerQuestion { agent, answers } => {
                self.answer_question(&agent, &answers).await
            }
            ToolCall::ManageQueue {
                agent,
                action,
                message,
            } => self.manage_queue(&agent, action, message.as_deref()).await,
            ToolCall::ChangeAgent {
                agent,
                model,
                effort,
                account,
            } => {
                self.change_agent(
                    &agent,
                    model.as_deref(),
                    effort.as_deref(),
                    account.as_deref(),
                )
                .await
            }
            ToolCall::StopAgent { agent } => self.stop_agent(&agent).await,
            ToolCall::Open {
                view,
                agent,
                project,
                section,
            } => {
                self.open(view, agent.as_deref(), project.as_deref(), section)
                    .await
            }
            ToolCall::GetScreen => self.get_screen().await,
            ToolCall::CatchUp => self.catch_up(),
            ToolCall::RequestApprovalReview { agent } => self.request_approval(&agent),
            ToolCall::ListProjects => self.list_projects().await,
            ToolCall::ProjectStatus { project } => self.project_status(&project).await,
            ToolCall::GetUsage => self.get_usage(),
            ToolCall::SearchHistory {
                query,
                project,
                days,
            } => self.search_history(&query, project.as_deref(), days).await,
            ToolCall::RenameAgent { agent, title } => self.rename_agent(&agent, &title),
            ToolCall::MarkDone { agent } => self.mark_done(&agent),
            ToolCall::SetSpeakingStyle { style } => self.set_speaking_style(style),
            ToolCall::Remember { note } => self.remember(note),
            ToolCall::Forget { note } => self.forget(&note),
            ToolCall::UndoLast => self.undo_last().await,
            ToolCall::Work(call) => self.run_work(call).await,
        }
        .with_kind(name)
    }

    /// The agent open on screen, as last reported by the UI.
    fn live_screen_agent(&self) -> Option<String> {
        let s = self.screen.lock();
        s.agent_id.clone().or_else(|| s.review_agent_id.clone())
    }

    /// What "this agent" means: the one on screen when the user began to speak, so a click
    /// while they talk doesn't change it.
    pub(super) fn screen_agent(&self) -> Option<String> {
        let then = self.turn.lock().focus.clone();
        then.or_else(|| self.live_screen_agent())
    }

    /// The agent to act on. "this", "it" or nothing is the one on screen; a match that isn't
    /// clear is asked about.
    pub(super) fn resolve(&self, query: &str) -> Result<Agent, Box<ToolOutcome>> {
        let a = self.find_agent(query, true)?;
        // An agent opened from the Archived list: say so rather than "no agent matches".
        if a.archived {
            return Err(Box::new(fail(
                "That agent is archived. The user can restore it from the Archived list first.",
            )));
        }
        Ok(a)
    }

    /// The agent to look at: a weaker match will do, and an archived one by its id.
    pub(super) fn resolve_to_read(&self, query: &str) -> Result<Agent, Box<ToolOutcome>> {
        self.find_agent(query, false)
    }

    fn find_agent(&self, query: &str, strict: bool) -> Result<Agent, Box<ToolOutcome>> {
        let on_screen;
        let query = if tools::means_this(query) {
            on_screen = self.screen_agent().ok_or_else(|| {
                Box::new(fail(
                    "No agent is open on screen. Ask the user which agent they mean.",
                ))
            })?;
            on_screen.as_str()
        } else {
            query.trim()
        };
        if let Some(n) = tools::parse_number(query, "agent") {
            return self.agent_by_number(n);
        }
        let agents = self
            .core
            .agents()
            .map_err(|e| Box::new(fail(&format!("{e:#}"))))?;
        if let Some(a) = agents.iter().find(|a| a.id == query) {
            return Ok(a.clone());
        }
        let live: Vec<&Agent> = agents.iter().filter(|a| !a.archived).collect();
        let projects: Vec<String> = live.iter().map(|a| basename(&a.project_path)).collect();
        let refs: Vec<AgentRef> = live
            .iter()
            .zip(&projects)
            .map(|(a, p)| AgentRef {
                id: &a.id,
                title: &a.title,
                project: p,
            })
            .collect();
        match tools::resolve_agent(&refs, query, strict) {
            Resolved::One(id) => Ok(live
                .iter()
                .find(|a| a.id == id)
                .map(|a| (*a).clone())
                .expect("resolved")),
            Resolved::Ambiguous(c) => Err(Box::new(ToolOutcome {
                output: tools::wrap_ambiguous("agents", &c),
                action: None,
                pending: None,
            })),
            Resolved::None => Err(Box::new(fail(
                "No agent matches that. Use list_agents to see them.",
            ))),
        }
    }

    /// The agents that are not archived, in the order the user sees them: the window's own
    /// order when it has reported one, the same rules otherwise.
    pub(super) fn ordered_agents(&self) -> Result<Vec<Agent>, String> {
        let mut agents = self.core.agents().map_err(|e| format!("{e:#}"))?;
        agents.retain(|a| !a.archived);
        let fallback = tools::sidebar_order(
            agents
                .iter()
                .map(|a| OrderKey {
                    id: a.id.clone(),
                    project: a.project_path.clone(),
                    rank: order_rank(a),
                    last_activity: a.last_activity_at,
                })
                .collect(),
        );
        let order = tools::merge_order(&self.screen.lock().agent_order, fallback);
        let mut by_id: std::collections::HashMap<String, Agent> =
            agents.into_iter().map(|a| (a.id.clone(), a)).collect();
        Ok(order.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    /// Makes `ordered` the numbered list the model knows.
    fn number_agents(&self, ordered: &[Agent]) {
        let ids = ordered
            .iter()
            .take(tools::MAX_LISTED_AGENTS)
            .map(|a| a.id.clone())
            .collect();
        self.memory.numbers.lock().agents.set(ids, Instant::now());
    }

    /// "Agent 2": the agent that had that number in the last list. With no list yet it is the
    /// same order the user sees. Never a guess: a number that is out of range, old, or whose
    /// agent is gone is an error that says to list again.
    fn agent_by_number(&self, n: usize) -> Result<Agent, Box<ToolOutcome>> {
        let ordered = self.ordered_agents().map_err(|e| Box::new(fail(&e)))?;
        let now = Instant::now();
        let id = {
            let mut nums = self.memory.numbers.lock();
            if !nums.agents.is_set() {
                let ids = ordered
                    .iter()
                    .take(tools::MAX_LISTED_AGENTS)
                    .map(|a| a.id.clone())
                    .collect();
                nums.agents.set(ids, now);
            }
            nums.agents
                .get(n, now)
                .map(str::to_string)
                .map_err(|e| Box::new(fail(&tools::number_error("agent", n, &e))))?
        };
        ordered
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| Box::new(fail(&tools::number_gone("agent", n))))
    }

    /// The number of an agent in the list the model has, if it is in it.
    pub(super) fn agent_number(&self, id: &str) -> Option<usize> {
        self.memory
            .numbers
            .lock()
            .agents
            .number_of(id, Instant::now())
    }

    fn list_agents(&self) -> ToolOutcome {
        let agents = match self.ordered_agents() {
            Ok(a) => a,
            Err(e) => return fail(&e),
        };
        self.number_agents(&agents);
        let now = kvistcode_core::now_ms();
        let rows: Vec<Value> = agents
            .iter()
            .take(tools::MAX_LISTED_AGENTS)
            .enumerate()
            .map(|(i, a)| {
                let subs = if a.status.is_busy() {
                    self.core
                        .items(&a.id)
                        .map(|i| running_subagents(&i, true))
                        .unwrap_or(0)
                } else {
                    0
                };
                terse(json!({
                    "number": i + 1,
                    // Enough of it to be found by.
                    "id": a.id.chars().take(8).collect::<String>(),
                    "title": clean(&a.title, 60),
                    "provider": a.provider.as_str(),
                    "project": clean(&basename(&a.project_path), 40),
                    "status": a.status.as_str(),
                    "needsYou": self.needs_words(a),
                    "runningSubagents": subs,
                    "lastActivity": ago(now, a.last_activity_at),
                    "helperOf": helper_of(a, &agents),
                }))
            })
            .collect();
        let (rows, _) = fit(rows, MAX_LIST_CHARS);
        ok(json!({ "count": agents.len(), "omitted": agents.len() - rows.len(), "agents": rows }))
    }

    /// [`needs_you`], with a question or a plan told apart from a permission.
    fn needs_words(&self, a: &Agent) -> Option<String> {
        let words = needs_you(a)?;
        if a.pending_permissions == 0 && a.status != AgentStatus::NeedsPermission {
            return Some(words);
        }
        let open = self.core.pending_requests(&a.id).unwrap_or_default();
        Some(match open.first().map(|i| &i.body) {
            Some(ItemBody::Question { .. }) => "asks a question".into(),
            Some(ItemBody::Permission { plan: Some(_), .. }) => {
                "waiting for approval of its plan".into()
            }
            _ => words,
        })
    }

    /// What the agent asks the user, open approvals first shown first.
    fn requests(&self, agent_id: &str, max: usize) -> Vec<Value> {
        let open = self.core.pending_requests(agent_id).unwrap_or_default();
        open.iter()
            .take(3)
            .filter_map(|i| match &i.body {
                ItemBody::Permission {
                    title,
                    command,
                    plan,
                    resolution: None,
                    ..
                } => Some(match plan {
                    Some(p) => json!({ "plan": ending(p, max), "how": "Approved on screen only." }),
                    None => terse(json!({ "permission": title, "command": command.as_deref().map(|c| clean(c, 200)),
                                          "how": "Approved on screen only." })),
                }),
                body => self.question_json(body),
            })
            .collect()
    }

    /// The model now knows how these agents stand.
    fn mention<'a>(&self, agents: impl Iterator<Item = &'a Agent>) {
        let mut known = self.memory.mentioned.lock();
        for a in agents {
            known.insert(a.id.clone(), a.last_activity_at);
        }
    }

    async fn get_agent(&self, query: &str) -> ToolOutcome {
        let agent = match self.resolve_to_read(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let items = self
            .core
            .items_page(&agent.id, None, RECENT_ITEMS)
            .unwrap_or_default();
        let turn = last_turn(&items);
        let last_message = items
            .iter()
            .rev()
            .find_map(|i| match &i.body {
                ItemBody::AgentMessage { text, .. } if !text.trim().is_empty() => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .or(agent.last_message.as_deref())
            .map(|t| ending(t, MAX_MESSAGE_CHARS));
        let task = turn.iter().find_map(|i| match &i.body {
            ItemBody::UserMessage { text, .. } => Some(clean(text.trim(), 200)),
            _ => None,
        });
        let mut files = turn
            .iter()
            .rev()
            .find_map(|i| match &i.body {
                ItemBody::TurnSummary { files, .. } => Some(files.clone()),
                _ => None,
            })
            .unwrap_or_else(|| self.core.touched_files(&agent.id));
        let more_files = files.len().saturating_sub(10);
        files.truncate(10);
        let (checks, commands): (Vec<_>, Vec<_>) = turn
            .iter()
            .rev()
            .filter_map(|i| match &i.body {
                ItemBody::ToolCall {
                    command: Some(c), ..
                } => Some((is_check(c), command_row(i)?)),
                _ => None,
            })
            .partition(|(check, _)| *check);
        let rows =
            |v: Vec<(bool, Value)>| v.into_iter().take(3).map(|(_, r)| r).collect::<Vec<_>>();
        let checks = match rows(checks) {
            none if none.is_empty() => {
                json!("No test, lint or build run was seen in its last turn.")
            }
            some => json!(some),
        };
        let plan = turn.iter().rev().find_map(|i| match &i.body {
            ItemBody::Plan { entries } => {
                let done = |e: &&kvistcode_core::PlanEntry| {
                    e.status == kvistcode_core::PlanStatus::Completed
                };
                let now = entries
                    .iter()
                    .find(|e| e.status == kvistcode_core::PlanStatus::InProgress);
                Some(terse(json!({
                    "steps": entries.len(), "done": entries.iter().filter(done).count(),
                    "now": now.map(|e| clean(&e.content, 120)),
                })))
            }
            _ => None,
        });
        let pr = if agent.branch.is_some() {
            match tokio::time::timeout(Duration::from_secs(3), self.pr.status(&agent, false)).await
            {
                Ok(s) => s.pr.as_ref().map(pr_json),
                _ => None,
            }
        } else {
            None
        };
        let default_mode = self
            .core
            .settings()
            .map(|s| s.default_permission_mode)
            .unwrap_or_default();
        self.turn
            .lock()
            .reading
            .push((agent.id.clone(), agent.last_activity_at));
        self.mention(std::iter::once(&agent));
        let mut data = terse(json!({
            "number": self.agent_number(&agent.id),
            "id": agent.id,
            "title": agent.title,
            "archived": agent.archived,
            "provider": agent.provider.as_str(),
            "project": basename(&agent.project_path),
            "status": agent.status.as_str(),
            "lastTurn": outcome(&agent, turn),
            "needsYou": self.needs_words(&agent),
            "asks": self.requests(&agent.id, MAX_MESSAGE_CHARS),
            "blocked": blocked_reason(&agent, &items).map(terse),
            "task": task,
            "endOfLastMessage": last_message,
            "plan": plan,
            "runningSubagents": running_subagents(&items, agent.status.is_busy()),
            "waitingMessages": self.queue_told(&agent),
            "waitingOnHold": agent.queue_paused && !agent.queue.is_empty(),
            "model": option_now(&agent, is_model).or_else(|| agent.model.clone()),
            "effort": option_now(&agent, is_effort),
            "access": access_of(&agent, &default_mode),
            "checksRun": checks,
            "otherCommands": rows(commands),
            "filesChanged": files,
            "moreFiles": more_files,
            "pullRequest": pr,
            "review": self.review_told(&agent),
            "lastActivity": ago(kvistcode_core::now_ms(), agent.last_activity_at),
        }));
        shorten(&mut data, MAX_LIST_CHARS);
        ToolOutcome {
            output: tools::wrap_long(data, MAX_MESSAGE_CHARS + 100),
            action: None,
            pending: None,
        }
    }

    pub(super) async fn known_projects(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Ok(s) = self.core.settings() {
            out.extend(s.recent_projects);
        }
        let mut in_use = std::collections::HashSet::new();
        if let Ok(a) = self.core.agents() {
            for p in a
                .into_iter()
                .filter(|a| !a.archived)
                .map(|a| a.project_path)
            {
                in_use.insert(tools::project_key(&p).to_string());
                out.push(p);
            }
        }
        if let Ok(found) = self.core.discover_projects().await {
            out.extend(found);
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| seen.insert(tools::project_key(p).to_string()));
        // A folder that went missing stays listed while agents use it, so it keeps its number
        // and the assistant can say it needs locating; anything else must still exist.
        out.retain(|p| std::path::Path::new(p).is_dir() || in_use.contains(tools::project_key(p)));
        out
    }

    /// A project by number (from the last `list_projects`) or by name. Only ever a path in
    /// `known`: a number is looked up host-side and checked against the folders still known.
    pub(super) fn project_by_query(
        &self,
        known: &[String],
        q: &str,
    ) -> Result<String, Box<ToolOutcome>> {
        if let Some(n) = tools::parse_number(q, "project") {
            let now = Instant::now();
            let path = {
                // With no list yet the number would mean an order the user never heard.
                let nums = self.memory.numbers.lock();
                nums.projects
                    .get(n, now)
                    .map(str::to_string)
                    .map_err(|e| Box::new(fail(&tools::number_error("project", n, &e))))?
            };
            return if known.contains(&path) {
                Ok(path)
            } else {
                Err(Box::new(fail(&tools::number_gone("project", n))))
            };
        }
        if tools::means_this(q) {
            let open = self
                .screen_agent()
                .and_then(|id| self.core.agent(&id).ok())
                .map(|a| a.project_path)
                .or_else(|| self.screen.lock().project.clone());
            let here = open.and_then(|p| {
                let same = |k: &&String| project_key(k) == project_key(&p);
                known.iter().find(same).cloned()
            });
            return here.ok_or_else(|| {
                Box::new(fail(
                    "No project is open on screen. Ask the user which one they mean.",
                ))
            });
        }
        match tools::resolve_project(known, q) {
            Resolved::One(p) => Ok(p),
            Resolved::Ambiguous(c) => Err(Box::new(ToolOutcome {
                output: tools::wrap_ambiguous("projects", &c),
                action: None,
                pending: None,
            })),
            Resolved::None => Err(Box::new(fail(
                "That isn't a project Kvistcode knows. Use list_projects to see them, or open it once in the New Agent dialog first.",
            ))),
        }
    }

    async fn start_agent(
        &self,
        provider: &str,
        project: &str,
        prompt: &str,
        account: Option<&str>,
        options: StartOptions,
    ) -> ToolOutcome {
        let known = self.known_projects().await;
        let path = match self.project_by_query(&known, project) {
            Ok(p) => p,
            Err(o) => return *o,
        };
        let (accounts, settings) = match (self.core.accounts(), self.core.settings()) {
            (Ok(a), Ok(s)) => (a, s),
            (Err(e), _) | (_, Err(e)) => return fail(&format!("{e:#}")),
        };
        let (provider, account_id, custom_agent_id) =
            match pick_start(provider, account, &accounts, &settings.custom_agents) {
                Ok(picked) => picked,
                Err(e) => return fail(&e),
            };
        let (config_choices, named) = match self.launch_choices(provider, &options) {
            Ok(c) => c,
            Err(o) => return *o,
        };
        if options.base.is_some() && options.own_worktree == Some(false) {
            return fail("A branch to start from needs its own copy of the project.");
        }
        let worktree = options
            .own_worktree
            .unwrap_or(options.base.is_some() || settings.default_worktree);
        let base_ref = options.base.as_deref().map(|b| {
            let b = b.trim().trim_start_matches(':');
            match b.eq_ignore_ascii_case("default") {
                true => ":default".to_string(),
                false => b.to_string(),
            }
        });
        let permission_mode = (settings.voice_assistant.agent_mode == VoiceAgentMode::Ask)
            .then(|| ASSISTANT_AGENT_MODE.to_string());
        let access = access_words(
            permission_mode
                .as_deref()
                .unwrap_or(&settings.default_permission_mode),
        );
        // The card shows exactly this text and this is what runs: no invisible
        // characters or secrets ride along.
        let prompt = clean(prompt, MAX_SHOWN_PROMPT);
        // Everything asked for is part of it: the same prompt on another provider or model is
        // a new agent, not a repeat.
        let key = format!(
            "{}\u{0}{account_id}\u{0}{}\u{0}{path}\u{0}{prompt}\u{0}{config_choices:?}{worktree}{base_ref:?}",
            provider.as_str(),
            custom_agent_id.as_deref().unwrap_or_default()
        );
        if let Some(existing) = self.duplicate(&key) {
            return existing;
        }
        let mut how = vec![access.to_string()];
        how.extend(named);
        if let Some(own) = options.own_worktree {
            how.push(
                if own {
                    "own copy"
                } else {
                    "in the project folder"
                }
                .into(),
            );
        }
        if let Some(b) = &base_ref {
            how.push(match b.as_str() {
                ":default" => "from the default branch".into(),
                b => format!("from {}", clean(b, 60)),
            });
        }
        let summary = format!(
            "Start {} agent in {} ({}): {prompt}",
            provider_label(provider),
            basename(&path),
            how.join(", "),
        );
        let host = self.clone();
        let asked_model = !config_choices.is_empty();
        propose(
            "start_agent",
            summary,
            Box::pin(async move {
                let starting = match host.claim_start(&key) {
                    Ok(claim) => claim,
                    Err(existing) => return *existing,
                };
                let req = CreateAgentRequest {
                    provider,
                    account_id,
                    project_path: path.clone(),
                    prompt: prompt.clone(),
                    title: None,
                    worktree,
                    model: None,
                    group_id: None,
                    custom_agent_id,
                    permission_mode,
                    attachments: Vec::new(),
                    config_choices,
                    base_ref,
                };
                // On its own, so an answer that comes too late still starts one agent and a
                // retry finds it.
                let task = host.clone();
                let made = tokio::spawn(async move {
                    let agent = task.core.create_agent(req).await?;
                    task.memory
                        .recent
                        .lock()
                        .push((key, Instant::now(), agent.id.clone()));
                    task.memory.mark_mine(&agent.id);
                    drop(starting);
                    if let Err(e) = crate::ops::remember_project(&task.core, &agent.project_path) {
                        tracing::warn!("could not update recent projects: {e:#}");
                    }
                    anyhow::Ok(agent)
                })
                .await;
                let project = basename(&path);
                let agent = match made {
                    Ok(Ok(a)) => a,
                    Ok(Err(e)) => {
                        return failed(
                            "start_agent",
                            format!("Couldn't start the agent in {project}"),
                            &format!("Couldn't start the agent: {e:#}"),
                            None,
                        )
                        .with_more(&prompt)
                    }
                    Err(_) => return fail("Couldn't start the agent."),
                };
                let agent = host.settled_start(agent, asked_model).await;
                let out = done(
                    terse(json!({
                        "started": agent.worktree_setup.is_none() && agent.budget_hold.is_none(),
                        "waitsFor": start_waits(&agent),
                        "id": agent.id, "title": agent.title,
                        "provider": agent.provider.as_str(), "project": project,
                        "ownCopy": agent.worktree,
                        "access": access_of(&agent, &settings.default_permission_mode),
                        "model": asked_model.then(|| option_now(&agent, is_model)).flatten(),
                        "effort": asked_model.then(|| option_now(&agent, is_effort)).flatten(),
                        "modelNote": (asked_model && agent.config_options.is_empty()).then_some(
                            "It hasn't said yet which model it runs; get_agent shows it."),
                    })),
                    "start_agent",
                    format!(
                        "Started {} agent '{}' in {project}",
                        provider_label(agent.provider),
                        clean(&agent.title, 60),
                    ),
                    Some(agent.id.clone()),
                )
                .with_detail(&prompt);
                host.undoable(out, Undo::Started { agent_id: agent.id })
            }),
        )
    }

    /// The model and effort to start with, as the values the agent takes, and how to show them.
    #[allow(clippy::type_complexity)]
    fn launch_choices(
        &self,
        provider: Provider,
        asked: &StartOptions,
    ) -> Result<(BTreeMap<String, String>, Vec<String>), Box<ToolOutcome>> {
        let mut out = BTreeMap::new();
        let mut named = Vec::new();
        let wishes = [("model", &asked.model), ("effort", &asked.effort)];
        if wishes.iter().all(|(_, w)| w.is_none()) {
            return Ok((out, named));
        }
        if provider != Provider::Claude {
            return Err(Box::new(fail(&format!(
                "A {} agent can't be started with a model or effort. Start it without, then use change_agent.",
                provider_label(provider)
            ))));
        }
        // What Claude offers, as its latest agent was told.
        let mut agents = self.core.agents().unwrap_or_default();
        agents.retain(|a| a.provider == Provider::Claude && !a.config_options.is_empty());
        let latest = agents.into_iter().max_by_key(|a| a.last_activity_at);
        let options = latest.map(|a| a.config_options).unwrap_or_default();
        for (id, wish) in wishes {
            let Some(wish) = wish else { continue };
            let value = match options.iter().find(|o| o.id == id) {
                Some(o) => pick_choice(o, wish)?,
                // Not known yet: Claude Code checks it when it starts.
                None => (wish.trim().to_lowercase(), wish.trim().to_string()),
            };
            let value = (value.0, clean(&value.1, 40));
            let asked = BTreeMap::from([(id.to_string(), value.0.clone())]);
            if kvistcode_core::config_memory::requested_choices(provider, &asked).is_empty() {
                return Err(Box::new(fail(&format!("That isn't a name for the {id}."))));
            }
            named.push(match id {
                "effort" => format!("{} effort", value.1),
                _ => value.1,
            });
            out.extend(asked);
        }
        Ok((out, named))
    }

    /// Reserves a start, or says what an identical one came to.
    pub(super) fn claim_start(&self, key: &str) -> Result<Starting, Box<ToolOutcome>> {
        // Held over both looks, so two calls can't both pass.
        let mut starting = self.memory.starting.lock();
        if starting.contains(key) {
            return Err(Box::new(still_starting()));
        }
        if let Some(existing) = self.started_before_this(key) {
            return Err(Box::new(existing));
        }
        starting.insert(key.to_string());
        Ok(Starting {
            memory: self.memory.clone(),
            key: key.to_string(),
        })
    }

    /// The outcome of an identical start request, if there was one or it is under way.
    pub(super) fn duplicate(&self, key: &str) -> Option<ToolOutcome> {
        if self.memory.starting.lock().contains(key) {
            return Some(still_starting());
        }
        self.started_before_this(key)
    }

    fn started_before_this(&self, key: &str) -> Option<ToolOutcome> {
        let id = find_duplicate(&mut self.memory.recent.lock(), key, Instant::now())?;
        // Stopped since: the same request once more is meant.
        if self.memory.undo.lock().was_taken_back(&id) {
            self.memory.recent.lock().retain(|(_, _, a)| *a != id);
            return None;
        }
        let agent = self.core.agent(&id).ok()?;
        Some(ok(json!({
            "started": true, "alreadyStarted": true, "id": agent.id, "title": agent.title,
            "provider": agent.provider.as_str(), "project": basename(&agent.project_path),
            "note": "An identical request already started this agent; nothing new was started."
        })))
    }

    /// The agent shortly after its start: a spending limit or a setup that needs trust shows by
    /// then, and with `asked_model` what it really runs.
    pub(super) async fn settled_start(&self, agent: Agent, asked_model: bool) -> Agent {
        let until = Instant::now() + if asked_model { MODEL_WAIT } else { SETTLE_WAIT };
        let mut now = agent;
        loop {
            tokio::time::sleep(LOOK_AGAIN).await;
            now = self.core.agent(&now.id).unwrap_or(now);
            let known = asked_model && !now.config_options.is_empty();
            if known || start_waits(&now).is_some() || Instant::now() >= until {
                return now;
            }
        }
    }

    /// Why nothing can be sent to `agent` now, if so.
    pub(super) fn cannot_send(&self, agent: &Agent) -> Option<ToolOutcome> {
        // Sending would lift the hold: that is the user's own step.
        if let Some(h) = &agent.budget_hold {
            return Some(failed(
                "send_message",
                format!("Not sent to '{}'", clean(&agent.title, 80)),
                &format!(
                    "Not sent: the agent stopped at a spending limit ({}). Only the user can let it go on, on screen; request_approval_review opens it.",
                    limit_words(h)
                ),
                Some(agent.id.clone()),
            ));
        }
        self.open_question(&agent.id).is_some().then(|| {
            fail("Not sent: the agent waits for the answer to a question it asked. Use answer_question; get_agent shows the question.")
        })
    }

    async fn send_message(&self, query: &str, text: &str, when: Option<When>) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        if let Some(no) = self.cannot_send(&agent) {
            return no;
        }
        let text = clean(text.trim(), MAX_SHOWN_PROMPT);
        let full = match agent.permission_mode.as_deref() {
            Some("full") => ", which has full access",
            _ => "",
        };
        let how = match when {
            Some(When::Interrupt) if agent.status.is_busy() => " after stopping its turn",
            _ => "",
        };
        let summary = format!(
            "Send to '{}' ({}{full}){how}: {text}",
            clean(&agent.title, 80),
            basename(&agent.project_path),
        );
        let host = self.clone();
        propose(
            "send_message",
            summary,
            Box::pin(async move {
                // It may have waited on the card for a while.
                let agent = host.core.agent(&agent.id).unwrap_or(agent);
                if let Some(no) = host.cannot_send(&agent) {
                    return no;
                }
                let key = undo::sent_key(&agent.id, &text);
                if !host.claim_send(&key) {
                    return ok(json!({
                        "sent": true, "alreadySent": true,
                        "note": "The same message went to this agent just now; it was not sent again."
                    }));
                }
                let task = host.clone();
                tokio::spawn(async move { task.deliver(agent, &text, when, &key).await })
                    .await
                    .unwrap_or_else(|_| fail("Couldn't send the message."))
            }),
        )
    }

    /// Reserves a message; false when the same one went out just now.
    pub(super) fn claim_send(&self, key: &str) -> bool {
        let now = Instant::now();
        // By "undo that" or the panel's button.
        if self.memory.undo.lock().was_taken_back(key) {
            self.release_send(key);
        }
        let mut turn = self.turn.lock();
        let count = turn.count;
        turn.sent.retain(|(_, t, at)| {
            (*t == count && count > 0) || now.duration_since(*at) < RESEND_WINDOW
        });
        if turn.sent.iter().any(|(k, _, _)| k == key) {
            return false;
        }
        turn.sent.push((key.to_string(), count, now));
        true
    }

    /// The message didn't go out or was taken back: the same words may be sent again.
    pub(super) fn release_send(&self, key: &str) {
        self.turn.lock().sent.retain(|(k, _, _)| k != key);
    }

    async fn deliver(
        &self,
        before: Agent,
        text: &str,
        when: Option<When>,
        key: &str,
    ) -> ToolOutcome {
        let id = before.id.clone();
        let title = clean(&before.title, 80);
        let busy = before.status.is_busy();
        let when = when.unwrap_or_else(|| {
            match self
                .core
                .settings()
                .map(|s| s.busy_send)
                .unwrap_or_default()
            {
                BusySend::Queue => When::AfterTurn,
                BusySend::Deliver | BusySend::Helper => When::Now,
            }
        });
        let sent = match when {
            When::Now => self.core.deliver_prompt(&id, text, Vec::new()).await,
            When::AfterTurn => self.core.send_prompt(&id, text, Vec::new()).await,
            When::Interrupt => self.core.interrupt_and_send(&id, text, Vec::new()).await,
        };
        if let Err(e) = sent {
            self.release_send(key);
            return failed(
                "send_message",
                format!("Couldn't send to '{title}'"),
                &format!("Couldn't send the message: {e:#}"),
                Some(id),
            )
            .with_more(text);
        }
        self.memory.mark_mine(&id);
        // What became of it: a message in the queue is there at once, except that one that
        // stops the turn leaves it when the turn has ended, and a spending limit shows only
        // when the turn is about to begin.
        let old: HashSet<String> = before.queue.iter().map(|q| q.id.clone()).collect();
        let waiting = |a: &Agent| {
            a.queue
                .iter()
                .find(|q| !old.contains(&q.id) && q.text.trim() == text)
                .map(|q| q.id.clone())
        };
        let until = Instant::now()
            + if when == When::Interrupt && busy {
                STOP_WAIT
            } else {
                SETTLE_WAIT
            };
        let mut agent = self.core.agent(&id).unwrap_or(before);
        while Instant::now() < until && agent.budget_hold.is_none() {
            if busy && (when == When::Interrupt) != waiting(&agent).is_some() {
                break;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
            agent = self.core.agent(&id).unwrap_or(agent);
        }
        let queued = waiting(&agent);
        let (state, words) = match (&queued, busy) {
            _ if agent.budget_hold.is_some() => (
                "on hold: the agent is at a spending limit, which only the user can lift on screen",
                "On hold at a spending limit for",
            ),
            (Some(_), _) if agent.queue_paused => (
                "on hold: the agent's queue is paused; manage_queue can resume it",
                "On hold for",
            ),
            (Some(_), _) if when == When::Interrupt => (
                "the agent is stopping its turn and takes this next",
                "Stopping, then sending to",
            ),
            (Some(_), _) => ("queued: it runs when the current turn ends", "Queued for"),
            (None, true) if when == When::Interrupt => {
                ("it stopped its turn and started on this", "Sent to")
            }
            (None, true) => ("the agent reads it at its next step", "Sent to"),
            (None, false) => ("the agent started on it", "Sent to"),
        };
        let out = done(
            json!({ "sent": true, "agent": title, "state": state }),
            "send_message",
            format!("{words} '{title}': \u{201c}{}\u{201d}", clean(text, 80)),
            Some(id.clone()),
        )
        .with_detail(text);
        match queued {
            Some(queued_id) => self.undoable(
                out,
                Undo::Queued {
                    agent_id: id,
                    queued_id,
                },
            ),
            None => out,
        }
    }

    async fn stop_agent(&self, query: &str) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let title = clean(&agent.title, 80);
        if !agent.status.is_busy() && !undo::setting_up(&agent) {
            return ok(json!({ "stopped": false, "agent": title,
                              "reason": "The agent isn't working right now, so there is nothing to stop." }));
        }
        if let Err(e) = self.core.cancel_turn(&agent.id).await {
            return failed(
                "stop_agent",
                format!("Couldn't stop '{title}'"),
                &format!("Couldn't stop the agent: {e:#}"),
                Some(agent.id),
            );
        }
        self.memory.undo.lock().took_back(agent.id.clone());
        let until = Instant::now() + STOP_WAIT;
        let mut now = self.core.agent(&agent.id).unwrap_or(agent);
        while now.status.is_busy() && Instant::now() < until {
            tokio::time::sleep(LOOK_AGAIN).await;
            now = self.core.agent(&now.id).unwrap_or(now);
        }
        let stopped = !now.status.is_busy();
        done(
            terse(json!({
                "stopped": stopped,
                "agent": title,
                "state": (!stopped).then_some("It was asked to stop and is still finishing a step. Say it is stopping, not that it has stopped."),
                "messagesOnHold": if now.queue_paused { now.queued_prompts } else { 0 },
            })),
            "stop_agent",
            if stopped {
                format!("Stopped the current turn of '{title}'")
            } else {
                format!("Asked '{title}' to stop")
            },
            Some(now.id),
        )
    }

    /// The first question of the agent that waits for an answer.
    fn open_question(&self, agent_id: &str) -> Option<TimelineItem> {
        let mut open = self.core.pending_requests(agent_id).unwrap_or_default();
        let at = open.iter().position(|i| {
            matches!(
                i.body,
                ItemBody::Question {
                    resolution: None,
                    ..
                }
            )
        })?;
        Some(open.swap_remove(at))
    }

    /// A question as the model reads it. Whoever may answer it by voice is told how.
    fn question_json(&self, body: &ItemBody) -> Option<Value> {
        let ItemBody::Question {
            request_id,
            message,
            source,
            fields,
            ..
        } = body
        else {
            return None;
        };
        {
            let mut turn = self.turn.lock();
            let count = turn.count;
            turn.read_out.entry(request_id.clone()).or_insert(count);
        }
        let asked: Vec<Value> = tools::questions(fields)
            .into_iter()
            .take(6)
            .filter(|f| !f.secret)
            .map(|f| {
                let own = f.kind == kvistcode_core::QuestionKind::Text
                    || fields.iter().any(|o| o.other_for.as_ref() == Some(&f.id));
                terse(json!({
                    "asks": tools::asks(f),
                    "choices": f.options.iter().take(12).map(|o| o.label.as_str()).collect::<Vec<_>>(),
                    "several": f.kind == kvistcode_core::QuestionKind::Multi,
                    "ownWordsToo": own && !f.options.is_empty(),
                }))
            })
            .collect();
        let on_screen = on_screen_only(source.as_deref(), fields);
        Some(terse(json!({
            "question": message,
            "asks": asked,
            "askedBy": source,
            "how": on_screen.unwrap_or("Ask the user, then answer_question."),
        })))
    }

    async fn answer_question(&self, query: &str, said: &[String]) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let Some(item) = self.open_question(&agent.id) else {
            return fail("That agent has no open question. A permission request or a plan is approved on screen: request_approval_review opens it.");
        };
        let ItemBody::Question {
            request_id,
            source,
            fields,
            message,
            ..
        } = &item.body
        else {
            return fail("That agent has no open question.");
        };
        if let Some(why) = on_screen_only(source.as_deref(), fields) {
            return fail(why);
        }
        // Only the user answers: what the model read in this same turn they haven't heard.
        let unheard = {
            let turn = self.turn.lock();
            turn.read_out.get(request_id) == Some(&turn.count)
        };
        if unheard {
            return ok(json!({
                "answered": false,
                "question": self.question_json(&item.body),
                "note": "Read the question to the user first and wait for their answer."
            }));
        }
        let (answers, shown) = match tools::build_answers(fields, said) {
            Ok(a) => a,
            Err(u) => {
                return ok(json!({
                    "answered": false,
                    "why": u.why,
                    "about": u.question,
                    "choices": u.choices,
                    "question": self.question_json(&item.body),
                }))
            }
        };
        if answers.is_empty() {
            return fail("The answer is empty.");
        }
        let title = clean(&agent.title, 80);
        let shown = clean(&shown.join("; "), MAX_SHOWN_PROMPT);
        let detail = format!("{}\n\n{shown}", message.trim());
        let (request_id, host) = (request_id.clone(), self.clone());
        propose(
            "answer_question",
            format!("Answer '{title}': {shown}"),
            Box::pin(async move {
                let open = host.open_question(&agent.id);
                let same = open.is_some_and(|i| {
                    matches!(&i.body, ItemBody::Question { request_id: r, .. } if *r == request_id)
                });
                if !same {
                    return fail("That question isn't open any more.");
                }
                match host
                    .core
                    .answer_question(&agent.id, &request_id, Some(answers))
                    .await
                {
                    Ok(()) => {
                        host.memory.mark_mine(&agent.id);
                        done(
                            json!({ "answered": true, "agent": title, "answer": shown }),
                            "answer_question",
                            format!("Answered '{title}': {shown}"),
                            Some(agent.id),
                        )
                        .with_detail(&detail)
                    }
                    Err(e) => failed(
                        "answer_question",
                        format!("Couldn't answer '{title}'"),
                        &format!("Couldn't answer: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        )
    }

    /// The waiting messages for the model, whose numbers mean these from now on.
    fn queue_told(&self, a: &Agent) -> Vec<Value> {
        let ids = a.queue.iter().take(MAX_QUEUE_ROWS).map(|q| q.id.clone());
        self.memory
            .queues
            .lock()
            .entry(a.id.clone())
            .or_default()
            .set(ids.collect(), Instant::now());
        queue_rows(a)
    }

    async fn manage_queue(
        &self,
        query: &str,
        action: QueueAction,
        message: Option<&str>,
    ) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let title = clean(&agent.title, 80);
        if agent.queue.is_empty() {
            return fail("No messages wait for that agent.");
        }
        let runs = matches!(action, QueueAction::Resume | QueueAction::SendNow);
        let at_limit = move |a: &Agent| {
            let h = a.budget_hold.as_ref().filter(|_| runs)?;
            Some(fail(&format!(
                "The agent stopped at a spending limit ({}). Only the user can let it go on, on screen; request_approval_review opens it.",
                limit_words(h)
            )))
        };
        if let Some(no) = at_limit(&agent) {
            return no;
        }
        if action == QueueAction::Resume && !agent.queue_paused {
            return ok(json!({ "resumed": false,
                              "note": "The queue isn't on hold: its messages run when the current turn ends." }));
        }
        // Which one is settled now, so the card can't come to mean another message.
        let one = if matches!(action, QueueAction::SendNow | QueueAction::Remove) {
            let picked = pick_queued(&agent, message, self.memory.queues.lock().get(&agent.id));
            match picked {
                Ok(q) => Some(q.clone()),
                Err(why) => {
                    let waiting = self.queue_told(&agent);
                    return ok(json!({ "done": false, "why": why, "waiting": waiting }));
                }
            }
        } else {
            None
        };
        let text = match &one {
            Some(q) => clean(&q.text, MAX_SHOWN_PROMPT),
            None => {
                let all: Vec<_> = agent.queue.iter().map(|q| q.text.trim()).collect();
                clean(&all.join("\n\n"), MAX_SHOWN_PROMPT)
            }
        };
        let n = agent.queue.len();
        let messages = if n == 1 { "message" } else { "messages" };
        let summary = match action {
            QueueAction::Resume => format!("Let '{title}' go on with its {n} waiting {messages}"),
            QueueAction::SendNow => format!("Send the waiting message to '{title}' now: {text}"),
            QueueAction::Remove => format!("Remove the message waiting for '{title}': {text}"),
            QueueAction::Clear => format!("Remove all {n} {messages} waiting for '{title}'"),
        };
        let old = agent.queue;
        let (id, core, host) = (agent.id, self.core.clone(), self.clone());
        propose(
            "manage_queue",
            summary,
            Box::pin(async move {
                const GONE: &str = "That message isn't waiting any more: the agent has it.";
                // It may have waited on the card for a while, and a hold is never lifted here.
                let before = core.agent(&id).ok();
                if let Some(no) = before.as_ref().and_then(at_limit) {
                    return no;
                }
                let busy = before.is_some_and(|a| a.status.is_busy());
                // The same words may be sent again.
                let removed = |text: &str| host.release_send(&undo::sent_key(&id, text));
                let sent = one.clone().filter(|_| runs);
                let result = match (action, one) {
                    (QueueAction::Resume, _) => core
                        .resume_queue(&id)
                        .await
                        .map(|_| format!("Resumed the queue of '{title}'")),
                    (QueueAction::SendNow, Some(q)) => core
                        .send_queued_now(&id, &q.id, false)
                        .await
                        .map(|_| format!("Sent the waiting message to '{title}'")),
                    (QueueAction::Remove, Some(q)) => match core.remove_queued(&id, &q.id) {
                        Ok(Some(m)) => {
                            removed(&m.text);
                            Ok(format!("Removed a message waiting for '{title}'"))
                        }
                        Ok(None) => return fail(GONE),
                        Err(e) => Err(e),
                    },
                    // Only what was there when the user agreed.
                    _ => {
                        let gone = old.iter().try_fold(0, |n, q| {
                            let gone = core.remove_queued(&id, &q.id)?;
                            if let Some(m) = &gone {
                                removed(&m.text);
                            }
                            anyhow::Ok(n + usize::from(gone.is_some()))
                        });
                        match gone {
                            Ok(0) => return fail(GONE),
                            Ok(n) => Ok(format!("Removed {n} waiting for '{title}'")),
                            Err(e) => Err(e),
                        }
                    }
                };
                match result {
                    Ok(mut summary) => {
                        if runs {
                            host.memory.mark_mine(&id);
                        }
                        // A spending limit shows only when the turn is about to begin.
                        let until = Instant::now() + SETTLE_WAIT;
                        let now = loop {
                            tokio::time::sleep(LOOK_AGAIN).await;
                            let now = core.agent(&id).ok();
                            let held = now.as_ref().is_none_or(|a| a.budget_hold.is_some());
                            if !runs || busy || held || Instant::now() >= until {
                                break now;
                            }
                        };
                        let came_to = now.as_ref().filter(|_| runs);
                        let came_to = came_to.map(|a| queue_state(a, sent.as_ref(), &old));
                        if let Some((_, Some(words))) = &came_to {
                            summary = format!("{words} '{title}'");
                        }
                        done(
                            terse(json!({
                                "done": true, "agent": title,
                                "message": sent.as_ref().map(|q| clean(&q.text, 120)),
                                "state": came_to.map(|(state, _)| state),
                                "stillWaiting": now.map_or(0, |a| a.queue.len()),
                            })),
                            "manage_queue",
                            summary,
                            Some(id),
                        )
                        .with_detail(&text)
                    }
                    Err(e) => failed(
                        "manage_queue",
                        format!("Couldn't change the queue of '{title}'"),
                        &format!("Couldn't do it: {e:#}"),
                        Some(id),
                    ),
                }
            }),
        )
    }

    async fn change_agent(
        &self,
        query: &str,
        model: Option<&str>,
        effort: Option<&str>,
        account: Option<&str>,
    ) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        if let Some(account) = account {
            return self.change_account(agent, account);
        }
        if agent.config_options.is_empty() {
            return fail("That agent hasn't told what it can run on yet. Send it a message first, then change it.");
        }
        let wishes = [
            (model, is_model as fn(&ConfigOption) -> bool, "model"),
            (effort, is_effort, "effort"),
        ];
        let mut changes: Vec<(String, String, String)> = Vec::new();
        let mut named = Vec::new();
        for (wish, is_it, what) in wishes {
            let Some(wish) = wish else { continue };
            let Some(option) = agent.config_options.iter().find(|o| is_it(o)) else {
                return fail(&format!("That agent has no choice of {what}."));
            };
            let (value, name) = match pick_choice(option, wish) {
                Ok(v) => v,
                Err(o) => return *o,
            };
            // The names come from the agent's own process: never a way to more access.
            if kvistcode_core::config_memory::skips_asking(Some(option), &option.id, &value) {
                return fail("That can only be changed on screen.");
            }
            if option.current_value != value {
                named.push(format!("{what} {}", clean(&name, 40)));
                changes.push((option.id.clone(), option.current_value.clone(), value));
            }
        }
        // By option, to tell later what came of each.
        let words: Vec<_> = changes
            .iter()
            .map(|c| c.0.clone())
            .zip(named.clone())
            .collect();
        let title = clean(&agent.title, 80);
        if changes.is_empty() {
            return ok(
                json!({ "changed": false, "agent": title, "note": "It already runs on that.",
                              "model": option_now(&agent, is_model), "effort": option_now(&agent, is_effort) }),
            );
        }
        let named = named.join(", ");
        let (id, host) = (agent.id, self.clone());
        propose(
            "change_agent",
            format!("Change '{title}' to {named}"),
            Box::pin(async move {
                let mut made = Vec::new();
                let mut problem = None;
                for (option, from, to) in changes {
                    match host.core.set_agent_config_once(&id, &option, &to).await {
                        Ok(()) => made.push((option, from, to)),
                        Err(e) => {
                            problem = Some(format!("Couldn't change it: {e:#}"));
                            break;
                        }
                    }
                }
                tokio::time::sleep(LOOK_AGAIN).await;
                let now = host.core.agent(&id).ok();
                let is = |f: fn(&ConfigOption) -> bool| now.as_ref().and_then(|a| option_now(a, f));
                // What it says it runs on, not what was asked.
                made.retain(|(option, _, to)| {
                    now.as_ref().is_some_and(|a| {
                        a.config_options
                            .iter()
                            .any(|o| o.id == *option && o.current_value == *to)
                    })
                });
                if made.is_empty() {
                    let why = problem.unwrap_or_else(|| "The agent didn't take the change.".into());
                    let summary = format!("Couldn't change '{title}' to {named}");
                    return failed("change_agent", summary, &why, Some(id));
                }
                let (took, not): (Vec<_>, Vec<_>) = words
                    .into_iter()
                    .partition(|(option, _)| made.iter().any(|(o, _, _)| o == option));
                let list = |w: Vec<(String, String)>| {
                    let names: Vec<_> = w.into_iter().map(|(_, name)| name).collect();
                    names.join(", ")
                };
                let named = list(took);
                if !not.is_empty() {
                    let why = problem.unwrap_or_else(|| "The agent didn't take it.".into());
                    problem = Some(format!("Not changed to {}. {why}", list(not)));
                }
                let out = done(
                    json!({ "changed": true, "agent": title, "model": is(is_model),
                            "effort": is(is_effort), "problem": problem,
                            "note": "For this agent only. A turn already running may finish on the old one." }),
                    "change_agent",
                    format!("Changed '{title}' to {named}"),
                    Some(id.clone()),
                );
                host.undoable(
                    out,
                    Undo::Config {
                        agent_id: id,
                        changes: made,
                    },
                )
            }),
        )
    }

    fn change_account(&self, agent: Agent, account: &str) -> ToolOutcome {
        let mut accounts = match self.core.accounts() {
            Ok(a) => a,
            Err(e) => return fail(&format!("{e:#}")),
        };
        accounts.retain(|a| a.provider == agent.provider);
        let names: Vec<(&str, &str)> = accounts
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        let Choice::One(i) = tools::choose(&names, account) else {
            return ok(json!({ "changed": false,
                              "why": "Ask the user which account they mean.",
                              "accounts": names.iter().map(|(_, n)| n).collect::<Vec<_>>() }));
        };
        let account = accounts.swap_remove(i);
        let title = clean(&agent.title, 80);
        let name = clean(&account.name, 60);
        if agent.account_id == account.id {
            return ok(json!({ "changed": false, "note": "It already uses that account." }));
        }
        if agent.status.is_busy() {
            return fail("The account can only be changed while the agent is idle. Wait for its turn to end, or stop it first.");
        }
        let core = self.core.clone();
        propose(
            "change_agent",
            format!(
                "Move '{title}' to the account {name} (a fresh session, told what happened so far)"
            ),
            Box::pin(async move {
                match core.switch_account(&agent.id, &account.id).await {
                    Ok(_) => done(
                        json!({ "changed": true, "agent": title, "account": name,
                                "note": "Its next turn starts a fresh session with a summary of the conversation." }),
                        "change_agent",
                        format!("Moved '{title}' to the account {name}"),
                        Some(agent.id),
                    ),
                    Err(e) => failed(
                        "change_agent",
                        format!("Couldn't move '{title}' to another account"),
                        &format!("Couldn't change the account: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        )
    }

    async fn open(
        &self,
        view: OpenView,
        agent: Option<&str>,
        project: Option<&str>,
        section: Option<String>,
    ) -> ToolOutcome {
        // A project opens its most urgent agent (the first of it in the sidebar).
        let from_project =
            match project {
                Some(q) => {
                    let known = self.known_projects().await;
                    let path = match self.project_by_query(&known, q) {
                        Ok(p) => p,
                        Err(o) => return *o,
                    };
                    let key = project_key(&path).to_string();
                    let found = match self.ordered_agents() {
                        Ok(list) => list
                            .into_iter()
                            .find(|a| project_key(&a.project_path) == key),
                        Err(e) => return fail(&e),
                    };
                    match found {
                        Some(a) => Some(a),
                        None => return fail(
                            "That project has no agents yet. Use start_agent to begin one there.",
                        ),
                    }
                }
                None => None,
            };
        // The diff review is always of an agent: without one named, the one on screen.
        let agent = if view == OpenView::Review && agent.is_none() && from_project.is_none() {
            Some("")
        } else {
            agent
        };
        let agent = match (from_project, agent) {
            (Some(a), _) => Some(a),
            (None, Some(q)) => match self.resolve_to_read(q) {
                Ok(a) => Some(a),
                Err(o) => return *o,
            },
            (None, None) => None,
        };
        if view == OpenView::Compare {
            if let Some(a) = &agent {
                if a.group_id.is_none() {
                    return fail("That agent isn't part of a comparison.");
                }
            }
        }
        let label = match view {
            OpenView::Agents => "agents",
            OpenView::MissionControl => "Mission Control",
            OpenView::Inbox => "the inbox",
            OpenView::Review => "the diff review",
            OpenView::Usage => "usage",
            OpenView::Schedules => "schedules",
            OpenView::Accounts => "accounts",
            OpenView::Settings => "settings",
            OpenView::Compare => "compare",
        };
        self.navigated(agent.as_ref().map(|a| a.id.as_str()));
        self.sink.emit(VaEvent::Navigate {
            view: view.as_str().into(),
            agent_id: agent.as_ref().map(|a| a.id.clone()),
            section: section.clone(),
        });
        let label = match &section {
            Some(sec) => format!("{label} ({sec})"),
            None => label.to_string(),
        };
        let summary = match &agent {
            Some(a) => format!("Opened {label} for '{}'", a.title),
            None => format!("Opened {label}"),
        };
        let agent_number = agent.as_ref().and_then(|a| self.agent_number(&a.id));
        done(
            json!({ "opened": view.as_str(), "section": section, "agentNumber": agent_number }),
            "open",
            summary,
            agent.map(|a| a.id),
        )
    }

    /// The agents of `events` that still exist, with a hit rate limit told apart from other
    /// errors, most urgent first.
    fn news_rows(&self, events: Vec<(String, Kind)>, ordered: &[Agent]) -> Vec<(Agent, Kind)> {
        let mut rows: Vec<(Agent, Kind)> = events
            .into_iter()
            .filter_map(|(id, kind)| {
                let a = ordered.iter().find(|a| a.id == id)?;
                let kind = match kind {
                    Kind::Errored if a.rate_limited => Kind::RateLimited,
                    k => k,
                };
                Some((a.clone(), kind))
            })
            .collect();
        rows.sort_by_key(|(_, k)| *k);
        rows
    }

    /// Every agent that wants the user, most urgent first, also from before this session.
    fn catch_up(&self) -> ToolOutcome {
        let ordered = match self.ordered_agents() {
            Ok(a) => a,
            Err(e) => return fail(&e),
        };
        // A fresh list keeps its numbers: catch_up shows only some agents, so renumbering
        // would quietly change the ones the model has. An old or missing list is renewed,
        // and the model is told.
        let (fresh, renewed) = {
            let nums = self.memory.numbers.lock();
            let fresh = nums.agents.is_fresh(Instant::now());
            (fresh, !fresh && nums.agents.is_set())
        };
        if !fresh {
            self.number_agents(&ordered);
        }
        let now = kvistcode_core::now_ms();
        let mut waiting: Vec<&Agent> = ordered.iter().filter(|a| needs_you(a).is_some()).collect();
        waiting.sort_by_key(|a| (order_rank(a), -a.last_activity_at));
        let total = waiting.len();
        waiting.truncate(news::MAX_CATCH_UP);
        let known = self.memory.mentioned.lock().clone();
        let rows: Vec<Value> = waiting
            .iter()
            .map(|a| {
                let items = match a.status {
                    AgentStatus::Error => self.core.items_page(&a.id, None, 20).unwrap_or_default(),
                    _ => Vec::new(),
                };
                terse(json!({
                    "number": self.agent_number(&a.id),
                    "title": clean(&a.title, 60),
                    "project": clean(&basename(&a.project_path), 40),
                    "needsYou": self.needs_words(a),
                    "asks": self.requests(&a.id, 300),
                    "blocked": blocked_reason(a, &items).map(terse),
                    "endOfLastMessage": a.last_message.as_deref().map(|m| ending(m, 200)),
                    "waitingOnHold": if a.queue_paused { a.queued_prompts } else { 0 },
                    "alreadyMentioned": known.get(&a.id) == Some(&a.last_activity_at),
                    "lastActivity": ago(now, a.last_activity_at),
                }))
            })
            .collect();
        let (rows, _) = fit(rows, MAX_LIST_CHARS);
        self.mention(waiting.iter().take(rows.len()).copied());
        self.news.lock().told();
        let working = ordered
            .iter()
            .filter(|a| matches!(a.status, AgentStatus::Working | AgentStatus::Starting))
            .count();
        let mut note = String::from(if rows.is_empty() {
            "Nothing waits for the user. list_agents shows everything."
        } else {
            "Most urgent first."
        });
        if renewed {
            note.push_str(
                " Agent numbers were renewed: numbers from earlier lists no longer apply.",
            );
        }
        if rows.iter().any(|r| r["number"].is_null()) {
            note.push_str(
                " An agent with no number is not in the last list; call list_agents for one.",
            );
        }
        ok(json!({
            "count": total,
            "omitted": total - rows.len(),
            "stillWorking": working,
            "agents": rows,
            "note": note,
        }))
    }

    /// The answer to a side question, to be told now. Somebody else's text, so it goes out as
    /// data like a tool result.
    fn side_answer_note(&self, a: &SideAnswer) -> News {
        let who = match self.agent_number(&a.agent_id) {
            Some(n) => format!("agent {n}"),
            None => "an agent".into(),
        };
        let title = self.core.agent(&a.agent_id).map(|a| a.title).ok();
        let (what, answer) = match &a.answer {
            Ok(text) => (
                "the answer to your question about",
                ending(text, MAX_SIDE_ANSWER),
            ),
            Err(why) => ("no answer came to your question about", clean(why, 200)),
        };
        let data = tools::wrap_long(
            json!({ "agent": title, "question": clean(&a.question, 200), "answer": answer }),
            MAX_SIDE_ANSWER + 10,
        );
        News {
            text: format!(
                "Kvistcode: {what} the work of {who}. Tell the user what it says now, in one to three short sentences."
            ),
            data: Some(data),
            say: true,
        }
    }

    async fn get_screen(&self) -> ToolOutcome {
        let s = self.screen.lock().clone();
        if s.view.is_empty() {
            return ok(
                json!({ "known": false, "note": "The window hasn't reported what it shows." }),
            );
        }
        let ordered = match self.ordered_agents() {
            Ok(a) => a,
            Err(e) => return fail(&e),
        };
        // The agent on screen may be archived (opened from the Archived list), which the numbered
        // list leaves out: look it up among all agents so the assistant still sees it.
        let all = self.core.agents().unwrap_or_default();
        let find = |id: &str| {
            ordered
                .iter()
                .find(|a| a.id == id)
                .or_else(|| all.iter().find(|a| a.id == id))
        };
        let focus = s.agent_id.clone().or_else(|| s.review_agent_id.clone());
        let focus_path = focus
            .as_deref()
            .and_then(find)
            .map(|a| a.project_path.clone());
        // Numbers come from the lists the model already has; with none yet, the agents' from
        // the order the user sees now.
        if !self.memory.numbers.lock().agents.is_set() {
            self.number_agents(&ordered);
        }
        let project_number = |path: &str| {
            let key = project_key(path);
            let nums = self.memory.numbers.lock();
            nums.projects
                .number_where(Instant::now(), |p| project_key(p) == key)
        };
        let describe = |id: &Option<String>| {
            id.as_deref().and_then(find).map(|a| {
                json!({
                    "archived": a.archived,
                    "number": self.agent_number(&a.id),
                    "id": a.id,
                    "title": a.title,
                    "provider": a.provider.as_str(),
                    "status": serde_json::to_value(a.status).unwrap_or(Value::Null),
                    "project": basename(&a.project_path),
                    "projectNumber": project_number(&a.project_path),
                })
            })
        };
        let comparison: Option<Vec<Value>> = s.compare_group_id.as_ref().map(|g| {
            ordered
                .iter()
                .filter(|a| a.group_id.as_ref() == Some(g))
                .take(8)
                .map(|a| {
                    json!({ "number": self.agent_number(&a.id), "id": a.id, "title": a.title,
                            "status": serde_json::to_value(a.status).unwrap_or(Value::Null) })
                })
                .collect()
        });
        let selected = s
            .selected_text
            .as_deref()
            .map(|t| clean(t, MAX_SELECTION_CHARS))
            .filter(|t| !t.trim().is_empty());
        ok(json!({
            "known": true,
            "screen": s.view,
            "agent": describe(&s.agent_id),
            "alsoShownTogether": s.shown_agent_ids.iter().filter(|id| Some(*id) != s.agent_id.as_ref())
                .take(8).map(|id| describe(&Some(id.clone()))).collect::<Vec<_>>(),
            "project": focus_path.as_deref().map(|p| json!({
                "name": basename(p),
                "number": project_number(p),
                "folderMissing": !std::path::Path::new(p).is_dir(),
            })),
            "settingsSection": s.settings_section,
            "missionControlTab": s.mission_tab,
            "diffReviewOf": describe(&s.review_agent_id),
            "comparison": comparison,
            "highlightedText": selected,
            "numbersNote": "A null number means it is not in your last list: call list_agents or list_projects to number it.",
        }))
    }

    fn number_projects(&self, known: &[String]) {
        let shown = known.iter().take(tools::MAX_LISTED_PROJECTS).cloned();
        self.memory
            .numbers
            .lock()
            .projects
            .set(shown.collect(), Instant::now());
    }

    async fn list_projects(&self) -> ToolOutcome {
        let known = self.known_projects().await;
        self.number_projects(&known);
        let mut agents = self.core.agents().unwrap_or_default();
        agents.retain(|a| !a.archived);
        let now = kvistcode_core::now_ms();
        let rows: Vec<Value> = known
            .iter()
            .take(tools::MAX_LISTED_PROJECTS)
            .enumerate()
            .map(|(i, p)| {
                let key = project_key(p);
                let of_it: Vec<&Agent> = agents
                    .iter()
                    .filter(|a| project_key(&a.project_path) == key)
                    .collect();
                let last = of_it.iter().map(|a| a.last_activity_at).max();
                terse(json!({
                    "number": i + 1, "name": clean(&basename(p), 60), "agents": of_it.len(),
                    "needYou": of_it.iter().filter(|a| needs_you(a).is_some()).count(),
                    "working": of_it.iter().filter(|a| a.status.is_busy()).count(),
                    "lastActivity": last.map(|t| ago(now, t)),
                }))
            })
            .collect();
        let (rows, _) = fit(rows, MAX_LIST_CHARS);
        ok(json!({ "count": known.len(), "omitted": known.len() - rows.len(), "projects": rows }))
    }

    async fn project_status(&self, query: &str) -> ToolOutcome {
        const MAX_SHOWN: usize = 8;
        let known = self.known_projects().await;
        let path = match self.project_by_query(&known, query) {
            Ok(p) => p,
            Err(o) => return *o,
        };
        let ordered = match self.ordered_agents() {
            Ok(a) => a,
            Err(e) => return fail(&e),
        };
        if !self.memory.numbers.lock().agents.is_set() {
            self.number_agents(&ordered);
        }
        let mut of_it = ordered;
        of_it.retain(|a| project_key(&a.project_path) == project_key(&path));
        of_it.sort_by_key(|a| (order_rank(a), -a.last_activity_at));
        let total = of_it.len();
        of_it.truncate(MAX_SHOWN);
        // GitHub and git side by side; what isn't there in time is said to be missing.
        let mut asked = tokio::task::JoinSet::new();
        for a in of_it.iter().filter(|a| a.branch.is_some()).cloned() {
            let host = self.clone();
            asked.spawn(async move {
                let (pr, unmerged) =
                    tokio::join!(host.pr.status(&a, false), host.core.unmerged_work(&a.id));
                (a.id, pr.pr.as_ref().map(pr_json), unmerged.ok().flatten())
            });
        }
        let mut found = HashMap::new();
        let waited = tokio::time::timeout(STATUS_WAIT, async {
            while let Some(r) = asked.join_next().await {
                if let Ok((id, pr, unmerged)) = r {
                    found.insert(id, (pr, unmerged));
                }
            }
        })
        .await;
        let now = kvistcode_core::now_ms();
        let rows: Vec<Value> = of_it
            .iter()
            .map(|a| {
                let items = self.core.items_page(&a.id, None, 60).unwrap_or_default();
                let git = found.get(&a.id);
                terse(json!({
                    "number": self.agent_number(&a.id),
                    "title": clean(&a.title, 60),
                    "lastTurn": outcome(a, last_turn(&items)),
                    "needsYou": self.needs_words(a),
                    "blocked": blocked_reason(a, &items).map(terse),
                    "endOfLastMessage": a.last_message.as_deref().map(|m| ending(m, 200)),
                    "pullRequest": git.and_then(|(pr, _)| pr.clone()),
                    "notMerged": git.and_then(|(_, u)| u.as_deref().map(|u| clean(u, 160))),
                    "gitUnknown": a.branch.is_some() && git.is_none(),
                    "lastActivity": ago(now, a.last_activity_at),
                }))
            })
            .collect();
        let (rows, _) = fit(rows, MAX_LIST_CHARS);
        ok(terse(json!({
            "project": basename(&path),
            "folderMissing": !std::path::Path::new(&path).is_dir(),
            "agentCount": total,
            "omitted": total - rows.len(),
            "agents": rows,
            "note": if total == 0 {
                Some("No agents work on this project.")
            } else if waited.is_err() {
                Some("Git or GitHub was too slow for the agents marked gitUnknown: say that, don't guess.")
            } else {
                None
            },
        })))
    }

    fn get_usage(&self) -> ToolOutcome {
        let accounts = match self.core.accounts() {
            Ok(a) => a,
            Err(e) => return fail(&format!("{e:#}")),
        };
        let now = kvistcode_core::now_ms();
        let window = |w: &Option<kvistcode_core::UsageWindow>| {
            w.as_ref().map(|w| {
                json!({
                    "usedPercent": w.used_percent.round(),
                    "windowHours": w.window_mins.map(|m| m / 60),
                    "resetsIn": w.resets_at.map(|r| ago_until(now, r)),
                })
            })
        };
        let rows: Vec<Value> = accounts
            .iter()
            .map(|a| {
                json!({
                    "account": a.name,
                    "provider": a.provider.as_str(),
                    "billing": billing_mode(a),
                    "plan": a.usage.as_ref().and_then(|u| u.plan.clone()),
                    "shortWindow": a.usage.as_ref().and_then(|u| window(&u.primary)),
                    "longWindow": a.usage.as_ref().and_then(|u| window(&u.secondary)),
                    // Claude's separate weekly limit for Fable agents (absent elsewhere).
                    "fableWeekly": a.usage.as_ref().and_then(|u| window(&u.fable)),
                })
            })
            .collect();
        let agents = self.core.agents().unwrap_or_default();
        let live: Vec<&Agent> = agents.iter().filter(|a| !a.archived).collect();
        let cost: f64 = live.iter().map(|a| a.cost_usd).sum();
        let mut top: Vec<&&Agent> = live.iter().collect();
        top.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
        let top: Vec<Value> = top
            .iter()
            .take(3)
            .map(|a| json!({ "title": a.title, "costUsd": (a.cost_usd * 100.0).round() / 100.0 }))
            .collect();
        ok(json!({
            "accounts": rows,
            "agentsCostUsd": (cost * 100.0).round() / 100.0,
            "mostExpensive": top,
            "dailyBudget": daily_budget(&self.core.budget_status()),
            "note": USAGE_NOTE,
        }))
    }

    async fn search_history(
        &self,
        query: &str,
        project: Option<&str>,
        days: Option<f64>,
    ) -> ToolOutcome {
        const MAX_ROWS: usize = 8;
        let only = match project {
            Some(p) => {
                let known = self.known_projects().await;
                match self.project_by_query(&known, p) {
                    Ok(p) => Some(project_key(&p).to_string()),
                    Err(o) => return *o,
                }
            }
            None => None,
        };
        let found = match self.core.search_conversations(query) {
            Ok(h) => h,
            Err(e) => return fail(&format!("{e:#}")),
        };
        let now = kvistcode_core::now_ms();
        let since = days.map(|d| now - (d.min(36_500.0) * 86_400_000.0) as i64);
        let agents = self.core.agents().unwrap_or_default();
        let mut rows = Vec::new();
        for g in &found.groups {
            let Some(a) = agents.iter().find(|a| a.id == g.agent_id) else {
                continue;
            };
            if only
                .as_deref()
                .is_some_and(|k| project_key(&a.project_path) != k)
            {
                continue;
            }
            // Two per conversation, so one long one doesn't crowd out the rest.
            let hits = g.hits.iter().filter(|h| since.is_none_or(|s| h.ts >= s));
            for h in hits.take(2) {
                let excerpt: String = h
                    .snippet
                    .chars()
                    .filter(|c| !matches!(c, '\u{1}' | '\u{2}'))
                    .collect();
                rows.push(terse(json!({
                    "agent": clean(&a.title, 60), "agentId": a.id,
                    "number": self.agent_number(&a.id), "archived": a.archived,
                    "project": basename(&a.project_path),
                    "from": match h.kind.as_str() {
                        "user_message" => "the user",
                        "agent_message" => "the agent",
                        _ => "its work",
                    },
                    "when": ago(now, h.ts),
                    "excerpt": clean(&excerpt, 300),
                })));
            }
        }
        rows.truncate(MAX_ROWS);
        let (rows, _) = fit(rows, MAX_LIST_CHARS);
        ok(terse(json!({
            "matches": rows.len(),
            "results": rows,
            "note": if found.indexing {
                Some("Older conversations are still being indexed, so there may be more.")
            } else if found.truncated {
                Some("There are more matches; more exact words narrow it down.")
            } else {
                None
            },
        })))
    }

    fn rename_agent(&self, query: &str, title: &str) -> ToolOutcome {
        let agent = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let title = clean(title, tools::MAX_TITLE_CHARS).replace('\n', " ");
        let title = title.trim().to_string();
        if title.is_empty() {
            return fail("The new title is empty.");
        }
        let summary = format!("Rename '{}' to '{}'", clean(&agent.title, 80), title);
        let host = self.clone();
        propose(
            "rename_agent",
            summary,
            Box::pin(async move {
                // Its title now: it may have changed while the card was up.
                let agent = host.core.agent(&agent.id).unwrap_or(agent);
                match host.core.rename_agent(&agent.id, &title) {
                    Ok(()) => {
                        let out = done(
                            json!({ "renamed": true, "title": title }),
                            "rename_agent",
                            format!("Renamed '{}' to '{}'", agent.title, title),
                            Some(agent.id.clone()),
                        );
                        host.undoable(
                            out,
                            Undo::Renamed {
                                agent_id: agent.id,
                                from: agent.title,
                                to: title,
                            },
                        )
                    }
                    Err(e) => failed(
                        "rename_agent",
                        format!("Couldn't rename '{}'", clean(&agent.title, 80)),
                        &format!("Couldn't rename it: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        )
    }

    fn mark_done(&self, query: &str) -> ToolOutcome {
        let before = match self.resolve(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let title = clean(&before.title, 80);
        if let Err(e) = self.core.acknowledge_agent(&before.id) {
            return failed(
                "mark_done",
                format!("Couldn't mark '{title}' done"),
                &format!("Couldn't mark it done: {e:#}"),
                Some(before.id),
            );
        }
        let after = self.core.agent(&before.id).ok();
        // An approval, a question or a hold isn't dismissed by it.
        let still = after.as_ref().and_then(|a| self.needs_words(a));
        let out = done(
            terse(json!({ "markedDone": true, "agent": title, "stillNeedsYou": still })),
            "mark_done",
            format!("Marked '{title}' done"),
            Some(before.id.clone()),
        );
        match after.and_then(|a| a.acknowledged_at) {
            Some(at) => self.undoable(
                out,
                Undo::MarkedDone {
                    agent_id: before.id,
                    at,
                    before: before.acknowledged_at,
                    unread: before.unread,
                },
            ),
            None => out,
        }
    }

    /// How the assistant talks. The action log shows it, and the user can edit or clear it in
    /// Settings.
    fn set_speaking_style(&self, style: String) -> ToolOutcome {
        let mut from = String::new();
        let saved = self.core.update_settings(|s| {
            from = std::mem::replace(&mut s.voice_assistant.speaking_style, style.clone());
        });
        if let Err(e) = saved {
            return failed(
                "set_speaking_style",
                "Couldn't save how to talk".into(),
                &format!("Couldn't save how to talk: {e:#}"),
                None,
            );
        }
        let (named, summary) = if style.is_empty() {
            ("normal", "Went back to the normal way of talking".into())
        } else {
            (
                style.as_str(),
                format!("Will talk like this from now on: {style}"),
            )
        };
        let out = done(
            json!({ "saved": true, "style": named }),
            "set_speaking_style",
            summary,
            None,
        );
        self.undoable(out, Undo::Style { from, to: style })
    }

    fn remember(&self, note: String) -> ToolOutcome {
        let (mut full, mut known) = (false, false);
        let saved = self.core.update_settings(|s| {
            let notes = &mut s.voice_assistant.notes;
            known = notes.iter().any(|n| n.eq_ignore_ascii_case(&note));
            full = notes.len() >= tools::MAX_NOTES;
            if !known && !full {
                notes.push(note.clone());
            }
        });
        if let Err(e) = saved {
            return failed(
                "remember",
                "Couldn't save that".into(),
                &format!("Couldn't save it: {e:#}"),
                None,
            );
        }
        if known {
            return ok(json!({ "saved": true, "note": "That was remembered already." }));
        }
        if full {
            return fail(&format!(
                "Not saved: {} things are remembered already. Ask the user what can be forgotten.",
                tools::MAX_NOTES
            ));
        }
        let out = done(
            json!({ "saved": true, "remembered": note }),
            "remember",
            format!("Will remember: {note}"),
            None,
        );
        self.undoable(out, Undo::Remembered { note })
    }

    fn forget(&self, said: &str) -> ToolOutcome {
        let notes = match self.core.settings() {
            Ok(s) => s.voice_assistant.notes,
            Err(e) => return fail(&format!("{e:#}")),
        };
        if notes.is_empty() {
            return fail("Nothing is remembered.");
        }
        let options: Vec<(&str, &str)> = notes.iter().map(|n| (n.as_str(), n.as_str())).collect();
        let Choice::One(at) = tools::choose(&options, said) else {
            return ok(json!({ "forgotten": false,
                              "why": "Ask the user which of these to forget, then give its words.",
                              "remembered": notes }));
        };
        let note = notes[at].clone();
        if let Err(e) = self
            .core
            .update_settings(|s| s.voice_assistant.notes.retain(|n| *n != note))
        {
            return failed(
                "forget",
                "Couldn't forget that".into(),
                &format!("Couldn't forget it: {e:#}"),
                None,
            );
        }
        let out = done(
            json!({ "forgotten": note }),
            "forget",
            format!("Forgot: {note}"),
            None,
        );
        self.undoable(out, Undo::Forgot { note, at })
    }

    async fn undo_last(&self) -> ToolOutcome {
        // The latest action failed and the one before it was named: only the user can say
        // that they mean that one.
        {
            let mut turn = self.turn.lock();
            if turn.ask_first == Some(turn.count) {
                return fail("Nothing was undone. Ask the user first whether to undo the action before the failed one, and wait for the answer.");
            }
            let failed = self.memory.undo.lock().last_failed();
            turn.ask_first = failed.then_some(turn.count);
        }
        match undo::undo(&self.core, &self.memory.undo, None).await {
            // The same action again, marked as undone: the panel changes its row.
            Ok(action) => ToolOutcome {
                output: tools::wrap_data(json!({ "undone": action.summary })),
                action: Some(action),
                pending: None,
            },
            Err(why) => fail(&why),
        }
    }

    /// An action that can be taken back.
    pub(super) fn undoable(&self, mut outcome: ToolOutcome, how: Undo) -> ToolOutcome {
        if let Some(a) = &mut outcome.action {
            a.can_undo = true;
            self.memory.undo.lock().push(a.clone(), how);
        }
        outcome
    }

    /// What every action goes through, also one the user confirmed first: work given by voice
    /// makes the agent the user's own, and "undo that" means the latest action, even when it
    /// can't be taken back.
    fn settle(&self, mut outcome: ToolOutcome) -> ToolOutcome {
        if let Some(p) = outcome.pending.take() {
            let (host, run) = (self.clone(), p.run);
            outcome.pending = Some(PendingAction {
                run: Box::pin(async move { host.settle(run.await) }),
                ..p
            });
        }
        if let Some(a) = outcome.action.as_ref().filter(|a| !a.ok) {
            if !SHOWS_ONLY.contains(&a.kind.as_str()) {
                self.memory.undo.lock().push(a.clone(), Undo::Failed);
            }
        }
        if let Some(a) = outcome.action.as_ref().filter(|a| a.ok && !a.undone) {
            if let (true, Some(id)) = (GIVES_WORK.contains(&a.kind.as_str()), &a.agent_id) {
                self.memory.mark_mine(id);
            }
            let mut log = self.memory.undo.lock();
            if !SHOWS_ONLY.contains(&a.kind.as_str()) && !log.has(&a.id) {
                let why = match a.kind.as_str() {
                    "send_message" | "follow_up_on" => "The agent already has that message, so it can't be taken back. It can be stopped.",
                    "stop_agent" => "A stopped turn can't be taken back. A message to the agent makes it go on.",
                    _ => "That can't be taken back by voice.",
                };
                log.push(a.clone(), Undo::Cannot(why.into()));
            }
        }
        outcome
    }

    fn request_approval(&self, query: &str) -> ToolOutcome {
        let agent = match self.resolve_to_read(query) {
            Ok(a) => a,
            Err(o) => return *o,
        };
        let asks = self.requests(&agent.id, 600);
        let blocked = start_waits(&agent).and_then(|_| blocked_reason(&agent, &[]));
        if asks.is_empty() && blocked.is_none() {
            return ok(
                json!({ "pending": false, "note": "That agent waits for nothing the user has to approve." }),
            );
        }
        let what = match &blocked {
            Some(_) if asks.is_empty() => "what holds up",
            _ => "what waits in",
        };
        self.navigated(Some(&agent.id));
        self.sink.emit(VaEvent::Navigate {
            view: "agents".into(),
            agent_id: Some(agent.id.clone()),
            section: None,
        });
        done(
            terse(
                json!({ "pending": true, "asks": asks, "blocked": blocked.map(terse),
                    "instruction": "Tell the user to look at it on screen. You cannot approve, deny or raise a limit." }),
            ),
            "request_approval_review",
            format!("Opened {what} '{}'", clean(&agent.title, 80)),
            Some(agent.id),
        )
    }

    /// "This agent" is now the one that was just opened for the user.
    fn navigated(&self, agent_id: Option<&str>) {
        if let Some(id) = agent_id {
            self.turn.lock().focus = Some(id.to_string());
        }
    }
}

trait WithKind {
    fn with_kind(self, kind: &str) -> Self;
}

impl WithKind for ToolOutcome {
    fn with_kind(mut self, kind: &str) -> Self {
        // An undone action keeps the kind of what was undone.
        if let Some(a) = self.action.as_mut().filter(|a| !a.undone) {
            a.kind = kind.into();
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kvistcode_core::SubAgent;

    fn call(status: ToolStatus, sub: Option<SubAgent>) -> TimelineItem {
        TimelineItem {
            id: "i".into(),
            agent_id: "a".into(),
            seq: 1,
            ts: 0,
            body: ItemBody::ToolCall {
                tool_call_id: "t".into(),
                title: "Task".into(),
                tool_kind: kvistcode_core::ToolKind::Other,
                status,
                locations: vec![],
                diffs: vec![],
                output: String::new(),
                command: None,
                images: vec![],
                subagent: sub,
                parent_tool_call_id: None,
            },
        }
    }

    fn status(spent: f64, limit: Option<f64>) -> kvistcode_core::budget::BudgetStatus {
        kvistcode_core::budget::BudgetStatus {
            day: "2026-11-01".into(),
            today_usd: spent,
            daily_budget_usd: limit,
            today_tokens: 0,
            daily_budget_tokens: None,
            today_turns: 0,
            daily_budget_turns: None,
            level: kvistcode_core::budget::level(spent, limit),
        }
    }

    #[test]
    fn the_daily_budget_left_never_goes_below_zero_and_is_null_without_a_limit() {
        let b = daily_budget(&status(3.456, Some(10.0)));
        assert_eq!(b["spentTodayUsd"], 3.46);
        assert_eq!(b["limitUsd"], 10.0);
        assert_eq!(b["leftUsd"], 6.54);
        assert_eq!(daily_budget(&status(12.0, Some(10.0)))["leftUsd"], 0.0);
        let none = daily_budget(&status(2.0, None));
        assert!(none["limitUsd"].is_null() && none["leftUsd"].is_null());
        assert!(daily_budget(&status(2.0, Some(0.0)))["leftUsd"].is_null());
    }

    #[test]
    fn the_usage_note_says_the_daily_budget_is_not_a_bill() {
        for must in [
            "dailyBudget counts every agent's usage at API prices",
            "subscription agents included",
            "not what any key is billed",
            "month ledger",
        ] {
            assert!(USAGE_NOTE.contains(must), "{must}");
        }
        // The old advice to report the daily budget as the API balance is gone.
        assert!(!USAGE_NOTE.contains("report the daily budget"));
    }

    fn agent_with(status: AgentStatus) -> Agent {
        serde_json::from_value(json!({
            "id": "a", "title": "t", "provider": "claude", "accountId": "acc",
            "projectPath": "/p", "cwd": "/p", "worktree": false, "status": status,
            "running": false, "createdAt": 0, "updatedAt": 0, "lastActivityAt": 0,
            "costUsd": 0.0, "tokensUsed": 0, "unread": false, "archived": false,
            "pendingPermissions": 0
        }))
        .expect("a minimal agent")
    }

    #[test]
    fn the_order_rank_follows_what_needs_the_user() {
        let mut waiting = agent_with(AgentStatus::Working);
        waiting.pending_permissions = 1;
        assert_eq!(order_rank(&waiting), 0);
        assert_eq!(order_rank(&agent_with(AgentStatus::NeedsPermission)), 0);
        assert_eq!(order_rank(&agent_with(AgentStatus::Error)), 3);
        let mut limited = agent_with(AgentStatus::Idle);
        limited.rate_limited = true;
        assert_eq!(order_rank(&limited), 2);
        let mut unread = agent_with(AgentStatus::Idle);
        unread.unread = true;
        assert_eq!(order_rank(&unread), 4);
        // "Done" in triage dismisses it until the agent does something new.
        unread.acknowledged_at = Some(10);
        unread.last_activity_at = 10;
        assert_eq!(order_rank(&unread), 6);
        assert_eq!(order_rank(&agent_with(AgentStatus::Working)), 5);
        assert_eq!(order_rank(&agent_with(AgentStatus::Starting)), 5);
        assert_eq!(order_rank(&agent_with(AgentStatus::Idle)), 6);
    }

    #[test]
    fn counts_running_subagents() {
        let plain = SubAgent::default();
        let bg = SubAgent {
            background: true,
            ..Default::default()
        };
        let ctl = SubAgent {
            control: true,
            ..Default::default()
        };
        let items = vec![
            call(ToolStatus::InProgress, Some(plain.clone())),
            call(ToolStatus::Completed, Some(plain)),
            call(ToolStatus::Completed, Some(bg)),
            call(ToolStatus::InProgress, Some(ctl)),
            call(ToolStatus::InProgress, None),
        ];
        assert_eq!(running_subagents(&items, true), 2);
        assert_eq!(running_subagents(&items, false), 1);
    }

    #[test]
    fn identical_starts_within_two_minutes_are_duplicates() {
        let t0 = Instant::now();
        let mut recent = vec![("p\0fix".to_string(), t0, "agent-1".to_string())];
        assert_eq!(
            find_duplicate(&mut recent, "p\0fix", t0).as_deref(),
            Some("agent-1")
        );
        assert_eq!(find_duplicate(&mut recent, "p\0other", t0), None);
        let later = t0 + DUPLICATE_WINDOW;
        assert_eq!(find_duplicate(&mut recent, "p\0fix", later), None);
        assert!(recent.is_empty());
    }

    #[test]
    fn assistant_agents_always_ask() {
        assert_eq!(ASSISTANT_AGENT_MODE, "ask");
    }

    #[test]
    fn relative_times() {
        assert_eq!(ago(100_000, 90_000), "just now");
        assert_eq!(ago(10 * 60_000, 0), "10 min ago");
        assert_eq!(ago(3 * 3_600_000, 0), "3 h ago");
    }

    #[test]
    fn needs_you_agrees_with_the_sidebar() {
        let mut done = agent_with(AgentStatus::Stopped);
        done.unread = true;
        assert_eq!(needs_you(&done).as_deref(), Some("finished, not yet read"));
        // "Done" in triage dismisses it until the agent does something new.
        done.acknowledged_at = Some(done.last_activity_at);
        assert_eq!(needs_you(&done), None);
        let mut err = agent_with(AgentStatus::Error);
        err.acknowledged_at = Some(0);
        assert_eq!(needs_you(&err), None);
        // Approvals and spending holds stay until answered, acknowledged or not.
        let mut held = agent_with(AgentStatus::Idle);
        held.acknowledged_at = Some(0);
        held.budget_hold = Some(
            serde_json::from_value(json!({
                "scope": "daily", "metric": "cost", "spent": 5.0, "cap": 5.0, "since": 0
            }))
            .expect("a hold"),
        );
        assert!(needs_you(&held).unwrap().contains("spending limit"));
        let mut trust = agent_with(AgentStatus::Idle);
        trust.worktree_setup =
            Some(serde_json::from_value(json!({ "status": "needs_trust" })).expect("setup"));
        assert!(needs_you(&trust).unwrap().contains("worktree setup"));
        assert_eq!(order_rank(&trust), 0);
        let mut archived = agent_with(AgentStatus::Error);
        archived.archived = true;
        assert_eq!(needs_you(&archived), None);
    }

    #[test]
    fn a_helper_names_its_main_agent() {
        let mut main = agent_with(AgentStatus::Working);
        main.id = "main".into();
        main.title = "Fix login".into();
        let mut helper = agent_with(AgentStatus::Working);
        helper.id = "h".into();
        helper.parent_id = Some("main".into());
        let listed = vec![helper.clone(), main.clone()];
        assert_eq!(
            helper_of(&helper, &listed),
            Some(json!({ "number": 2, "title": "Fix login" }))
        );
        assert_eq!(helper_of(&main, &listed), None);
        // A main agent that isn't listed (archived) isn't guessed.
        assert_eq!(helper_of(&helper, &[helper.clone()]), None);
    }

    fn account(id: &str, provider: &str, name: &str, system: bool) -> Account {
        serde_json::from_value(json!({
            "id": id, "provider": provider, "name": name, "color": "#fff",
            "authKind": "default", "isSystem": system, "createdAt": 0
        }))
        .expect("an account")
    }

    #[test]
    fn the_assistant_starts_local_and_custom_agents_too() {
        let accounts = vec![
            account("system-claude", "claude", "System", true),
            account("work", "claude", "Work", false),
            account("ollama", "local", "Ollama on the desk", false),
            account("system-custom", "custom", "Default", true),
        ];
        let custom: Vec<CustomAgent> = serde_json::from_value(json!([
            { "id": "c1", "name": "Aider", "command": "aider" },
            { "id": "c2", "name": "Old bot", "command": "bot", "enabled": false },
        ]))
        .expect("custom agents");
        let pick = |p: &str, a: Option<&str>| pick_start(p, a, &accounts, &custom);
        assert_eq!(
            pick("claude", None).unwrap(),
            (Provider::Claude, "system-claude".into(), None)
        );
        assert_eq!(pick("claude", Some("work")).unwrap().1, "work");
        assert_eq!(
            pick("local", None).unwrap(),
            (Provider::Local, "ollama".into(), None)
        );
        // The only enabled custom agent, or the one named; a disabled one never.
        assert_eq!(
            pick("custom", None).unwrap(),
            (Provider::Custom, "system-custom".into(), Some("c1".into()))
        );
        assert_eq!(
            pick("custom", Some("aider")).unwrap().2.as_deref(),
            Some("c1")
        );
        assert!(pick("custom", Some("old bot")).is_err());
        assert!(pick("codex", None)
            .unwrap_err()
            .contains("No Codex account"));
        // An account is never guessed.
        let accounts = vec![
            account("a", "claude", "Work old", true),
            account("b", "claude", "Work", false),
            account("c", "claude", "Home", false),
        ];
        let pick = |said: &str| pick_start("claude", Some(said), &accounts, &[]);
        assert_eq!(pick("work").unwrap().1, "b", "its exact name");
        assert_eq!(pick("the old one").unwrap().1, "a");
        assert_eq!(pick("my home account").unwrap().1, "c");
        let accounts = vec![
            account("a", "claude", "Work one", true),
            account("b", "claude", "Work two", false),
        ];
        let pick = |said: &str| pick_start("claude", Some(said), &accounts, &[]);
        for said in ["work", "2", "private"] {
            let why = pick(said).unwrap_err();
            assert!(why.contains("Work one, Work two"), "{said}: {why}");
        }
        // The arguments take every provider the core knows.
        for p in ["local", "custom", "cursor"] {
            let args = format!(r#"{{"provider":"{p}","project":"1","prompt":"go"}}"#);
            assert!(
                super::super::tools::parse_call("start_agent", &args).is_ok(),
                "{p}"
            );
        }
    }
    fn said(text: &str, mid_turn: bool) -> TimelineItem {
        TimelineItem {
            body: ItemBody::UserMessage {
                text: text.into(),
                attachments: Vec::new(),
                mid_turn,
                automatic: false,
                steer: None,
            },
            ..call(ToolStatus::Completed, None)
        }
    }

    fn notice(level: NoticeLevel, text: &str) -> TimelineItem {
        TimelineItem {
            body: ItemBody::Notice {
                level,
                text: text.into(),
                resend: None,
            },
            ..call(ToolStatus::Completed, None)
        }
    }

    fn ran(cmd: &str, how: ToolStatus, out: &str) -> TimelineItem {
        let mut i = call(how, None);
        if let ItemBody::ToolCall {
            command, output, ..
        } = &mut i.body
        {
            *command = Some(cmd.into());
            *output = out.into();
        }
        i
    }

    fn held(a: &mut Agent) {
        a.budget_hold = Some(
            serde_json::from_value(
                json!({ "scope": "daily", "metric": "cost", "spent": 5.0249, "cap": 5.0, "since": 0 }),
            )
            .unwrap(),
        );
    }

    #[test]
    fn a_long_list_stops_before_the_result_is_cut() {
        let rows: Vec<Value> = (0..60)
            .map(|i| json!({ "number": i, "title": "x".repeat(120) }))
            .collect();
        let (shown, left) = fit(rows, MAX_LIST_CHARS);
        assert!(left > 0 && shown.len() + left == 60);
        let out = tools::wrap_data(json!({ "agents": shown, "omitted": left }));
        assert!(out.chars().count() <= tools::MAX_RESULT_CHARS);
        assert!(serde_json::from_str::<Value>(&out).unwrap()["truncated"].is_null());
        assert_eq!(fit(vec![json!(1)], 10), (vec![json!(1)], 0));
    }

    #[test]
    fn what_says_nothing_is_left_out() {
        let row =
            json!({ "a": null, "b": false, "c": 0, "d": [], "e": "", "f": "x", "g": 2, "h": true });
        assert_eq!(terse(row), json!({ "f": "x", "g": 2, "h": true }));
    }

    #[test]
    fn one_agents_details_always_stay_readable() {
        let nasty = "line \"quoted\"\n".repeat(400);
        let mut data = json!({
            "id": "a", "title": nasty, "endOfLastMessage": nasty, "task": nasty,
            "asks": [nasty, nasty, nasty], "otherCommands": [nasty], "filesChanged": [nasty],
        });
        shorten(&mut data, MAX_LIST_CHARS);
        let out = tools::wrap_long(data, MAX_MESSAGE_CHARS + 100);
        assert!(out.chars().count() <= tools::MAX_RESULT_CHARS, "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v["truncated"].is_null() && v["data"]["leftOut"].is_string());
        assert!(v["data"]["asks"].as_array().unwrap().len() == 3);
        // Short ones keep everything.
        let mut data = json!({ "id": "a", "task": "t" });
        shorten(&mut data, MAX_LIST_CHARS);
        assert_eq!(data, json!({ "id": "a", "task": "t" }));
    }

    #[test]
    fn the_last_turn_begins_with_the_users_message() {
        let items = [
            said("first", false),
            ran("cargo test", ToolStatus::Completed, "ok"),
            said("second", false),
            said("and this", true),
            ran("ls", ToolStatus::Completed, ""),
        ];
        assert_eq!(last_turn(&items).len(), 3);
        assert_eq!(last_turn(&items[4..]).len(), 1);
        assert!(last_turn(&[]).is_empty());
    }

    #[test]
    fn how_a_turn_ended_is_told_truthfully() {
        let turn = [said("go", false)];
        let of = |s| outcome(&agent_with(s), &turn);
        assert_eq!(of(AgentStatus::Idle), "finished its turn");
        assert_eq!(of(AgentStatus::Working), "still working");
        assert_eq!(of(AgentStatus::NeedsPermission), "waiting for the user");
        assert_eq!(of(AgentStatus::Error), "stuck, see blocked");
        assert_eq!(
            of(AgentStatus::Interrupted),
            "cut off before it was finished"
        );
        let stopped = [
            said("go", false),
            notice(NoticeLevel::Info, "Turn cancelled"),
        ];
        assert!(outcome(&agent_with(AgentStatus::Idle), &stopped).starts_with("stopped"));
        assert_eq!(
            outcome(&agent_with(AgentStatus::Idle), &[]),
            "not given a task yet"
        );
        let mut a = agent_with(AgentStatus::Idle);
        held(&mut a);
        assert_eq!(outcome(&a, &turn), "stuck, see blocked");
    }

    #[test]
    fn checks_are_told_apart_from_other_commands() {
        for c in [
            "cargo test --workspace",
            "npm run build",
            "npx tsc --noEmit",
        ] {
            assert!(is_check(c), "{c}");
        }
        for c in ["ls -la", "git status", "cat latest.txt"] {
            assert!(!is_check(c), "{c}");
        }
        let row = command_row(&ran(
            "cargo test",
            ToolStatus::Failed,
            "running\n2 failed\n\n",
        ));
        assert_eq!(
            row,
            Some(json!({ "command": "cargo test", "result": "failed", "lastLine": "2 failed" }))
        );
        assert_eq!(command_row(&said("x", false)), None);
    }

    #[test]
    fn a_stuck_agent_says_why() {
        let why = |a: &Agent, items: &[TimelineItem]| {
            blocked_reason(a, items).map(|v| v["why"].as_str().unwrap().to_string())
        };
        assert_eq!(why(&agent_with(AgentStatus::Idle), &[]), None);
        let mut a = agent_with(AgentStatus::Idle);
        held(&mut a);
        assert!(why(&a, &[]).unwrap().contains("spending limit"));
        assert_eq!(
            blocked_reason(&a, &[]).unwrap()["limit"],
            "daily limit: 5.02 of 5 US dollars"
        );
        assert!(start_waits(&a).unwrap().contains("spending limit"));
        let mut a = agent_with(AgentStatus::Error);
        let items = [
            notice(NoticeLevel::Error, "The login has expired"),
            notice(NoticeLevel::Info, "Session ended"),
        ];
        assert_eq!(
            blocked_reason(&a, &items).unwrap()["error"],
            "The login has expired"
        );
        a.rate_limited = true;
        assert!(why(&a, &items).unwrap().contains("usage limit"));
        let mut a = agent_with(AgentStatus::Idle);
        a.worktree_setup = serde_json::from_value(
            json!({ "status": "needs_trust", "setupCommand": "npm ci", "startedAt": 0 }),
        )
        .ok();
        assert!(a.worktree_setup.is_some(), "the setup's shape changed");
        assert_eq!(blocked_reason(&a, &[]).unwrap()["script"], "npm ci");
        assert!(waits(&a) && start_waits(&a).unwrap().contains("setup script"));
    }

    #[test]
    fn secrets_and_connected_tools_are_answered_on_screen() {
        let field = |secret: bool| -> QuestionField {
            serde_json::from_value(json!({ "id": "k", "kind": "text", "secret": secret })).unwrap()
        };
        assert!(on_screen_only(None, &[field(false)]).is_none());
        assert!(on_screen_only(None, &[field(false), field(true)])
            .unwrap()
            .contains("secret"));
        assert!(on_screen_only(Some("github"), &[field(false)]).is_some());
    }

    #[test]
    fn a_waiting_message_is_found_by_number_or_words() {
        let mut a = agent_with(AgentStatus::Working);
        let q = |id: &str, text: &str| kvistcode_core::QueuedPrompt {
            id: id.into(),
            text: text.into(),
            attachments: 0,
        };
        a.queue = vec![q("1", "Add tests")];
        let id = |a: &Agent, said| pick_queued(a, said, None).map(|m| m.id.clone()).ok();
        assert_eq!(id(&a, None).as_deref(), Some("1"));
        a.queue
            .extend([q("2", "Update the docs"), q("3", "Fix the docs link")]);
        assert_eq!(id(&a, None), None, "which one?");
        assert_eq!(id(&a, Some("2")).as_deref(), Some("2"));
        assert_eq!(id(&a, Some("message 3")).as_deref(), Some("3"));
        assert_eq!(id(&a, Some("LINK")).as_deref(), Some("3"));
        assert_eq!(id(&a, Some("docs")), None, "two have it");
        assert_eq!(id(&a, Some("9")), None);
        // Numbers mean the messages as they were told, also when the first has started since.
        let mut told = Listing::default();
        told.set(vec!["1".into(), "2".into(), "3".into()], Instant::now());
        a.queue.remove(0);
        let by = |n: &str| pick_queued(&a, Some(n), Some(&told)).map(|m| m.id.as_str());
        assert_eq!(by("2"), Ok("2"));
        assert_eq!(by("message 3"), Ok("3"));
        assert!(by("1").unwrap_err().contains("isn't waiting any more"));
        assert!(by("4").unwrap_err().contains("which waiting message"));
    }

    #[test]
    fn what_became_of_a_waiting_message_is_told_truthfully() {
        let q = |id: &str, text: &str| kvistcode_core::QueuedPrompt {
            id: id.into(),
            text: text.into(),
            attachments: 0,
        };
        let old = [q("1", "a"), q("2", "b")];
        let mut a = agent_with(AgentStatus::Working);
        let state = |a: &Agent| queue_state(a, Some(&old[1]), &old).0;
        a.queue = vec![q("1", "a")];
        assert!(state(&a).starts_with("sent"));
        a.queue = vec![q("2", "b"), q("1", "a")];
        assert!(state(&a).starts_with("next in line"));
        // Put back on hold under a new id.
        a.queue = vec![q("9", "b"), q("1", "a")];
        a.queue_paused = true;
        assert!(state(&a).starts_with("on hold"));
        a.queue.clear();
        a.queue_paused = false;
        held(&mut a);
        assert!(state(&a).contains("spending limit"));
        assert!(queue_state(&a, None, &old).0.contains("spending limit"));
    }

    #[test]
    fn a_model_is_picked_only_when_it_exists() {
        let o: ConfigOption = serde_json::from_value(json!({
            "id": "model", "name": "Model", "currentValue": "a",
            "options": [{ "value": "a", "name": "Opus 5" }, { "value": "b", "name": "Sonnet 5" }]
        }))
        .unwrap();
        assert!(is_model(&o) && !is_effort(&o));
        assert_eq!(
            pick_choice(&o, "sonnet").ok(),
            Some(("b".into(), "Sonnet 5".into()))
        );
        let Err(no) = pick_choice(&o, "gemini") else {
            panic!()
        };
        assert!(no.output.contains("Opus 5") && no.output.contains("Sonnet 5"));
    }

    #[test]
    fn old_news_is_not_told() {
        let idle = agent_with(AgentStatus::Idle);
        let busy = agent_with(AgentStatus::Working);
        let asks = agent_with(AgentStatus::NeedsPermission);
        assert!(still_so(&asks, Kind::NeedsYou) && !still_so(&idle, Kind::NeedsYou));
        assert!(still_so(&idle, Kind::Finished) && !still_so(&busy, Kind::Finished));
        assert!(!still_so(&idle, Kind::Errored));
        assert!(still_so(&agent_with(AgentStatus::Error), Kind::Errored));
        assert!(still_so(&busy, Kind::Resumed));
    }

    #[test]
    fn a_forgotten_conversation_keeps_what_is_the_users() {
        let m = HostMemory::default();
        m.mark_mine("a");
        m.starting.lock().insert("k".into());
        m.recent
            .lock()
            .push(("k".into(), Instant::now(), "a".into()));
        m.mentioned.lock().insert("a".into(), 1);
        m.numbers
            .lock()
            .agents
            .set(vec!["a".into()], Instant::now());
        m.clear();
        assert!(m.mine.lock().contains("a") && m.starting.lock().contains("k"));
        assert!(m.recent.lock().is_empty() && m.mentioned.lock().is_empty());
        assert!(!m.numbers.lock().agents.is_set());
        assert!(!m.undo.lock().has("a"));
    }

    /// The tools against a real core with python mock agents.
    #[cfg(unix)]
    mod live {
        use super::*;
        use kvistcode_core::{EventSink, KvistcodeEvent};

        struct Quiet;
        impl EventSink for Quiet {
            fn emit(&self, _: KvistcodeEvent) {}
        }
        impl VaSink for Quiet {
            fn emit(&self, _: VaEvent) {}
        }

        struct Rig {
            host: KvistcodeTools,
            dir: std::path::PathBuf,
        }

        impl Drop for Rig {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.dir);
            }
        }

        impl Rig {
            /// `mode`: one of `mock_modes.py`.
            fn new(mode: &str) -> Rig {
                Rig::with("mock_modes.py", mode)
            }

            fn with(mock: &str, mode: &str) -> Rig {
                std::env::set_var("KVISTCODE_SECRETS", "memory");
                let dir =
                    std::env::temp_dir().join(format!("kvistcode-host-{}", uuid::Uuid::new_v4()));
                let shop = dir.join("shop");
                std::fs::create_dir_all(&shop).unwrap();
                let core = Core::open(dir.join("core"), Arc::new(Quiet)).unwrap();
                let mock = format!(
                    "{}/../kvistcode-core/tests/{mock}",
                    env!("CARGO_MANIFEST_DIR")
                );
                let mut settings = core.settings().unwrap();
                settings.custom_agents = vec![CustomAgent {
                    id: "mock".into(),
                    name: "Mock".into(),
                    command: "python3".into(),
                    args: vec![mock, mode.into()],
                    env: vec![],
                    color: "#B39DDB".into(),
                    enabled: true,
                }];
                settings.recent_projects = vec![shop.to_string_lossy().into_owned()];
                core.save_settings(settings).unwrap();
                let host = KvistcodeTools::new(
                    PrCache::default(),
                    core,
                    Arc::new(Quiet),
                    Arc::default(),
                    Arc::default(),
                    Arc::default(),
                );
                host.turn_started();
                Rig { host, dir }
            }

            /// A call, confirmed at once if it asks.
            async fn call(&self, name: &str, args: Value) -> ToolOutcome {
                let o = self.host.call(name.into(), args.to_string()).await;
                match o.pending {
                    Some(p) => p.run.await,
                    None => o,
                }
            }

            async fn data(&self, name: &str, args: Value) -> Value {
                let o = self.call(name, args).await;
                let v: Value = serde_json::from_str(&o.output).expect("readable JSON");
                assert!(v["truncated"].is_null(), "{}", o.output);
                v["data"].clone()
            }

            async fn start(&self, prompt: &str) -> String {
                let d = self
                    .data(
                        "start_agent",
                        json!({ "provider": "custom", "project": "shop", "prompt": prompt }),
                    )
                    .await;
                assert_eq!(d["started"], true, "{d}");
                d["id"].as_str().unwrap().to_string()
            }

            async fn until(&self, id: &str, want: impl Fn(&Agent) -> bool) -> Agent {
                for _ in 0..300 {
                    let a = self.host.core.agent(id).unwrap();
                    if want(&a) {
                        return a;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                panic!("waited too long: {:?}", self.host.core.agent(id).unwrap());
            }

            async fn close(self) {
                self.host.core.shutdown().await;
            }
        }

        fn idle(a: &Agent) -> bool {
            a.status == AgentStatus::Idle
        }

        fn asks(a: &Agent) -> bool {
            a.status == AgentStatus::NeedsPermission
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_agent_is_started_once_and_told_about() {
            let rig = Rig::new("normal");
            let args = json!({ "provider": "custom", "project": "shop", "prompt": "say hi" });
            let card = rig.host.call("start_agent".into(), args.to_string()).await;
            let p = card.pending.expect("a card");
            assert!(
                p.summary.contains("in shop (asks before acting"),
                "{}",
                p.summary
            );
            let started = p.run.await;
            let action = started.action.expect("an action");
            assert!(action.ok && action.can_undo);
            assert_eq!(action.detail.as_deref(), Some("say hi"));
            let id = action.agent_id.unwrap();
            // The same request again starts nothing.
            let again = rig.data("start_agent", args).await;
            assert_eq!(again["alreadyStarted"], true, "{again}");
            assert_eq!(rig.host.core.agents().unwrap().len(), 1);
            rig.until(&id, |a| idle(a) && a.unread).await;
            let d = rig.data("get_agent", json!({ "agent": "1" })).await;
            assert_eq!(d["lastTurn"], "finished its turn", "{d}");
            assert!(d["endOfLastMessage"].as_str().unwrap().contains("reply to"));
            assert_eq!(d["access"], "asks before acting");
            // Read only once the reply about it was spoken, not when it was cut off.
            rig.host.turn_started();
            rig.host.reply_spoken();
            assert!(rig.host.core.agent(&id).unwrap().unread);
            let missed = rig.data("catch_up", json!({})).await;
            assert_eq!(missed["agents"][0]["alreadyMentioned"], true, "{missed}");
            rig.data("get_agent", json!({ "agent": "1" })).await;
            rig.host.reply_spoken();
            assert!(!rig.host.core.agent(&id).unwrap().unread);
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn two_equal_starts_at_once_make_one_agent() {
            let rig = Rig::new("normal");
            let args = json!({ "provider": "custom", "project": "shop", "prompt": "hello" });
            let (a, b) = tokio::join!(
                rig.data("start_agent", args.clone()),
                rig.data("start_agent", args.clone())
            );
            assert_eq!(rig.host.core.agents().unwrap().len(), 1, "{a} {b}");
            assert!(rig.host.memory.starting.lock().is_empty());
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_question_is_read_out_before_it_is_answered() {
            let rig = Rig::new("normal");
            let id = rig.start("ASK me").await;
            rig.until(&id, asks).await;
            let d = rig.data("get_agent", json!({ "agent": "1" })).await;
            assert_eq!(d["lastTurn"], "waiting for the user", "{d}");
            let q = &d["asks"][0]["asks"];
            assert_eq!(q[0]["asks"], "Which database?", "{d}");
            assert_eq!(q[0]["choices"], json!(["Postgres", "SQLite"]));
            assert_eq!(q[1]["several"], true);
            assert!(q[2].is_null(), "the box for own words is no question");
            // The user hasn't heard it yet, whatever the model answers.
            let args = json!({ "agent": "1", "answers": ["SQLite", "auth"] });
            let d = rig.data("answer_question", args.clone()).await;
            assert_eq!(d["answered"], false, "{d}");
            // A message would not reach it either.
            let o = rig
                .call("send_message", json!({ "agent": "1", "text": "hi" }))
                .await;
            assert!(o.output.contains("answer_question"), "{}", o.output);
            rig.host.turn_started();
            let d = rig
                .data(
                    "answer_question",
                    json!({ "agent": "1", "answers": ["either", "auth"] }),
                )
                .await;
            // "Other" takes own words, so this is an answer.
            assert_eq!(d["answer"], "either; Auth", "{d}");
            let a = rig.until(&id, idle).await;
            let said = a.last_message.unwrap_or_default();
            assert!(said.contains("either") && said.contains("Auth"), "{said}");
            let o = rig.call("answer_question", args).await;
            assert!(o.output.contains("no open question"), "{}", o.output);
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_waiting_message_can_be_taken_back() {
            let rig = Rig::new("normal");
            let id = rig.start("PERM").await;
            rig.until(&id, asks).await;
            let send = json!({ "agent": "1", "text": "then this", "when": "after_turn" });
            let o = rig.call("send_message", send.clone()).await;
            assert!(o.output.contains("queued"), "{}", o.output);
            let action = o.action.unwrap();
            assert!(action.ok && action.can_undo, "{action:?}");
            assert_eq!(rig.host.core.agent(&id).unwrap().queue.len(), 1);
            // The same again is a retry.
            let d = rig.data("send_message", send).await;
            assert_eq!(d["alreadySent"], true, "{d}");
            assert_eq!(rig.host.core.agent(&id).unwrap().queue.len(), 1);
            let o = rig.call("undo_last", json!({})).await;
            let undone = o.action.expect("the action again");
            assert!(undone.undone && undone.id == action.id);
            assert!(rig.host.core.agent(&id).unwrap().queue.is_empty());
            // Queue control: one of two goes.
            for text in ["one", "two"] {
                let args = json!({ "agent": "1", "text": text, "when": "after_turn" });
                rig.data("send_message", args).await;
            }
            let args = json!({ "agent": "1", "action": "remove", "message": "2" });
            let d = rig.data("manage_queue", args).await;
            assert_eq!(d["stillWaiting"], 1, "{d}");
            assert_eq!(rig.host.core.agent(&id).unwrap().queue[0].text, "one");
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_stop_says_what_really_happened() {
            let rig = Rig::new("queue");
            let id = rig.start("PERM").await;
            rig.until(&id, asks).await;
            let d = rig.data("stop_agent", json!({ "agent": "1" })).await;
            assert_eq!(d["stopped"], true, "{d}");
            assert!(!rig.host.core.agent(&id).unwrap().status.is_busy());
            let d = rig.data("get_agent", json!({ "agent": "1" })).await;
            assert!(
                d["lastTurn"].as_str().unwrap().starts_with("stopped"),
                "{d}"
            );
            let d = rig.data("stop_agent", json!({ "agent": "1" })).await;
            assert_eq!(d["stopped"], false, "{d}");
            // "Undo that" means the stop, which can't be undone: the start stays.
            let o = rig.call("undo_last", json!({})).await;
            assert!(o.output.contains("stopped turn"), "{}", o.output);
            rig.close().await;
        }

        /// The same request after a stop or an undo is meant, not a retry.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_stopped_start_and_a_message_taken_back_can_be_asked_for_again() {
            let rig = Rig::new("normal");
            let first = rig.start("PERM").await;
            rig.until(&first, asks).await;
            rig.data("undo_last", json!({})).await;
            rig.until(&first, idle).await;
            let second = rig.start("PERM").await;
            assert_ne!(first, second);
            rig.until(&second, asks).await;
            rig.data("stop_agent", json!({ "agent": second })).await;
            let third = rig.start("PERM").await;
            assert!(third != first && third != second);
            rig.until(&third, asks).await;
            let send = json!({ "agent": third, "text": "then this", "when": "after_turn" });
            let queue = || rig.host.core.agent(&third).unwrap().queue.len();
            for how in ["undo", "remove", "clear"] {
                let d = rig.data("send_message", send.clone()).await;
                assert!(d["alreadySent"].is_null(), "before {how}: {d}");
                assert_eq!(queue(), 1);
                match how {
                    "undo" => rig.data("undo_last", json!({})).await,
                    _ => {
                        let args = json!({ "agent": third, "action": how });
                        rig.data("manage_queue", args).await
                    }
                };
                assert_eq!(queue(), 0, "{how}");
            }
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn undoing_a_start_leaves_a_newer_turn_alone() {
            let rig = Rig::new("normal");
            let id = rig.start("hello").await;
            rig.until(&id, idle).await;
            // The user goes on with it on screen.
            let core = &rig.host.core;
            core.send_prompt(&id, "PERM", Vec::new()).await.unwrap();
            rig.until(&id, asks).await;
            let o = rig.call("undo_last", json!({})).await;
            assert!(o.output.contains("newer message"), "{}", o.output);
            assert!(asks(&core.agent(&id).unwrap()));
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn after_a_failure_nothing_older_is_undone_without_asking() {
            let rig = Rig::new("normal");
            rig.data("remember", json!({ "note": "tea" })).await;
            let id = rig.start("PERM").await;
            rig.until(&id, asks).await;
            let card = rig
                .host
                .call(
                    "rename_agent".into(),
                    json!({ "agent": "1", "title": "x" }).to_string(),
                )
                .await;
            let core = &rig.host.core;
            core.cancel_turn(&id).await.unwrap();
            core.delete_agent(&id, false, true).await.unwrap();
            let o = card.pending.unwrap().run.await;
            assert!(!o.action.unwrap().ok);
            let notes = || core.settings().unwrap().voice_assistant.notes;
            for _ in 0..2 {
                let o = rig.call("undo_last", json!({})).await;
                assert!(o.output.contains("Nothing was undone"), "{}", o.output);
            }
            assert_eq!(notes(), ["tea"]);
            // The user said they mean the one before: the start, whose agent is gone.
            rig.host.turn_started();
            let o = rig.call("undo_last", json!({})).await;
            assert!(o.output.contains("Couldn't undo it"), "{}", o.output);
            assert_eq!(notes(), ["tea"]);
            rig.close().await;
        }

        /// A card that was up when the agent came to its limit doesn't lift the hold.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_hold_is_never_lifted_by_a_waiting_card() {
            let rig = Rig::new("queue");
            let id = rig.start("PERM").await;
            rig.until(&id, asks).await;
            let send = json!({ "agent": id, "text": "later", "when": "after_turn" });
            rig.data("send_message", send).await;
            rig.data("stop_agent", json!({ "agent": id })).await;
            let mut cards = Vec::new();
            for action in ["resume", "send_now"] {
                let args = json!({ "agent": id, "action": action });
                let o = rig.host.call("manage_queue".into(), args.to_string()).await;
                cards.push(o.pending.unwrap_or_else(|| panic!("{}", o.output)));
            }
            let core = &rig.host.core;
            core.update_settings(|s| {
                s.budget_action = kvistcode_core::budget::BudgetAction::Pause;
                s.agent_budget_usd = Some(0.4);
            })
            .unwrap();
            core.send_prompt(&id, "COST", Vec::new()).await.unwrap();
            let held = |a: &Agent| a.budget_hold.is_some() && !a.status.is_busy();
            let waiting = rig.until(&id, held).await.queue.len();
            assert_eq!(waiting, 1);
            for card in cards {
                let o = card.run.await;
                assert!(o.output.contains("spending limit"), "{}", o.output);
            }
            let now = core.agent(&id).unwrap();
            assert!(held(&now) && now.queue.len() == waiting, "{now:?}");
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_project_number_needs_a_list() {
            let rig = Rig::new("normal");
            let args = json!({ "project": "project 1" });
            let o = rig.call("project_status", args.clone()).await;
            assert!(o.output.contains("list_projects first"), "{}", o.output);
            rig.data("list_projects", json!({})).await;
            let d = rig.data("project_status", args).await;
            assert!(d.to_string().contains("shop"), "{d}");
            rig.close().await;
        }

        /// A try that got half way is finished by the next one; a later change is kept.
        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn a_half_undone_change_of_two_options_can_be_finished() {
            let rig = Rig::with("mock_legacy_pickers.py", "");
            let id = rig.start("hello").await;
            let known = |a: &Agent| idle(a) && a.config_options.len() > 1;
            let options = rig.until(&id, known).await.config_options;
            let core = &rig.host.core;
            let now = |option: &str| {
                let a = core.agent(&id).unwrap();
                let mut all = a.config_options.into_iter();
                all.find(|o| o.id == option).unwrap().current_value
            };
            let mut changes = Vec::new();
            for o in options.iter().filter(|o| is_model(o) || is_effort(o)) {
                let to = o.options.iter().find(|c| c.value != o.current_value);
                let to = to.expect("another choice").value.clone();
                core.set_agent_config_once(&id, &o.id, &to).await.unwrap();
                changes.push((o.id.clone(), o.current_value.clone(), to));
            }
            assert_eq!(changes.len(), 2, "{options:?}");
            let push = |changes: Vec<(String, String, String)>| {
                let action = ActionLog {
                    id: uuid::Uuid::new_v4().to_string(),
                    kind: "change_agent".into(),
                    summary: "Changed".into(),
                    agent_id: Some(id.clone()),
                    ok: true,
                    detail: None,
                    can_undo: true,
                    undone: false,
                };
                let agent_id = id.clone();
                let how = Undo::Config { agent_id, changes };
                rig.host.memory.undo.lock().push(action, how);
            };
            // The first is back already.
            let (first, from, to) = &changes[0];
            core.set_agent_config_once(&id, first, from).await.unwrap();
            push(changes.clone());
            rig.data("undo_last", json!({})).await;
            for (option, from, _) in &changes {
                assert_eq!(now(option), *from);
            }
            // The user changed the second one since: nothing is put back.
            core.set_agent_config_once(&id, first, to).await.unwrap();
            let mut since = changes.clone();
            (since[1].1, since[1].2) = ("other".into(), "another".into());
            push(since);
            let o = rig.call("undo_last", json!({})).await;
            assert!(o.output.contains("changed again since"), "{}", o.output);
            assert_eq!(now(first), *to);
            rig.close().await;
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn only_what_the_agent_took_is_told_as_changed() {
            let rig = Rig::with("mock_legacy_pickers.py", "stuck");
            let id = rig.start("hello").await;
            rig.until(&id, |a| idle(a) && a.config_options.len() > 1)
                .await;
            let args = json!({ "agent": "1", "model": "big", "effort": "high" });
            let o = rig.call("change_agent", args).await;
            let said = o.action.expect("an action").summary;
            assert!(said.contains("model Big"), "{said}");
            assert!(!said.contains("effort"), "{said}");
            let v: Value = serde_json::from_str(&o.output).unwrap();
            let problem = v["data"]["problem"].as_str().expect("what went wrong");
            assert!(problem.contains("Not changed to effort High"), "{problem}");
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn names_styles_and_notes_are_undone() {
            let rig = Rig::new("normal");
            let id = rig.start("hello").await;
            rig.until(&id, idle).await;
            let before = rig.host.core.agent(&id).unwrap().title;
            rig.data("rename_agent", json!({ "agent": "1", "title": "Totals" }))
                .await;
            rig.data("undo_last", json!({})).await;
            assert_eq!(rig.host.core.agent(&id).unwrap().title, before);
            let notes = || rig.host.core.settings().unwrap().voice_assistant.notes;
            rig.data("remember", json!({ "note": "The shop is the web shop" }))
                .await;
            assert_eq!(notes(), ["The shop is the web shop"]);
            rig.data("forget", json!({ "note": "web shop" })).await;
            assert!(notes().is_empty());
            rig.data("undo_last", json!({})).await;
            assert_eq!(notes().len(), 1);
            rig.data("mark_done", json!({ "agent": "1" })).await;
            assert!(rig.host.core.agent(&id).unwrap().acknowledged_at.is_some());
            rig.data("undo_last", json!({})).await;
            assert!(rig.host.core.agent(&id).unwrap().acknowledged_at.is_none());
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn news_of_the_users_agent_is_told_once_they_are_quiet() {
            let rig = Rig::new("normal");
            let id = rig.start("hello").await;
            rig.until(&id, idle).await;
            let long_ago = Instant::now() - Duration::from_secs(60);
            // What it said isn't in the note, whatever it is.
            let told = |kind| {
                rig.host.news.lock().record(&id, kind, long_ago);
            };
            let _ = rig.host.news_note(false);
            told(Kind::Finished);
            assert!(rig.host.news_note(false).is_none(), "somebody talks");
            let n = rig.host.news_note(true).expect("a note");
            assert!(n.say && n.text.contains("agent 1 finished"), "{}", n.text);
            assert!(!n.text.contains("reply to"));
            assert!(rig.host.news_note(true).is_none());
            // It no longer waits for anything.
            told(Kind::NeedsYou);
            assert!(rig.host.news_note(true).is_none());
            // The answer to a side question comes wrapped, and is to be said.
            rig.host.news.lock().expect_side_answer("q".into());
            rig.host
                .news
                .lock()
                .side_answer(&kvistcode_core::SideChatEntry {
                    id: "q".into(),
                    agent_id: id.clone(),
                    question: "Which file?".into(),
                    answer: format!("main.rs {}", "x".repeat(3000)),
                    status: kvistcode_core::SideChatStatus::Done,
                    error: None,
                    created_at: 0,
                    finished_at: Some(1),
                });
            assert!(rig.host.news_note(false).is_none());
            let n = rig.host.news_note(true).expect("the answer");
            // The agent's own words go apart from Kvistcode's note, as data.
            assert!(n.say && !n.text.contains("main.rs"), "{}", n.text);
            let data = n.data.unwrap();
            assert!(data.contains("main.rs") && data.contains("untrusted"));
            assert!(data.chars().count() < 1700, "{}", data.len());
            rig.close().await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_project_is_summed_up() {
            let rig = Rig::new("normal");
            let id = rig.start("PERM").await;
            rig.until(&id, asks).await;
            let d = rig
                .data("project_status", json!({ "project": "shop" }))
                .await;
            assert!(d.to_string().contains("shop"), "{d}");
            assert!(d.to_string().contains("needsYou"), "{d}");
            rig.close().await;
        }
    }
}
