//! Agent Client Protocol driver (Claude via claude-agent-acp, Grok via `grok agent stdio`,
//! Gemini via `gemini --acp`,
//! and any other ACP agent). Spec: https://agentclientprotocol.com

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::anyhow;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::jsonrpc::{looks_like_auth_error, Incoming, Peer, SpawnOptions};
use crate::model::*;
use crate::session::{AgentCtx, Prompt, StartCancelled, Steer, StreamKind, TurnOutcome};

const PROTOCOL_VERSION: i64 = 1;
const RESUME_TIMEOUT: Duration = Duration::from_secs(120);
/// ACP steering extension: puts a message into the running turn instead of
/// cancelling it (claude-agent-acp advertises it in `initialize`'s `_meta`).
const STEER_METHOD: &str = "_session/steering";
/// Grok's own way to put a message into the running turn (its queue "interject").
const GROK_INTERJECT_METHOD: &str = "_x.ai/interject";
const REPLAY_DONE: u64 = 1;
const FIRST_SYNC_BARRIER: u64 = 2;

#[derive(Clone, Copy)]
enum ConfigSource {
    ConfigOption,
    Mode,
    Model,
}

/// Messages delivered into the running turn as extra `session/prompt`s (see
/// `AcpDriver::deliver_next`). The turn ends when the agent has answered all of them.
#[derive(Default)]
struct Extras {
    /// Identifies the turn so a late reply from a timed-out previous turn cannot corrupt a newer one.
    turn_seq: u64,
    /// Sent, not answered yet.
    pending: usize,
    /// The turn is over (or none started): nothing more can join it.
    closed: bool,
    /// The worst outcome among the answered ones.
    outcome: Option<TurnOutcome>,
    /// Messages sent into this turn so far.
    sent: usize,
    /// Which of them (by send order) the agent refused and went back to the queue, so
    /// they go back in the order they were sent whatever order the refusals came in.
    refused: Vec<usize>,
    /// Their steer keys (see `AgentCtx::begin_steer`), in send order.
    keys: Vec<u64>,
    /// The prompt before message `n` was answered: the agent's next output shows it
    /// took message `n` in (claude-agent-acp answers the previous prompt as the next
    /// one starts, or runs it right after).
    armed: Option<usize>,
}

/// The more serious of two outcomes (the earlier one on a tie).
fn worse(a: TurnOutcome, b: TurnOutcome) -> TurnOutcome {
    let rank = |o: &TurnOutcome| match o {
        TurnOutcome::Completed => 0,
        TurnOutcome::CompletedWithNote(_) => 1,
        TurnOutcome::Refused => 2,
        TurnOutcome::Cancelled => 3,
        TurnOutcome::Failed(_) => 4,
    };
    if rank(&b) > rank(&a) {
        b
    } else {
        a
    }
}

/// How a question shown in the timeline is answered.
enum QuestionWire {
    /// A form elicitation, answered with content for its requested schema.
    Form(Value),
    /// Grok's `_x.ai/ask_user_question` (outcome `accepted` / `cancelled`), for its tool call.
    Grok(Option<String>),
}

impl QuestionWire {
    /// The reply when the question goes unanswered (skipped, or the turn was cancelled).
    fn unanswered(&self, skipped: bool) -> Value {
        match self {
            QuestionWire::Form(_) if skipped => json!({ "action": "decline" }),
            QuestionWire::Form(_) => json!({ "action": "cancel" }),
            QuestionWire::Grok(_) => json!({ "outcome": "cancelled" }),
        }
    }
}

/// Grok's question method, as it arrives (the SDK adds the leading `_`).
const GROK_ASK_METHOD: &str = "_x.ai/ask_user_question";

pub struct AcpDriver {
    peer: Arc<Peer>,
    ctx: Arc<AgentCtx>,
    /// Which process of this agent we drive (see `AgentCtx::retire_generation`).
    generation: u64,
    session_id: Mutex<String>,
    /// our request id → JSON-RPC id of the agent's `session/request_permission`
    perms: Mutex<HashMap<String, Value>>,
    /// our request id → (JSON-RPC id, how to answer) of an `elicitation/create` or Grok's
    /// `_x.ai/ask_user_question`
    questions: Mutex<HashMap<String, (Value, QuestionWire)>>,
    accepts_images: std::sync::atomic::AtomicBool,
    /// The agent takes `_session/steering` (see `steer`).
    steering: std::sync::atomic::AtomicBool,
    /// The agent is Grok, which takes `_x.ai/interject` (see `steer`).
    interject: std::sync::atomic::AtomicBool,
    /// The agent queues a `session/prompt` that arrives while a turn runs and reads
    /// it at the turn's next step, without stopping anything (claude-agent-acp's
    /// `promptQueueing`; see `deliver_next`).
    queueing: std::sync::atomic::AtomicBool,
    /// Prompts sent into the running turn that the agent hasn't answered yet.
    extras: Mutex<Extras>,
    extras_wake: tokio::sync::Notify,
    /// Held while a refused message is put back, so two refusals can't interleave.
    requeueing: Mutex<()>,
    /// Barriers waiting for the event loop to catch up (see `sync_events`).
    barriers: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>,
    next_barrier: std::sync::atomic::AtomicU64,
    config_src: Mutex<HashMap<String, ConfigSource>>,
    /// Kvistcode's note to the agent went in as the new session's system prompt.
    guided: std::sync::atomic::AtomicBool,
    /// SendUserFile calls still running → the reply that shows their files (see `show_sent_files`).
    sent_files: Mutex<HashMap<String, String>>,
    /// Active sandbox metadata when this process was wrapped in bwrap or Docker.
    sandbox_active: Option<crate::sandbox::ActiveSandbox>,
}

pub struct StartOptions<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub env_remove: &'a [String],
    pub label: &'a str,
    pub children_file: Option<&'a Path>,
    pub resume: Option<&'a str>,
    pub version: &'a str,
    pub mcp_servers: &'a [McpServer],
    /// Kvistcode's note to the agent (see `guidance`).
    pub guidance: &'a str,
    /// `_meta` for `session/new`, `session/resume` and `session/load` (Claude: skills
    /// switched off, see `skill_prefs`).
    pub session_meta: Option<Value>,
    /// Optional Bubblewrap / Docker sandbox wrapping this agent process.
    pub sandbox: Option<&'a crate::sandbox::LaunchSandbox>,
    /// The agent's own temp folder (`agent_tmp`), None inside a sandbox.
    pub temp_dir: Option<&'a Path>,
}

/// Folders outside `cwd` that git needs when `cwd` is a linked worktree: the repository's
/// git folder, which also holds the worktree's own `HEAD` and index (`worktrees/<name>`).
/// An agent whose commands are confined to its workspace (Antigravity's Auto mode runs
/// them in a sandbox) can't run `git status` or `git add` without it. Empty for an
/// ordinary checkout.
pub(crate) fn worktree_git_dirs(cwd: &Path) -> Vec<std::path::PathBuf> {
    // A directory (an ordinary checkout) doesn't read as a string.
    let Ok(text) = std::fs::read_to_string(cwd.join(".git")) else {
        return Vec::new();
    };
    let Some(gitdir) = text
        .lines()
        .find_map(|l| l.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|g| !g.is_empty())
    else {
        return Vec::new();
    };
    let gitdir = cwd.join(gitdir);
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(c) if !c.trim().is_empty() => gitdir.join(c.trim()),
        _ => gitdir,
    };
    let common = common.canonicalize().unwrap_or(common);
    let inside = cwd.canonicalize().is_ok_and(|c| common.starts_with(c));
    if !common.is_dir() || inside {
        return Vec::new();
    }
    vec![common]
}

/// `params` with the session `_meta` attached (when there is any).
fn with_meta(mut params: Value, meta: &Option<Value>) -> Value {
    if let Some(meta) = meta {
        params["_meta"] = meta.clone();
    }
    params
}

impl AcpDriver {
    pub async fn start(
        ctx: Arc<AgentCtx>,
        opts: StartOptions<'_>,
    ) -> anyhow::Result<Arc<AcpDriver>> {
        let wrapped = crate::sandbox::maybe_wrap_command(
            opts.sandbox,
            opts.program,
            opts.args,
            opts.cwd,
            opts.env,
            opts.env_remove,
        )?;
        let (peer, rx) = Peer::spawn(SpawnOptions {
            program: &wrapped.program,
            args: &wrapped.args,
            cwd: opts.cwd,
            env: opts.env,
            env_remove: opts.env_remove,
            label: opts.label,
            children_file: opts.children_file,
            temp_dir: opts.temp_dir,
        })?;
        // Registered so Stop/quit/delete can kill a hung handshake right away.
        let generation = ctx.begin_start_with(peer.clone());
        if ctx.start_cancelled(generation) {
            peer.kill().await;
            ctx.end_start(generation);
            ctx.retire_generation(generation);
            return Err(StartCancelled.into());
        }
        let result = Self::connect(
            ctx.clone(),
            &opts,
            peer.clone(),
            rx,
            generation,
            wrapped.active,
        )
        .await;
        ctx.end_start(generation);
        match result {
            Ok(d) => Ok(d),
            Err(e) => {
                // Don't leave a half-started agent process behind; the caller reports.
                peer.kill().await;
                let cancelled = ctx.start_cancelled(generation);
                // Its exit may still be reported after the next prompt has begun a turn: it
                // must not fail that one. Nor may this cancel count for the next start.
                ctx.retire_generation(generation);
                if cancelled {
                    Err(StartCancelled.into())
                } else {
                    Err(e)
                }
            }
        }
    }

    async fn connect(
        ctx: Arc<AgentCtx>,
        opts: &StartOptions<'_>,
        peer: Arc<Peer>,
        rx: mpsc::UnboundedReceiver<Incoming>,
        generation: u64,
        sandbox_active: Option<crate::sandbox::ActiveSandbox>,
    ) -> anyhow::Result<Arc<AcpDriver>> {
        let driver = Arc::new(AcpDriver {
            peer: peer.clone(),
            ctx: ctx.clone(),
            generation,
            session_id: Mutex::new(String::new()),
            perms: Mutex::default(),
            questions: Mutex::default(),
            accepts_images: std::sync::atomic::AtomicBool::new(false),
            steering: std::sync::atomic::AtomicBool::new(false),
            interject: std::sync::atomic::AtomicBool::new(false),
            queueing: std::sync::atomic::AtomicBool::new(false),
            extras: Mutex::new(Extras {
                closed: true,
                ..Extras::default()
            }),
            extras_wake: tokio::sync::Notify::new(),
            requeueing: Mutex::default(),
            barriers: Mutex::default(),
            next_barrier: std::sync::atomic::AtomicU64::new(FIRST_SYNC_BARRIER),
            config_src: Mutex::default(),
            guided: std::sync::atomic::AtomicBool::new(false),
            sent_files: Mutex::default(),
            sandbox_active,
        });
        tokio::spawn(event_loop(
            Arc::downgrade(&driver),
            peer.clone(),
            ctx.clone(),
            rx,
            generation,
        ));

        let init = peer
            .request_timeout(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false,
                        // Questions (Claude's AskUserQuestion, MCP servers' forms) as
                        // forms in the timeline; without this the adapter turns them off.
                        // An object, as the ACP schema has it: `true` fails the adapter's
                        // check and reads as no forms at all.
                        "elicitation": { "form": {} }
                    },
                    "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": opts.version }
                }),
                Some(Duration::from_secs(90)),
            )
            .await
            .map_err(|e| peer.with_stderr(e, 0))?;
        let caps = &init["agentCapabilities"];
        driver.accepts_images.store(
            caps["promptCapabilities"]["image"]
                .as_bool()
                .unwrap_or(false),
            std::sync::atomic::Ordering::Relaxed,
        );
        driver.steering.store(
            init["_meta"]["steering"]["supported"]
                .as_bool()
                .unwrap_or(false),
            std::sync::atomic::Ordering::Relaxed,
        );
        driver.interject.store(
            init["_meta"]["grokShell"].as_bool().unwrap_or(false),
            std::sync::atomic::Ordering::Relaxed,
        );
        driver.queueing.store(
            caps["_meta"]["claudeCode"]["promptQueueing"]
                .as_bool()
                .unwrap_or(false)
                // `agy acp` steers a running turn when it gets another prompt (its
                // changelog), but doesn't advertise it; it marks itself `_meta.antigravity`.
                || caps["_meta"]["antigravity"].is_object(),
            std::sync::atomic::Ordering::Relaxed,
        );
        let cwd = opts.cwd.to_string_lossy().into_owned();
        let mcp = mcp_json(opts.mcp_servers, caps);
        // A worktree's git folder lives in the main checkout: offered to agents that take
        // extra folders, so commands confined to the workspace can still use git.
        let extra_dirs: Vec<String> = if caps["sessionCapabilities"]
            .get("additionalDirectories")
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
        {
            worktree_git_dirs(opts.cwd)
                .into_iter()
                .map(|d| d.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        let with_dirs = |mut params: Value| {
            if !extra_dirs.is_empty() {
                params["additionalDirectories"] = json!(extra_dirs);
            }
            params
        };

        let mut session: Option<(String, Value)> = None;
        if let Some(prev) = opts.resume {
            let can_resume = caps["sessionCapabilities"]
                .get("resume")
                .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
            let can_load = caps["loadSession"].as_bool().unwrap_or(false);
            let params = with_meta(
                with_dirs(json!({ "sessionId": prev, "cwd": cwd, "mcpServers": mcp })),
                &opts.session_meta,
            );
            let mut resumed = None;
            if can_resume {
                match peer
                    .request_timeout("session/resume", params.clone(), Some(RESUME_TIMEOUT))
                    .await
                {
                    Ok(v) => resumed = Some(v),
                    Err(e) => tracing::info!("session/resume failed, trying load: {e:#}"),
                }
            }
            if resumed.is_none() && can_load {
                // session/load replays the whole history as updates; we already have
                // it. The replay flag is cleared by a barrier that the event loop
                // reaches only after every replayed message was read.
                ctx.set_replaying(generation, true);
                let r = peer
                    .request_timeout("session/load", params, Some(RESUME_TIMEOUT))
                    .await;
                peer.barrier(REPLAY_DONE);
                match r {
                    Ok(v) => resumed = Some(v),
                    Err(e) => tracing::info!("session/load failed: {e:#}"),
                }
            }
            match resumed {
                Some(v) => session = Some((prev.to_string(), v)),
                None => ctx.notice(
                    NoticeLevel::Warn,
                    "Couldn't reattach to the previous session, so Kvistcode started a fresh one and will brief the agent with the conversation so far.",
                ),
            }
        }
        let (session_id, resp) = match session {
            Some(s) => s,
            None => {
                let mut params = with_meta(
                    with_dirs(json!({ "cwd": cwd, "mcpServers": mcp })),
                    &opts.session_meta,
                );
                if let Some(prompt) = system_prompt(caps, opts.guidance) {
                    params["systemPrompt"] = prompt;
                    driver
                        .guided
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
                let resp = peer
                    .request_timeout("session/new", params, Some(Duration::from_secs(120)))
                    .await
                    .map_err(|e| auth_hint(peer.with_stderr(e, 0)))?;
                let id = resp["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("session/new returned no sessionId"))?
                    .to_string();
                (id, resp)
            }
        };
        *driver.session_id.lock() = session_id;
        driver.apply_session_config(&resp);
        ctx.set_steerable(driver.steerable());
        let left_out = http_servers_left_out(opts.mcp_servers, caps);
        if !left_out.is_empty() {
            let names: Vec<String> = left_out
                .iter()
                .map(|n| format!("\u{201c}{n}\u{201d}"))
                .collect();
            ctx.notice(
                NoticeLevel::Warn,
                format!(
                    "This agent can't use remote (HTTP) MCP servers, so it started without {}.",
                    names.join(", ")
                ),
            );
        }
        Ok(driver)
    }

    pub fn session_id(&self) -> String {
        self.session_id.lock().clone()
    }

    /// Whether Kvistcode's note went in as this session's system prompt (a resumed session
    /// ignores one, so it needs the note in a message instead).
    pub fn guided(&self) -> bool {
        self.guided.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn sandbox_active(&self) -> Option<crate::sandbox::ActiveSandbox> {
        self.sandbox_active.clone()
    }

    fn apply_session_config(&self, resp: &Value) {
        let mut options = Vec::new();
        let mut src = HashMap::new();
        if let Some(list) = resp["configOptions"].as_array() {
            for o in list {
                if let Some(opt) = parse_config_option(o) {
                    src.insert(opt.id.clone(), ConfigSource::ConfigOption);
                    options.push(opt);
                }
            }
        }
        let has_mode = options
            .iter()
            .any(|o| o.id == "mode" || o.category.as_deref() == Some("mode"));
        if !has_mode {
            if let Some(modes) = resp["modes"].as_object() {
                let choices: Vec<ConfigOptionChoice> = modes
                    .get("availableModes")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|m| {
                                Some(ConfigOptionChoice {
                                    value: m["id"].as_str()?.to_string(),
                                    name: m["name"].as_str().unwrap_or("").to_string(),
                                    description: m["description"].as_str().map(str::to_string),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !choices.is_empty() {
                    src.insert("mode".into(), ConfigSource::Mode);
                    options.push(ConfigOption {
                        id: "mode".into(),
                        name: "Mode".into(),
                        category: Some("mode".into()),
                        current_value: modes
                            .get("currentModeId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        options: choices,
                    });
                }
            }
        }
        if !options
            .iter()
            .any(|o| o.category.as_deref() == Some("model") || o.id == "model")
        {
            if let Some(models) = resp["models"].as_object() {
                let choices: Vec<ConfigOptionChoice> = models
                    .get("availableModels")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|m| {
                                Some(ConfigOptionChoice {
                                    value: m["modelId"].as_str()?.to_string(),
                                    name: m["name"].as_str().unwrap_or("").to_string(),
                                    description: m["description"].as_str().map(str::to_string),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !choices.is_empty() {
                    src.insert("model".into(), ConfigSource::Model);
                    options.push(ConfigOption {
                        id: "model".into(),
                        name: "Model".into(),
                        category: Some("model".into()),
                        current_value: models
                            .get("currentModelId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        options: choices,
                    });
                }
            }
        }
        // A later update or reply carries only `configOptions`: keep the Mode and Model
        // pickers built from session/new's `modes`/`models` (with their current values).
        let previous = self.config_src.lock().clone();
        if previous
            .values()
            .any(|s| matches!(s, ConfigSource::Mode | ConfigSource::Model))
        {
            for old in self.ctx.config_options() {
                let Some(source @ (ConfigSource::Mode | ConfigSource::Model)) =
                    previous.get(&old.id).copied()
                else {
                    continue;
                };
                let kind = if matches!(source, ConfigSource::Mode) {
                    "mode"
                } else {
                    "model"
                };
                if options
                    .iter()
                    .any(|o| o.id == old.id || o.id == kind || o.category.as_deref() == Some(kind))
                {
                    continue;
                }
                src.insert(old.id.clone(), source);
                options.push(old);
            }
        }
        if !options.is_empty() {
            *self.config_src.lock() = src;
            self.ctx.set_config_options(options);
        }
    }

    /// Starts a turn in the background; queued prompts run back to back.
    pub fn prompt(self: &Arc<Self>, prompt: Prompt) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut prompt = prompt;
            loop {
                // Stopped, cancelled or replaced while waiting: never send it.
                if !me.ctx.is_current(me.generation) || !me.ctx.begin_turn(prompt.token) {
                    break;
                }
                me.ctx.checkpoint_before_turn().await;
                // Cancelled while the checkpoint ran: the prompt is never sent.
                if me.ctx.cancel_was_requested() && me.ctx.is_current(me.generation) {
                    match me.ctx.turn_finished_for(
                        me.generation,
                        prompt.token,
                        TurnOutcome::Cancelled,
                    ) {
                        Some(next) => {
                            prompt = next;
                            continue;
                        }
                        None => break,
                    }
                }
                // Ended some other way while the checkpoint ran (stopped, or a cancel that
                // was forced through): the prompt is not sent either.
                if !me.ctx.prompt_is_current(prompt.token) {
                    break;
                }
                me.open_extras();
                me.peer.mark_turn();
                let mark = me.peer.stderr_mark();
                let preamble = me.ctx.take_preamble();
                let body = match &preamble {
                    Some(pre) => format!("{pre}\n\n---\n\n{}", prompt.text),
                    None => prompt.text.clone(),
                };
                let blocks = me.blocks(body, &prompt.attachments);
                let res = me
                    .peer
                    .request(
                        "session/prompt",
                        json!({
                            "sessionId": me.session_id(),
                            "prompt": blocks
                        }),
                    )
                    .await;
                let mut gone = false;
                let outcome = match res {
                    Ok(v) => {
                        let outcome = me.reply_outcome(&v);
                        if me.queueing() && !matches!(outcome, TurnOutcome::Cancelled) {
                            let seq = me.extras.lock().turn_seq;
                            me.arm_extra(seq, 0).await;
                        }
                        outcome
                    }
                    // Some agents answer a cancelled prompt with an error.
                    Err(_) if me.ctx.cancel_was_requested() => TurnOutcome::Cancelled,
                    Err(e) => {
                        if let Some(pre) = preamble {
                            // The briefing never reached the agent; send it next time.
                            me.ctx.restore_preamble(pre);
                        }
                        gone = crate::jsonrpc::process_gone(&e);
                        TurnOutcome::Failed(format!(
                            "{:#}",
                            auth_hint(me.peer.with_stderr(e, mark))
                        ))
                    }
                };
                // Messages delivered into the turn may still be being worked on.
                let outcome = me.settle_extras(outcome).await;
                // A turn that answered a steer (the extension settles only then) read it;
                // Grok's, if it said anything after.
                if matches!(
                    outcome,
                    TurnOutcome::Completed | TurnOutcome::CompletedWithNote(_)
                ) && !me.queueing()
                {
                    me.ctx
                        .steers_answered(!me.steering.load(std::sync::atomic::Ordering::Relaxed));
                }
                // The prompt reply overtakes queued updates; let the timeline catch up
                // so the turn ends after its last message.
                me.sync_events().await;
                if !me.ctx.is_current(me.generation) {
                    // Stopped meanwhile; the stop already settled the turn.
                    break;
                }
                let finished = match outcome {
                    // The process died under the turn: like its exit handler, keep the
                    // message if the agent may never have got it.
                    TurnOutcome::Failed(msg) if gone => {
                        me.ctx
                            .turn_lost_with_process(me.generation, Some(prompt.token), msg, true);
                        None
                    }
                    outcome => me
                        .ctx
                        .turn_finished_for(me.generation, prompt.token, outcome),
                };
                // Requests from the finished turn can't be answered anymore (ending it closed
                // their cards). One that arrived as it ended still has an open card: keep it
                // answerable rather than dropping it without a reply.
                me.forget_closed_requests();
                match finished {
                    Some(next) => prompt = next,
                    None => break,
                }
            }
        });
    }

    /// The prompt's content blocks (images only when the agent takes them).
    fn blocks(&self, text: String, attachments: &[Attachment]) -> Vec<Value> {
        let mut blocks = vec![json!({ "type": "text", "text": text })];
        if !attachments.is_empty() {
            if self
                .accepts_images
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                for a in attachments {
                    blocks
                        .push(json!({ "type": "image", "mimeType": a.mime_type, "data": a.data }));
                }
            } else {
                self.ctx.notice(
                    NoticeLevel::Warn,
                    "This agent doesn't accept images, so only the text was sent.",
                );
            }
        }
        blocks
    }

    /// The agent can take a message while it works without stopping what it is doing.
    pub fn steerable(&self) -> bool {
        self.queueing()
            || self.steering.load(std::sync::atomic::Ordering::Relaxed)
            || self.interject.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn queueing(&self) -> bool {
        self.queueing.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What a finished `session/prompt` means for the turn.
    fn reply_outcome(&self, v: &Value) -> TurnOutcome {
        // Standard ACP reports `usage.totalTokens`; Grok and some ACP servers report
        // `usage.{inputTokens, outputTokens}` or place metrics under `_meta`.
        let usage = if v["usage"].is_object() {
            &v["usage"]
        } else {
            &v["_meta"]["usage"]
        };
        let total = usage["totalTokens"]
            .as_i64()
            .or_else(|| v["_meta"]["totalTokens"].as_i64())
            .or_else(|| {
                let input = usage["inputTokens"].as_i64();
                let output = usage["outputTokens"].as_i64();
                match (input, output) {
                    (Some(i), Some(o)) => Some(i.saturating_add(o)),
                    (Some(i), None) => Some(i),
                    (None, Some(o)) => Some(o),
                    (None, None) => None,
                }
            });
        if let Some(t) = total {
            if v["_meta"]["totalTokens"].is_i64() && !v["usage"].is_object() {
                // Grok reports a running conversation total in `_meta.totalTokens`.
                self.ctx.set_tokens(t);
            } else {
                self.ctx.add_tokens(t);
            }
        }
        if let Some(input) = usage["inputTokens"].as_i64() {
            let size = usage["contextWindow"]
                .as_i64()
                .or_else(|| v["_meta"]["contextWindow"].as_i64());
            let cost = v["cost"]["amount"]
                .as_f64()
                .or_else(|| v["_meta"]["costUsd"].as_f64());
            self.ctx.usage(Some(input), size, cost);
        }
        if let Some(rate) = parse_acp_rate_limit(v, &v["_meta"]) {
            self.ctx.account_usage(rate);
        }
        match v["stopReason"].as_str().unwrap_or("end_turn") {
            "cancelled" => TurnOutcome::Cancelled,
            "refusal" => TurnOutcome::Refused,
            "max_tokens" => TurnOutcome::CompletedWithNote(
                "Stopped: the model hit its output token limit.".into(),
            ),
            "max_turn_requests" => TurnOutcome::CompletedWithNote(
                "Stopped: the agent reached its maximum number of steps for one turn.".into(),
            ),
            _ => TurnOutcome::Completed,
        }
    }

    /// A new turn starts: messages may join it.
    fn open_extras(&self) {
        let mut st = self.extras.lock();
        st.turn_seq = st.turn_seq.wrapping_add(1);
        st.pending = 0;
        st.closed = false;
        st.outcome = None;
        st.sent = 0;
        st.refused.clear();
        st.keys.clear();
        st.armed = None;
    }

    /// The prompt before message `n` of this turn (`seq`) was answered: once the
    /// events read so far are handled, the agent's next output is message `n`'s.
    async fn arm_extra(&self, seq: u64, n: usize) {
        self.sync_events().await;
        let mut st = self.extras.lock();
        if st.turn_seq == seq && !st.closed {
            st.armed = Some(n);
        }
    }

    /// What an update says about the messages sent into the turn: output after the
    /// prompt before one was answered (queueing agents), or after a tool call finished
    /// (the steering extension, Grok), shows the agent read it.
    fn note_steer_progress(&self, u: &Value) {
        let kind = u["sessionUpdate"].as_str().unwrap_or("");
        let output = matches!(
            kind,
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "plan"
        );
        if self.queueing() {
            if !(output || kind == "tool_call_update") {
                return;
            }
            let key = {
                let mut st = self.extras.lock();
                match st.armed {
                    Some(n) if n < st.keys.len() => {
                        st.armed = None;
                        Some(st.keys[n])
                    }
                    _ => None,
                }
            };
            if let Some(key) = key {
                self.ctx.steer_read(key);
            }
            return;
        }
        if output {
            self.ctx.steer_output();
        } else if kind == "tool_call_update"
            && matches!(u["status"].as_str(), Some("completed" | "failed"))
        {
            self.ctx.steer_boundary();
        }
    }

    /// The turn's own prompt was answered. Waits for the messages delivered into it
    /// (the agent may run one as a turn of its own right after), then closes the turn
    /// to newcomers. After a stop the wait is short: the agent settles them at once.
    async fn settle_extras(&self, mut outcome: TurnOutcome) -> TurnOutcome {
        let mut give_up = None;
        loop {
            {
                let mut st = self.extras.lock();
                if st.pending == 0 {
                    st.closed = true;
                    if let Some(o) = st.outcome.take() {
                        outcome = worse(outcome, o);
                    }
                    return outcome;
                }
            }
            let woken = self.extras_wake.notified();
            if self.ctx.cancel_was_requested() || !self.ctx.is_current(self.generation) {
                let until = *give_up
                    .get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_secs(5));
                if tokio::time::timeout_at(until, woken).await.is_err() {
                    let mut st = self.extras.lock();
                    st.pending = 0;
                    st.closed = true;
                    st.outcome = None;
                    return worse(outcome, TurnOutcome::Cancelled);
                }
            } else {
                woken.await;
            }
        }
    }

    /// Sends a message into the running turn the way Claude Code takes a message typed
    /// meanwhile: as another prompt, which the agent queues and reads at the turn's
    /// next step (after the tool call in flight), without stopping anything.
    /// `_session/steering` is no substitute here: claude-agent-acp delivers it at
    /// priority `now`, which aborts the response being generated.
    async fn deliver_next(self: &Arc<Self>, prompt: &Prompt, key: u64) -> anyhow::Result<Steer> {
        let (seq, nth) = {
            let mut st = self.extras.lock();
            if st.closed {
                return Ok(Steer::NotRunning);
            }
            st.pending += 1;
            st.sent += 1;
            (st.turn_seq, st.sent - 1)
        };
        let blocks = self.blocks(prompt.text.clone(), &prompt.attachments);
        let me = self.clone();
        let mark = self.peer.stderr_mark();
        let prompt = prompt.clone();
        // Written before returning: what the user does next (answering the approval
        // the turn waits on) must reach the agent after this message, not before.
        let reply = match self
            .peer
            .send_request(
                "session/prompt",
                json!({ "sessionId": self.session_id(), "prompt": blocks }),
            )
            .await
        {
            Ok(reply) => reply,
            Err(e) => {
                // Failed to even send to the agent: roll back the pending count and let the
                // caller keep the prompt queued instead of recording it as delivered.
                let notify = {
                    let mut st = self.extras.lock();
                    if st.turn_seq == seq {
                        st.pending = st.pending.saturating_sub(1);
                        true
                    } else {
                        false
                    }
                };
                if notify {
                    self.extras_wake.notify_one();
                }
                return Err(e);
            }
        };
        let at = {
            let mut st = self.extras.lock();
            (st.turn_seq == seq).then(|| {
                st.keys.push(key);
                st.keys.len() - 1
            })
        };
        tokio::spawn(async move {
            let res = reply.await;
            let outcome = match res {
                Ok(v) => {
                    let outcome = me.reply_outcome(&v);
                    // Answered: the agent read it, and the next one is up.
                    if !matches!(outcome, TurnOutcome::Cancelled) {
                        me.ctx.steer_read(key);
                        if let Some(at) = at {
                            me.arm_extra(seq, at + 1).await;
                        }
                    }
                    outcome
                }
                Err(_) if me.ctx.cancel_was_requested() => TurnOutcome::Cancelled,
                Err(e) => {
                    // The agent answered that it won't take it: keep it in the queue (on hold)
                    // rather than lose it. Not when the process went away (stopped or crashed):
                    // it may have read the message already, and it is shown as sent.
                    let refused = crate::jsonrpc::error_code(&e).is_some_and(|c| {
                        c != crate::jsonrpc::CODE_EXITED && c != crate::jsonrpc::CODE_TOO_LARGE
                    });
                    if refused && me.ctx.is_current(me.generation) {
                        let _order = me.requeueing.lock();
                        let at = {
                            let mut st = me.extras.lock();
                            if st.turn_seq == seq {
                                st.refused.push(nth);
                                st.refused.iter().filter(|&&n| n < nth).count()
                            } else {
                                0
                            }
                        };
                        me.ctx.requeue_paused_at(at, prompt);
                        me.ctx.steer_requeued(key);
                    }
                    TurnOutcome::Failed(format!("{:#}", auth_hint(me.peer.with_stderr(e, mark))))
                }
            };
            let notify = {
                let mut st = me.extras.lock();
                if st.turn_seq != seq {
                    false
                } else {
                    st.pending = st.pending.saturating_sub(1);
                    st.outcome = Some(match st.outcome.take() {
                        Some(o) => worse(o, outcome),
                        None => outcome,
                    });
                    true
                }
            };
            if notify {
                me.extras_wake.notify_one();
            }
        });
        Ok(Steer::Injected)
    }

    /// Sends a message into the running turn and keeps it running: as a queued
    /// prompt where the agent has that (see `deliver_next`), else through the
    /// steering extension (the agent reads it at its next step; a tool still running
    /// moves to the background).
    pub async fn steer(self: &Arc<Self>, prompt: &Prompt, key: u64) -> anyhow::Result<Steer> {
        if self.queueing() {
            return self.deliver_next(prompt, key).await;
        }
        if !self.steerable() {
            return Ok(Steer::Unsupported);
        }
        if self.interject.load(std::sync::atomic::Ordering::Relaxed)
            && !self.steering.load(std::sync::atomic::Ordering::Relaxed)
        {
            // Grok takes plain text only: a message with attachments waits its turn.
            if !prompt.attachments.is_empty() {
                return Ok(Steer::Unsupported);
            }
            // The turn's reply is in: Grok has no turn left to take it.
            if self.extras.lock().closed {
                return Ok(Steer::NotRunning);
            }
            self.peer
                .request_timeout(
                    GROK_INTERJECT_METHOD,
                    json!({ "sessionId": self.session_id(), "text": prompt.text }),
                    Some(crate::session::steer_timeout()),
                )
                .await?;
            return Ok(Steer::Injected);
        }
        let blocks = self.blocks(prompt.text.clone(), &prompt.attachments);
        let resp = self
            .peer
            .request_timeout(
                STEER_METHOD,
                json!({
                    "sessionId": self.session_id(),
                    "prompt": blocks,
                    // When the turn already ended, say so instead of starting one we
                    // wouldn't be tracking: the caller sends it as a normal prompt.
                    "_meta": { "steering": { "idleBehavior": "promptRequired" } }
                }),
                Some(crate::session::steer_timeout()),
            )
            .await?;
        Ok(match resp["outcome"].as_str() {
            Some("promptRequired") => Steer::NotRunning,
            _ => Steer::Injected,
        })
    }

    /// Waits until the event loop has handled everything read before this call.
    async fn sync_events(&self) {
        if self.peer.is_closed() {
            return;
        }
        let n = self
            .next_barrier
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.barriers.lock().insert(n, tx);
        self.peer.barrier(n);
        let _ = tokio::time::timeout(Duration::from_secs(10), rx).await;
        self.barriers.lock().remove(&n);
    }

    pub async fn cancel(&self) -> anyhow::Result<()> {
        let pending: Vec<(String, Value)> = self.perms.lock().drain().collect();
        for (req, rpc_id) in pending {
            let _ = self
                .peer
                .respond(rpc_id, json!({ "outcome": { "outcome": "cancelled" } }))
                .await;
            self.ctx.permission_resolved(&req, "cancelled");
        }
        let questions: Vec<(String, (Value, QuestionWire))> =
            self.questions.lock().drain().collect();
        for (req, (rpc_id, wire)) in questions {
            let _ = self.peer.respond(rpc_id, wire.unanswered(false)).await;
            self.ctx.question_resolved(&req, "cancelled", None);
        }
        self.peer
            .notify("session/cancel", json!({ "sessionId": self.session_id() }))
            .await
    }

    /// Answers a question (`None` skips it: the agent hears you didn't answer).
    pub async fn respond_question(
        &self,
        request_id: &str,
        answers: Option<serde_json::Map<String, Value>>,
    ) -> anyhow::Result<()> {
        let fields = self
            .ctx
            .pending_question_fields(request_id)
            .ok_or_else(|| anyhow!("This question is no longer waiting for an answer."))?;
        if let Some(a) = &answers {
            crate::questions::validate(&fields, a).map_err(|e| anyhow!(e))?;
        }
        let answering = self
            .ctx
            .begin_answer(request_id)
            .ok_or_else(|| anyhow!("This question is no longer waiting for an answer."))?;
        let (rpc_id, wire) = self
            .questions
            .lock()
            .remove(request_id)
            .ok_or_else(|| anyhow!("This question is no longer waiting for an answer."))?;
        let reply = match (&answers, &wire) {
            (Some(a), QuestionWire::Form(schema)) => json!({
                "action": "accept",
                "content": crate::questions::content_for_schema(schema, a),
            }),
            (Some(a), QuestionWire::Grok(_)) => crate::questions::grok_answers(&fields, a),
            (None, wire) => wire.unanswered(true),
        };
        if let Err(e) = self.peer.respond(rpc_id.clone(), reply).await {
            // Still answerable if the write failed (e.g. a transient pipe error), unless its
            // turn is over: then releasing it closes the card (`AnswerGuard`), and the entry
            // goes with it.
            drop(answering);
            if self.ctx.is_pending(request_id) {
                self.questions
                    .lock()
                    .insert(request_id.to_string(), (rpc_id, wire));
            }
            return Err(e);
        }
        let resolution = if answers.is_some() {
            "answered"
        } else {
            "skipped"
        };
        // The agent got the real answers; the conversation keeps them without secrets.
        let kept = answers
            .as_ref()
            .map(|a| crate::questions::redact(&fields, a));
        self.ctx.question_resolved(request_id, resolution, kept);
        Ok(())
    }

    pub async fn respond_permission(
        &self,
        request_id: &str,
        option_id: &str,
    ) -> anyhow::Result<()> {
        let answering = self
            .ctx
            .begin_answer(request_id)
            .ok_or_else(|| anyhow!("This approval is no longer pending."))?;
        let rpc_id = self
            .perms
            .lock()
            .remove(request_id)
            .ok_or_else(|| anyhow!("This approval is no longer pending."))?;
        if let Err(e) = self
            .peer
            .respond(
                rpc_id.clone(),
                json!({ "outcome": { "outcome": "selected", "optionId": option_id } }),
            )
            .await
        {
            drop(answering);
            if self.ctx.is_pending(request_id) {
                self.perms.lock().insert(request_id.to_string(), rpc_id);
            }
            return Err(e);
        }
        self.ctx.permission_resolved(request_id, option_id);
        Ok(())
    }

    pub async fn set_config(&self, option_id: &str, value: &str) -> anyhow::Result<()> {
        let source = self
            .config_src
            .lock()
            .get(option_id)
            .copied()
            .unwrap_or(ConfigSource::ConfigOption);
        let sid = self.session_id();
        match source {
            ConfigSource::ConfigOption => {
                let resp = self
                    .peer
                    .request(
                        "session/set_config_option",
                        json!({ "sessionId": sid, "configId": option_id, "value": value }),
                    )
                    .await?;
                if resp["configOptions"].is_array() {
                    self.apply_session_config(&resp);
                    return Ok(());
                }
            }
            ConfigSource::Mode => {
                self.peer
                    .request(
                        "session/set_mode",
                        json!({ "sessionId": sid, "modeId": value }),
                    )
                    .await?;
            }
            ConfigSource::Model => {
                self.peer
                    .request(
                        "session/set_model",
                        json!({ "sessionId": sid, "modelId": value }),
                    )
                    .await?;
            }
        }
        self.ctx.set_config_value(option_id, value);
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.peer.kill().await;
    }

    pub fn is_closed(&self) -> bool {
        self.peer.is_closed()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn handle_update(&self, u: &Value, params_meta: &Value) {
        let ctx = &self.ctx;
        // A sub-agent's own text isn't part of the main conversation; its result arrives
        // as its parent call's output. Dropped here rather than merged into the main stream.
        let from_subagent = extract_parent_tool_call_id(u).is_some();
        if !ctx.replaying() {
            apply_meta_usage(ctx, params_meta);
            if !from_subagent {
                self.note_steer_progress(u);
            }
        }
        match u["sessionUpdate"].as_str().unwrap_or("") {
            "agent_message_chunk" | "agent_thought_chunk" if from_subagent => {}
            "agent_message_chunk" => {
                let c = &u["content"];
                if c["type"] == "image" {
                    message_image(ctx, c);
                } else if let Some(t) = content_text(c) {
                    ctx.append_text(StreamKind::Message, None, &t);
                }
            }
            "agent_thought_chunk" => {
                if let Some(t) = content_text(&u["content"]) {
                    ctx.append_text(StreamKind::Thought, None, &t);
                }
            }
            "tool_call" | "tool_call_update" => {
                let Some(id) = u["toolCallId"].as_str() else {
                    return;
                };
                ctx.tool_call(id, |b| apply_tool_fields(b, u));
                self.show_sent_files(id, u);
            }
            "plan" => {
                let entries = u["entries"]
                    .as_array()
                    .map(|a| a.iter().map(parse_plan_entry).collect())
                    .unwrap_or_default();
                ctx.plan(entries);
            }
            "usage_update" => {
                // A replayed cost is already counted.
                let cost = if ctx.replaying() {
                    None
                } else {
                    u["cost"]["amount"]
                        .as_f64()
                        .or_else(|| u["costUsd"].as_f64())
                };
                let used = u["used"]
                    .as_i64()
                    .or_else(|| u["usedTokens"].as_i64())
                    .or_else(|| u["contextUsed"].as_i64())
                    .or_else(|| u["usage"]["inputTokens"].as_i64());
                let size = u["size"]
                    .as_i64()
                    .or_else(|| u["contextSize"].as_i64())
                    .or_else(|| u["contextWindow"].as_i64());
                ctx.usage(used, size, cost);
                if !ctx.replaying() {
                    if let Some(total) = u["totalTokens"]
                        .as_i64()
                        .or_else(|| u["usage"]["totalTokens"].as_i64())
                    {
                        ctx.set_tokens(total);
                    }
                    // Rate-limit / quota snapshots ride along in `_meta` (Claude, Gemini, Grok, etc.).
                    if let Some(usage) = parse_acp_rate_limit(u, params_meta) {
                        ctx.account_usage(usage);
                    }
                }
            }
            "session_info_update" => {
                if let Some(t) = u["title"].as_str() {
                    ctx.set_title_suggestion(t);
                }
            }
            "available_commands_update" => {
                let commands = u["availableCommands"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| {
                                Some(SlashCommand {
                                    name: c["name"].as_str()?.trim_start_matches('/').to_string(),
                                    description: c["description"].as_str().map(str::to_string),
                                    hint: c["input"]["hint"].as_str().map(str::to_string),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ctx.set_commands(commands);
            }
            "current_mode_update" => {
                if let Some(m) = u["currentModeId"].as_str() {
                    ctx.set_config_value("mode", m);
                }
            }
            "config_option_update" | "config_options_update" if u["configOptions"].is_array() => {
                self.apply_session_config(u);
            }
            _ => {}
        }
    }

    /// Shows the agent's permission request. Returns false if it can't be shown
    /// (no choices offered); the caller then declines it.
    /// A form elicitation: Claude's AskUserQuestion (via claude-agent-acp) or an MCP
    /// server's form. Returns false when it can't be shown (the caller declines it).
    /// Claude Code's SendUserFile hands files to the person (as cards in Claude's own apps), and
    /// nothing in Kvistcode would show them. Once the call succeeds they appear as a reply: the
    /// caption, then each picture (loaded from disk like any screenshot in a reply) or file path.
    fn show_sent_files(&self, id: &str, u: &Value) {
        let mut pending = self.sent_files.lock();
        let tool = u["_meta"]["claudeCode"]["toolName"]
            .as_str()
            .or_else(|| u["title"].as_str());
        if tool == Some("SendUserFile") {
            if let Some(text) = sent_files_text(&u["rawInput"]) {
                pending.insert(id.to_string(), text);
            }
        }
        match u["status"].as_str() {
            Some("completed") => {
                if let Some(text) = pending.remove(id) {
                    drop(pending);
                    self.ctx.push(ItemBody::AgentMessage {
                        text,
                        images: Vec::new(),
                    });
                }
            }
            Some("failed") => {
                pending.remove(id);
            }
            _ => {}
        }
    }

    fn on_question(&self, rpc_id: Value, params: &Value) -> bool {
        // Only forms were advertised; a URL elicitation has no fields to show. Nor is a
        // question asked after the user cancelled the turn (declined).
        if params["mode"].as_str().is_some_and(|m| m != "form") || self.ctx.cancel_was_requested() {
            return false;
        }
        let schema = params["requestedSchema"].clone();
        let fields = crate::questions::fields_from_schema(&schema);
        if fields.is_empty() {
            return false;
        }
        let message = params["message"]
            .as_str()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("The agent has a question")
            .to_string();
        let request_id = uuid::Uuid::new_v4().to_string();
        self.questions
            .lock()
            .insert(request_id.clone(), (rpc_id, QuestionWire::Form(schema)));
        self.ctx
            .question_requested(&request_id, message, None, fields);
        true
    }

    /// Grok's `_x.ai/ask_user_question`: questions with options, shown like any other.
    /// Returns false when it can't be shown (the caller answers `cancelled`, which Grok
    /// takes as unanswered; an error would fail its tool call).
    fn on_grok_question(&self, rpc_id: Value, params: &Value, envelope: &Value) -> bool {
        if self.ctx.cancel_was_requested() {
            return false;
        }
        let questions = params["questions"].as_array().cloned().unwrap_or_default();
        let fields = crate::questions::fields_from_grok(&questions);
        if fields.is_empty() {
            return false;
        }
        let message = if questions.len() == 1 {
            "The agent has a question"
        } else {
            "The agent has some questions"
        };
        // A forwarded request may carry the tool call id on its wrapper instead.
        let tool_call = params["toolCallId"]
            .as_str()
            .or_else(|| envelope["toolCallId"].as_str())
            .map(str::to_string);
        let request_id = uuid::Uuid::new_v4().to_string();
        self.questions
            .lock()
            .insert(request_id.clone(), (rpc_id, QuestionWire::Grok(tool_call)));
        self.ctx
            .question_requested(&request_id, message.to_string(), None, fields);
        true
    }

    /// Grok stopped waiting for the question of tool call `tool_call_id` (it timed out):
    /// it sends no `$/cancel_request`, only this, so the card is closed here. A question
    /// that came without a tool call id is matched when it is the only such one open.
    fn on_grok_interaction_resolved(&self, tool_call_id: &str) {
        let question = {
            let mut questions = self.questions.lock();
            let key = questions
                .iter()
                .find(|(_, (_, w))| matches!(w, QuestionWire::Grok(Some(t)) if t == tool_call_id))
                .map(|(k, _)| k.clone())
                .or_else(|| {
                    let mut unnamed = questions
                        .iter()
                        .filter(|(_, (_, w))| matches!(w, QuestionWire::Grok(None)))
                        .map(|(k, _)| k.clone());
                    match (unnamed.next(), unnamed.next()) {
                        (Some(k), None) => Some(k),
                        _ => None,
                    }
                });
            key.and_then(|k| questions.remove(&k).map(|_| k))
        };
        if let Some(req) = question {
            self.ctx.question_resolved(&req, "cancelled", None);
        }
    }

    /// Drops approvals and questions whose cards are closed (their turn ended); one that
    /// arrived as the turn ended keeps its open card and stays answerable.
    fn forget_closed_requests(&self) {
        self.perms.lock().retain(|id, _| self.ctx.is_pending(id));
        self.questions
            .lock()
            .retain(|id, _| self.ctx.is_pending(id));
    }

    /// The agent withdrew its request `rpc_id` (JSON-RPC `$/cancel_request`).
    fn on_request_cancelled(&self, rpc_id: &Value) {
        let perm = {
            let mut perms = self.perms.lock();
            let key = perms
                .iter()
                .find(|(_, id)| *id == rpc_id)
                .map(|(k, _)| k.clone());
            key.and_then(|k| perms.remove(&k).map(|_| k))
        };
        if let Some(req) = perm {
            self.ctx.permission_resolved(&req, "cancelled");
        }
        let question = {
            let mut questions = self.questions.lock();
            let key = questions
                .iter()
                .find(|(_, (id, _))| id == rpc_id)
                .map(|(k, _)| k.clone());
            key.and_then(|k| questions.remove(&k).map(|_| k))
        };
        if let Some(req) = question {
            self.ctx.question_resolved(&req, "cancelled", None);
        }
    }

    /// Shows an approval, or answers it right away: `Some(reply)` goes back to the agent now.
    fn on_permission_request(&self, rpc_id: Value, params: &Value) -> Option<Value> {
        // Asked after the user cancelled the turn: never shown, never allowed for them.
        if self.ctx.cancel_was_requested() {
            return Some(json!({ "outcome": { "outcome": "cancelled" } }));
        }
        let tc = &params["toolCall"];
        let request_id = uuid::Uuid::new_v4().to_string();
        let title = tc["title"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                tc["toolCallId"]
                    .as_str()
                    .and_then(|id| match self.ctx.tool_call_body(id) {
                        Some(ItemBody::ToolCall { title, .. }) => Some(title),
                        _ => None,
                    })
            })
            .unwrap_or_else(|| "The agent wants to perform an action".into());
        let options: Vec<PermissionOption> = params["options"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| {
                        Some(PermissionOption {
                            id: o["optionId"].as_str()?.to_string(),
                            name: o["name"].as_str().unwrap_or("Option").to_string(),
                            kind: PermissionOptionKind::parse(o["kind"].as_str().unwrap_or("")),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if options.is_empty() {
            self.ctx.notice(
                NoticeLevel::Warn,
                format!("The agent asked to \u{201c}{title}\u{201d} without offering any choices, so Kvistcode declined it."),
            );
            return Some(json!({ "outcome": { "outcome": "cancelled" } }));
        }
        let plan = crate::plan_approval::plan_from_tool_call(tc);
        // A plan to approve always waits for the user, even one that came without its text.
        if plan.is_none()
            && !crate::plan_approval::is_plan_approval_call(tc)
            && self.ctx.answers_permissions_itself()
        {
            if let Some(allow) = crate::session::auto_allow_option(&options) {
                return Some(json!({ "outcome": { "outcome": "selected", "optionId": allow } }));
            }
        }
        let mut diffs = Vec::new();
        collect_diffs(&tc["content"], &mut diffs);
        let command = raw_command(&tc["rawInput"]);
        let kind = tc["kind"].as_str().map(ToolKind::parse);
        self.perms.lock().insert(request_id.clone(), rpc_id);
        self.ctx.permission_requested_with_plan(
            &request_id,
            title,
            kind,
            command,
            diffs,
            options,
            plan,
        );
        None
    }
}

/// The reply that shows a SendUserFile call's files (`{"files": [paths], "caption": …}`), or None
/// when it names none. Paths are percent-encoded: the apps decode them, and nothing in a file name
/// can break the markdown.
fn sent_files_text(input: &Value) -> Option<String> {
    let files: Vec<&str> = input["files"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    if files.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(caption) = input["caption"].as_str().map(str::trim) {
        if !caption.is_empty() {
            parts.push(caption.to_string());
        }
    }
    for f in files {
        let path = Path::new(f);
        if crate::files::image_mime(path).is_some() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut alt = String::new();
            for c in name.chars() {
                match c {
                    '[' | ']' | '\\' => {
                        alt.push('\\');
                        alt.push(c);
                    }
                    '\n' | '\r' => alt.push(' '),
                    c => alt.push(c),
                }
            }
            parts.push(format!("![{alt}]({})", crate::files::percent_encode(f)));
        } else if f.contains(['`', '\n', '\r']) {
            parts.push(f.replace(['\n', '\r'], " "));
        } else {
            parts.push(format!("`{f}`"));
        }
    }
    Some(parts.join("\n\n"))
}

async fn event_loop(
    driver: std::sync::Weak<AcpDriver>,
    peer: Arc<Peer>,
    ctx: Arc<AgentCtx>,
    mut rx: mpsc::UnboundedReceiver<Incoming>,
    generation: u64,
) {
    while let Some(msg) = rx.recv().await {
        // A retired process's leftovers must not touch the current turn: each event
        // is applied inside `with_current_generation`, atomically with that check.
        if !ctx.is_current(generation) && !matches!(msg, Incoming::Closed | Incoming::Barrier(_)) {
            continue;
        }
        match msg {
            Incoming::Notification { method, params } => {
                ctx.with_current_generation(generation, || {
                    // History replayed by session/load is already in the timeline; only
                    // timeline updates are skipped (commands, modes, config and usage
                    // still apply).
                    let skip = ctx.replaying() && is_timeline_update(&params["update"]);
                    if method == "session/update" && !skip {
                        if let Some(d) = driver.upgrade() {
                            d.handle_update(&params["update"], &params["_meta"]);
                        }
                    } else if method == "_x.ai/session_notification"
                        && params["update"]["sessionUpdate"] == "interaction_resolved"
                    {
                        if let (Some(d), Some(t)) =
                            (driver.upgrade(), params["update"]["toolCallId"].as_str())
                        {
                            d.on_grok_interaction_resolved(t);
                        }
                    } else if method == "$/cancel_request" {
                        // The agent gave up on a request it made (an approval or a question):
                        // nobody is listening for the answer anymore.
                        if let Some(d) = driver.upgrade() {
                            d.on_request_cancelled(&params["id"]);
                        }
                    }
                });
            }
            Incoming::Request { id, method, params } => match method.as_str() {
                "session/request_permission" => {
                    // None: the process was retired meanwhile; nobody waits for a reply.
                    let reply =
                        ctx.with_current_generation(generation, || match driver.upgrade() {
                            Some(d) => d.on_permission_request(id.clone(), &params),
                            None => Some(json!({ "outcome": { "outcome": "cancelled" } })),
                        });
                    if let Some(Some(reply)) = reply {
                        let _ = peer.respond(id, reply).await;
                    }
                }
                "elicitation/create" => {
                    let shown = ctx.with_current_generation(generation, || {
                        driver
                            .upgrade()
                            .is_some_and(|d| d.on_question(id.clone(), &params))
                    });
                    if shown == Some(false) {
                        let _ = peer.respond(id, json!({ "action": "decline" })).await;
                    }
                }
                GROK_ASK_METHOD => {
                    // Grok's leader may forward it wrapped: `{method, params}` around the request.
                    let inner = if params["method"].is_string() {
                        &params["params"]
                    } else {
                        &params
                    };
                    let shown = ctx.with_current_generation(generation, || {
                        driver
                            .upgrade()
                            .is_some_and(|d| d.on_grok_question(id.clone(), inner, &params))
                    });
                    if shown != Some(true) {
                        let _ = peer.respond(id, json!({ "outcome": "cancelled" })).await;
                    }
                }
                _ => {
                    let _ = peer
                        .respond_error(
                            id,
                            -32601,
                            &format!("{method} is not supported by Kvistcode"),
                        )
                        .await;
                }
            },
            Incoming::Barrier(REPLAY_DONE) => ctx.set_replaying(generation, false),
            Incoming::Barrier(n) => {
                if let Some(d) = driver.upgrade() {
                    if let Some(tx) = d.barriers.lock().remove(&n) {
                        let _ = tx.send(());
                    }
                }
            }
            Incoming::Closed => {
                ctx.process_exited(generation, peer.turn_stderr(8));
                // The agent exited on its own: make sure nothing it started lives on.
                peer.kill().await;
                break;
            }
        }
    }
}

/// Starts an ACP agent, completes `initialize`, and describes who answered.
pub async fn probe(
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    cwd: &Path,
) -> anyhow::Result<String> {
    let (peer, _rx) = Peer::spawn(SpawnOptions {
        program,
        args,
        cwd,
        env,
        env_remove: &[],
        label: "probe",
        children_file: None,
        temp_dir: None,
    })?;
    let res = peer
        .request_timeout(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": env!("CARGO_PKG_VERSION") }
            }),
            Some(Duration::from_secs(30)),
        )
        .await;
    let tail = peer.stderr_tail(4);
    peer.kill().await;
    let init = res.map_err(|e| {
        if tail.trim().is_empty() {
            e
        } else {
            e.context(format!("agent output:\n{tail}"))
        }
    })?;
    let info = &init["agentInfo"];
    let name = info["title"]
        .as_str()
        .or_else(|| info["name"].as_str())
        .unwrap_or("ACP agent");
    let version = info["version"]
        .as_str()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    let protocol = init["protocolVersion"].as_i64().unwrap_or(PROTOCOL_VERSION);
    Ok(format!("{name}{version} (ACP v{protocol})"))
}

/// Runs a single read-only prompt on a short-lived ACP process, denying any permission or
/// elicitation request and always killing the process before returning.
#[allow(clippy::too_many_arguments)]
pub async fn one_shot_prompt(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    env_remove: &[String],
    children_file: Option<&Path>,
    temp_dir: Option<&Path>,
    guidance: &str,
    model: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> anyhow::Result<String> {
    let (peer, mut rx) = Peer::spawn(SpawnOptions {
        program,
        args,
        cwd,
        env,
        env_remove,
        label: "auto-review-acp",
        children_file,
        temp_dir,
    })?;

    let collected = Arc::new(Mutex::new(String::new()));
    let collected_loop = collected.clone();
    let peer_loop = peer.clone();
    let (barrier_tx, barrier_rx) = tokio::sync::oneshot::channel::<()>();
    let collector = tokio::spawn(async move {
        let mut barrier_tx = Some(barrier_tx);
        while let Some(msg) = rx.recv().await {
            match msg {
                Incoming::Notification { method, params } if method == "session/update" => {
                    let upd = &params["update"];
                    // Ignore subagent chatter when present.
                    let is_subagent = upd["_meta"]["claudeCode"]["parentToolUseId"]
                        .as_str()
                        .is_some();
                    if !is_subagent && upd["sessionUpdate"].as_str() == Some("agent_message_chunk")
                    {
                        if let Some(t) = upd["content"]["text"].as_str() {
                            collected_loop.lock().push_str(t);
                        }
                    }
                }
                Incoming::Request { id, method, params } => {
                    if method == "session/request_permission" {
                        let reject_id = params["options"].as_array().and_then(|opts| {
                            opts.iter().find_map(|o| {
                                let kind = o["kind"].as_str().unwrap_or("");
                                (kind == "reject_once" || kind == "reject_always")
                                    .then(|| o["optionId"].as_str().map(str::to_string))
                                    .flatten()
                            })
                        });
                        let outcome = match reject_id {
                            Some(opt) => json!({ "outcome": "selected", "optionId": opt }),
                            None => json!({ "outcome": "cancelled" }),
                        };
                        let _ = peer_loop.respond(id, json!({ "outcome": outcome })).await;
                    } else if method == "elicitation/create" {
                        let _ = peer_loop
                            .respond(id, json!({ "action": "decline", "content": null }))
                            .await;
                    } else {
                        let _ = peer_loop
                            .respond_error(id, -32601, "unsupported in read-only review")
                            .await;
                    }
                }
                Incoming::Barrier(1) => {
                    if let Some(tx) = barrier_tx.take() {
                        let _ = tx.send(());
                    }
                }
                Incoming::Closed => {
                    if let Some(tx) = barrier_tx.take() {
                        let _ = tx.send(());
                    }
                    break;
                }
                _ => {}
            }
        }
    });

    let work = async {
        let init = peer
            .request_timeout(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                    "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": env!("CARGO_PKG_VERSION") }
                }),
                Some(Duration::from_secs(60)),
            )
            .await
            .map_err(|e| peer.with_stderr(e, 0))?;
        let caps = &init["agentCapabilities"];
        let mut new_params = json!({
            "cwd": cwd.to_string_lossy(),
            "mcpServers": [],
        });
        if let Some(sp) = system_prompt(caps, guidance) {
            new_params["systemPrompt"] = sp;
        }
        let session = peer
            .request_timeout("session/new", new_params, Some(Duration::from_secs(60)))
            .await
            .map_err(|e| peer.with_stderr(e, 0))?;
        let sid = session["sessionId"]
            .as_str()
            .ok_or_else(|| anyhow!("Reviewer returned no session id"))?
            .to_string();

        if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
            // Try ACP config option first, then legacy session/set_model; ignore unsupported.
            let cfg_res = peer
                .request_timeout(
                    "session/set_config_option",
                    json!({ "sessionId": sid, "configId": "model", "value": m }),
                    Some(Duration::from_secs(15)),
                )
                .await;
            if cfg_res.is_err() {
                let _ = peer
                    .request_timeout(
                        "session/set_model",
                        json!({ "sessionId": sid, "modelId": m }),
                        Some(Duration::from_secs(15)),
                    )
                    .await;
            }
        }

        let mark = peer.stderr_mark();
        let prompt_res = peer
            .request_timeout(
                "session/prompt",
                json!({
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": prompt }],
                }),
                Some(timeout),
            )
            .await
            .map_err(|e| peer.with_stderr(e, mark))?;

        if let Some(reason) = prompt_res["stopReason"].as_str() {
            if reason == "refusal" {
                return Err(anyhow!("Reviewer declined the review request"));
            }
        }

        peer.barrier(1);
        let _ = tokio::time::timeout(Duration::from_secs(2), barrier_rx).await;
        Ok::<String, anyhow::Error>(collected.lock().clone())
    }
    .await;

    peer.kill().await;
    collector.abort();
    work
}

/// Kvistcode's note to the agent (see `guidance`), appended to its own system prompt, for agents that
/// advertise `sessionCapabilities.systemPrompt`; others never see the field.
fn system_prompt(caps: &Value, guidance: &str) -> Option<Value> {
    let cap = caps["sessionCapabilities"].get("systemPrompt")?;
    if cap.is_null() || cap == &Value::Bool(false) {
        return None;
    }
    Some(json!({
        "mode": "append",
        "content": [{ "type": "text", "text": guidance }],
    }))
}

/// The names of the enabled remote (HTTP) MCP servers `mcp_json` leaves out because the
/// agent doesn't support them, so the user can be told instead of finding them missing.
fn http_servers_left_out<'a>(servers: &'a [McpServer], caps: &Value) -> Vec<&'a str> {
    if caps["mcpCapabilities"]["http"].as_bool().unwrap_or(false) {
        return Vec::new();
    }
    servers
        .iter()
        .filter(|s| s.enabled && s.transport == McpTransport::Http && !s.url.trim().is_empty())
        .map(|s| s.name.trim())
        .filter(|name| !name.is_empty())
        .collect()
}

/// MCP servers in ACP's wire format (HTTP ones only if the agent supports them).
fn mcp_json(servers: &[McpServer], caps: &Value) -> Value {
    let http_ok = caps["mcpCapabilities"]["http"].as_bool().unwrap_or(false);
    let kv = |list: &[KeyValue]| -> Vec<Value> {
        list.iter()
            .filter(|e| !crate::secrets::is_unresolved(&e.value))
            .map(|e| json!({ "name": e.name, "value": e.value }))
            .collect()
    };
    Value::Array(
        servers
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|s| match s.transport {
                McpTransport::Stdio if !s.command.trim().is_empty() => {
                    let (command, args) = crate::childenv::mcp_launch(&s.command, &s.args);
                    Some(json!({
                        "name": s.name,
                        "command": command,
                        "args": args,
                        "env": kv(&s.env),
                    }))
                }
                McpTransport::Http if http_ok && !s.url.trim().is_empty() => Some(json!({
                    "type": "http",
                    "name": s.name,
                    "url": s.url,
                    "headers": kv(&s.headers),
                })),
                _ => None,
            })
            .collect(),
    )
}

/// `session/update` kinds that add to the timeline (skipped while replaying).
fn is_timeline_update(u: &Value) -> bool {
    matches!(
        u["sessionUpdate"].as_str().unwrap_or(""),
        "agent_message_chunk"
            | "agent_thought_chunk"
            | "user_message_chunk"
            | "tool_call"
            | "tool_call_update"
            | "plan"
    )
}

fn auth_hint(e: anyhow::Error) -> anyhow::Error {
    if looks_like_auth_error(&format!("{e:#}")) {
        e.context("Sign-in required: open Accounts and sign in to this account")
    } else {
        e
    }
}

fn content_text(c: &Value) -> Option<String> {
    match c["type"].as_str() {
        Some("text") => c["text"].as_str().map(str::to_string),
        Some("resource_link") => c["uri"].as_str().map(|u| format!("[{u}]")),
        _ => None,
    }
}

fn raw_command(raw: &Value) -> Option<String> {
    match &raw["command"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

/// A title for a tool call that came without one: its command, else the file, pattern,
/// address or query it works on (with the tool's name when there is one).
fn title_from_input(command: Option<&str>, input: &Value, tool: Option<&str>) -> Option<String> {
    if let Some(c) = command.map(str::trim).filter(|c| !c.is_empty()) {
        return Some(c.to_string());
    }
    let target = non_empty_str(
        input,
        &[
            "file_path",
            "filePath",
            "path",
            "notebook_path",
            "pattern",
            "url",
            "query",
            "description",
        ],
    )
    .map(|t| short_line(t, 120));
    match (tool.map(str::trim).filter(|t| !t.is_empty()), target) {
        (Some(t), Some(x)) => Some(format!("{t} {x}")),
        (None, Some(x)) => Some(x),
        (Some(t), None) => Some(t.to_string()),
        (None, None) => None,
    }
}

fn collect_diffs(content: &Value, out: &mut Vec<FileDiff>) {
    if let Some(list) = content.as_array() {
        for c in list {
            if c["type"] == "diff" {
                if let Some(path) = c["path"].as_str() {
                    out.retain(|d| d.path != path);
                    out.push(FileDiff {
                        path: path.to_string(),
                        old_text: c["oldText"].as_str().map(str::to_string),
                        new_text: c["newText"].as_str().map(str::to_string),
                        unified: None,
                    });
                }
            }
        }
    }
}

/// Extracts a parent sub-agent tool call id from an ACP update across providers:
/// Claude (`_meta.claudeCode.parentToolUseId`), standard/Antigravity/Grok top-level
/// or `_meta` `parentToolCallId` / `parent_tool_call_id` / `parentToolUseId`, or any
/// provider-scoped `_meta.<provider>.parentTool*` field.
fn extract_parent_tool_call_id(u: &Value) -> Option<&str> {
    fn pick(obj: &Value) -> Option<&str> {
        obj["parentToolUseId"]
            .as_str()
            .or_else(|| obj["parentToolCallId"].as_str())
            .or_else(|| obj["parent_tool_call_id"].as_str())
            .filter(|s| !s.is_empty())
    }
    pick(&u["_meta"]["claudeCode"])
        .or_else(|| pick(u))
        .or_else(|| pick(&u["_meta"]))
        .or_else(|| {
            u["_meta"]
                .as_object()?
                .values()
                .filter(|v| v.is_object())
                .find_map(pick)
        })
}

/// Extracts the canonical tool name from an ACP `tool_call` / `tool_call_update` across
/// providers (Claude `_meta.claudeCode.toolName`, Grok/Antigravity/generic `_meta.toolName`
/// or `_meta.<provider>.toolName`, top-level `toolName`/`name`, or leading token of `title`).
fn extract_tool_name(u: &Value) -> Option<&str> {
    fn pick(obj: &Value) -> Option<&str> {
        obj["toolName"]
            .as_str()
            .or_else(|| obj["tool_name"].as_str())
            .or_else(|| obj["name"].as_str())
            .filter(|s| !s.is_empty())
    }
    pick(&u["_meta"]["claudeCode"])
        .or_else(|| pick(&u["_meta"]))
        .or_else(|| {
            u["_meta"]
                .as_object()?
                .values()
                .filter(|v| v.is_object())
                .find_map(pick)
        })
        .or_else(|| pick(u))
        .or_else(|| {
            let title = u["title"].as_str()?.trim();
            let head = title
                .split(|c: char| c.is_whitespace() || matches!(c, ':' | '(' | '·'))
                .next()?
                .trim();
            (!head.is_empty()).then_some(head)
        })
}

/// Exact (case-insensitive) tool names that launch a sub-agent across ACP providers:
/// Claude (`Agent`/`Task`), Antigravity/Gemini (`invoke_subagent`, `delegate_to_agent`, …),
/// Grok and custom ACP agents (`subagent`, `spawn_subagent`, `spawn_agent`, `delegate`, …).
fn is_subagent_tool(name: &str, input: &Value) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower == "swarm" {
        return input["action"]
            .as_str()
            .is_some_and(|a| a.eq_ignore_ascii_case("add"));
    }
    matches!(
        lower.as_str(),
        "agent"
            | "task"
            | "invoke_subagent"
            | "run_subagent"
            | "delegate_to_agent"
            | "dispatch_agent"
            | "subagent"
            | "spawn_subagent"
            | "spawn_agent"
            | "delegate"
            | "delegate_task"
            | "codebase_investigator"
            | "generalist"
            | "run_workflow"
    )
}

fn non_empty_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))
}

fn short_line(s: &str, max: usize) -> String {
    let first = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if first.chars().count() <= max {
        first.to_string()
    } else {
        let mut out: String = first.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn apply_subagent_fields(
    tool_name: &str,
    input: &Value,
    meta_sub: &Value,
    subagent: &mut Option<SubAgent>,
    tool_kind: &mut ToolKind,
) {
    let sa = subagent.get_or_insert_with(SubAgent::default);
    let lower = tool_name.trim().to_ascii_lowercase();
    if let Some(k) = non_empty_str(
        input,
        &[
            "subagent_type",
            "subagentType",
            "TypeName",
            "type_name",
            "agent_type",
            "agentType",
            "agent",
        ],
    )
    .or_else(|| non_empty_str(meta_sub, &["kind", "type", "subagentType"]))
    {
        sa.kind = Some(k.to_string());
    } else if sa.kind.is_none() {
        match lower.as_str() {
            "swarm" => sa.kind = Some("swarm".into()),
            "run_workflow" => sa.kind = Some("workflow".into()),
            "codebase_investigator" => sa.kind = Some("investigator".into()),
            "generalist" => sa.kind = Some("generalist".into()),
            _ => {
                if let Some(r) = non_empty_str(input, &["Role", "role"]) {
                    sa.kind = Some(r.to_string());
                }
            }
        }
    }
    if let Some(d) = non_empty_str(
        input,
        &[
            "description",
            "Description",
            "Role",
            "role",
            "summary",
            "title",
            "name",
        ],
    )
    .or_else(|| non_empty_str(meta_sub, &["description", "title"]))
    {
        sa.description = Some(d.to_string());
    }
    if let Some(p) = non_empty_str(
        input,
        &[
            "prompt",
            "Prompt",
            "brief",
            "task",
            "objective",
            "instructions",
            "query",
        ],
    )
    .or_else(|| non_empty_str(meta_sub, &["prompt"]))
    {
        if sa.description.is_none() {
            sa.description = Some(short_line(p, 80));
        }
        sa.prompt = Some(p.to_string());
    }
    if let Some(model) = non_empty_str(input, &["model", "Model"])
        .or_else(|| non_empty_str(meta_sub, &["model"]))
        .filter(|m| {
            !matches!(
                m.to_ascii_lowercase().as_str(),
                "inherit" | "default" | "same" | "auto"
            )
        })
    {
        sa.model = Some(model.to_string());
    }
    if let Some(effort) = non_empty_str(
        input,
        &[
            "effort",
            "Effort",
            "reasoning_effort",
            "reasoningEffort",
            "thinking_level",
            "thinkingLevel",
        ],
    )
    .or_else(|| non_empty_str(meta_sub, &["effort", "reasoningEffort"]))
    .filter(|e| {
        !matches!(
            e.to_ascii_lowercase().as_str(),
            "inherit" | "default" | "auto"
        )
    }) {
        sa.effort = Some(effort.to_string());
    }
    // Background launch flag across conventions (Claude `run_in_background`, ACP `background`/`async`,
    // and tools that always launch asynchronously like Antigravity `invoke_subagent` and `swarm add`).
    if input["run_in_background"].as_bool() == Some(true)
        || input["background"].as_bool() == Some(true)
        || input["async"].as_bool() == Some(true)
        || meta_sub["background"].as_bool() == Some(true)
        || matches!(lower.as_str(), "invoke_subagent" | "swarm")
    {
        sa.background = true;
    }
    *tool_kind = ToolKind::Think;
}

fn apply_tool_fields(b: &mut ItemBody, u: &Value) {
    let ItemBody::ToolCall {
        title,
        tool_kind,
        status,
        locations,
        diffs,
        output,
        command,
        images,
        subagent,
        parent_tool_call_id,
        ..
    } = b
    else {
        return;
    };
    if let Some(content) = u["content"].as_array() {
        collect_images(content, images);
    }
    if let Some(parent) = extract_parent_tool_call_id(u) {
        *parent_tool_call_id = Some(parent.to_string());
    }
    let tool_name = extract_tool_name(u);
    let meta_sub = &u["_meta"]["subagent"];
    if tool_name.is_some_and(|n| is_subagent_tool(n, &u["rawInput"])) || meta_sub.is_object() {
        apply_subagent_fields(
            tool_name.unwrap_or("subagent"),
            &u["rawInput"],
            meta_sub,
            subagent,
            tool_kind,
        );
    }
    if let Some(t) = u["title"].as_str().filter(|t| !t.trim().is_empty()) {
        *title = t.to_string();
    }
    if let Some(k) = u["kind"].as_str().filter(|k| !k.is_empty()) {
        *tool_kind = ToolKind::parse(k);
    }
    if let Some(s) = u["status"].as_str() {
        *status = ToolStatus::parse(s);
    }
    if let Some(locs) = u["locations"].as_array() {
        for l in locs {
            if let Some(p) = l["path"].as_str() {
                if !locations.iter().any(|x| x == p) {
                    locations.push(p.to_string());
                }
            }
        }
    }
    if let Some(cmd) = raw_command(&u["rawInput"]).filter(|c| !c.trim().is_empty()) {
        *command = Some(cmd);
    }
    // No title given (yet): say what the call does from its input.
    if title.trim().is_empty() || title == crate::session::TOOL_PLACEHOLDER {
        if let Some(t) = title_from_input(command.as_deref(), &u["rawInput"], tool_name) {
            *title = t;
        }
    }
    if *tool_kind == ToolKind::Other && command.is_some() {
        *tool_kind = ToolKind::Execute;
    }
    if let Some(content) = u["content"].as_array() {
        collect_diffs(&u["content"], diffs);
        let text: Vec<String> = content
            .iter()
            .filter_map(|c| match c["type"].as_str() {
                Some("content") => content_text(&c["content"]),
                Some("text") => content_text(c),
                _ => None,
            })
            .collect();
        if !text.is_empty() {
            *output = text.join("\n");
        }
    }
    if output.is_empty() {
        match &u["rawOutput"] {
            Value::String(s) => *output = s.clone(),
            Value::Null => {}
            Value::Object(o) => {
                if let Some(s) = o
                    .get("output")
                    .or_else(|| o.get("stdout"))
                    .and_then(Value::as_str)
                {
                    *output = s.to_string();
                } else if subagent.is_some()
                    && (o.contains_key("conversationId")
                        || o.contains_key("agentId")
                        || o.contains_key("taskId")
                        || o.contains_key("task_id"))
                {
                    *output = Value::Object(o.clone()).to_string();
                }
            }
            _ => {}
        }
    }
    if subagent.is_none()
        && (tool_name.is_some_and(|n| n.eq_ignore_ascii_case("Workflow")) || title == "Workflow")
    {
        adopt_workflow(output, subagent, tool_kind);
    }
    // A launch the adapter reports as asynchronous runs in the background even when the request
    // did not say so (see `ItemBody::adopt_async_launch`).
    if let Some(sa) = subagent {
        if !sa.control && sa.workflow.is_none() && crate::model::is_async_launch_output(output) {
            sa.background = true;
        }
    }
}

/// Claude Code's Workflow tool returns at launch with where the run keeps its
/// transcripts: shown as a background sub-agent group. Output that isn't a launch
/// leaves the call a plain tool call.
fn adopt_workflow(output: &str, subagent: &mut Option<SubAgent>, tool_kind: &mut ToolKind) {
    if let Some((launch, summary)) = crate::workflow::parse_launch(output) {
        *subagent = Some(SubAgent {
            kind: Some("workflow".into()),
            description: summary,
            background: true,
            workflow: Some(Box::new(launch)),
            ..SubAgent::default()
        });
        *tool_kind = ToolKind::Think;
    }
}

/// A picture in the agent's reply: shown as an image. One that is only a link is
/// kept as a markdown link instead (Kvistcode never fetches remote images itself).
fn message_image(ctx: &AgentCtx, c: &Value) {
    let mime = c["mimeType"].as_str().unwrap_or("");
    match c["data"].as_str().filter(|d| !d.is_empty()) {
        Some(data)
            if mime.starts_with("image/") && data.len() <= crate::files::MAX_IMAGE_BASE64 =>
        {
            ctx.add_message_image(Attachment {
                name: "image".into(),
                mime_type: mime.to_string(),
                data: data.to_string(),
                path: None,
            });
        }
        Some(_) => ctx.notice(
            NoticeLevel::Warn,
            "The agent sent a picture that is too large or not an image, so Kvistcode didn't show it.",
        ),
        None => {
            if let Some(uri) = c["uri"].as_str().filter(|u| !u.is_empty()) {
                ctx.append_text(
                    StreamKind::Message,
                    None,
                    &format!("\n\n![image]({uri})\n\n"),
                );
            }
        }
    }
}

/// Image blocks in tool output (e.g. a screenshot tool) become viewable images.
fn collect_images(content: &[Value], images: &mut Vec<Attachment>) {
    for c in content.iter().filter(|c| c["type"] == "content") {
        let block = &c["content"];
        if block["type"] != "image" {
            continue;
        }
        let (Some(data), Some(mime)) = (block["data"].as_str(), block["mimeType"].as_str()) else {
            continue;
        };
        if !mime.starts_with("image/")
            || data.len() > crate::files::MAX_IMAGE_BASE64
            || images.len() >= crate::files::MAX_IMAGES_PER_ITEM
            || images.iter().any(|i| i.data == data)
        {
            continue;
        }
        images.push(Attachment {
            name: format!("image-{}", images.len() + 1),
            mime_type: mime.to_string(),
            data: data.to_string(),
            path: None,
        });
    }
}

fn parse_plan_entry(e: &Value) -> PlanEntry {
    PlanEntry {
        content: e["content"].as_str().unwrap_or("").to_string(),
        status: match e["status"].as_str() {
            Some("in_progress") => PlanStatus::InProgress,
            Some("completed") => PlanStatus::Completed,
            _ => PlanStatus::Pending,
        },
        priority: match e["priority"].as_str() {
            Some("high") => Some(PlanPriority::High),
            Some("medium") => Some(PlanPriority::Medium),
            Some("low") => Some(PlanPriority::Low),
            _ => None,
        },
    }
}

fn parse_config_option(o: &Value) -> Option<ConfigOption> {
    if o["type"].as_str().is_some_and(|t| t != "select") {
        return None;
    }
    let mut choices = Vec::new();
    fn walk(list: &Value, out: &mut Vec<ConfigOptionChoice>) {
        if let Some(a) = list.as_array() {
            for c in a {
                if c["options"].is_array() {
                    walk(&c["options"], out);
                } else if let Some(v) = c["value"].as_str() {
                    out.push(ConfigOptionChoice {
                        value: v.to_string(),
                        name: c["name"].as_str().unwrap_or(v).to_string(),
                        description: c["description"].as_str().map(str::to_string),
                    });
                }
            }
        }
    }
    walk(&o["options"], &mut choices);
    Some(ConfigOption {
        id: o["id"].as_str()?.to_string(),
        name: o["name"].as_str().unwrap_or("Option").to_string(),
        category: o["category"].as_str().map(str::to_string),
        current_value: o["currentValue"].as_str().unwrap_or("").to_string(),
        options: choices,
    })
}

/// Applies token/context/rate-limit metadata carried in `params._meta` of `session/update`
/// notifications (e.g. Grok's `_meta.totalTokens` / `_meta.usage.inputTokens`).
fn apply_meta_usage(ctx: &AgentCtx, meta: &Value) {
    if !meta.is_object() {
        return;
    }
    if let Some(total) = meta["totalTokens"]
        .as_i64()
        .or_else(|| meta["usage"]["totalTokens"].as_i64())
    {
        ctx.set_tokens(total);
    }
    let used = meta["usage"]["inputTokens"]
        .as_i64()
        .or_else(|| meta["contextUsed"].as_i64());
    let size = meta["contextWindow"]
        .as_i64()
        .or_else(|| meta["contextSize"].as_i64());
    let cost = meta["costUsd"].as_f64();
    if used.is_some() || size.is_some() || cost.is_some() {
        ctx.usage(used, size, cost);
    }
    if let Some(rate) = parse_rate_limit_from_meta(meta) {
        ctx.account_usage(rate);
    }
}

/// Extracts account rate-limit / quota windows from an ACP update or prompt reply across
/// providers (Claude `_meta["_claude/rateLimit"]`, Codex/generic `rateLimits`, Antigravity `quota`).
fn parse_acp_rate_limit(u: &Value, params_meta: &Value) -> Option<AccountUsage> {
    parse_rate_limit_from_meta(&u["_meta"])
        .or_else(|| parse_rate_limit_from_meta(params_meta))
        .or_else(|| parse_generic_rate_limit(u))
}

fn parse_rate_limit_from_meta(meta: &Value) -> Option<AccountUsage> {
    if !meta.is_object() {
        return None;
    }
    if let Some(u) = parse_claude_rate_limit(&meta["_claude/rateLimit"]) {
        return Some(u);
    }
    for key in [
        "rateLimit",
        "rateLimits",
        "rate_limits",
        "usageLimits",
        "quota",
    ] {
        if let Some(u) = parse_generic_rate_limit(&meta[key]) {
            return Some(u);
        }
    }
    // Provider-scoped envelopes (e.g. `_meta.antigravity.quota`, `_meta.grok.rateLimits`).
    meta.as_object()?
        .values()
        .filter(|v| v.is_object())
        .find_map(parse_generic_rate_limit)
}

fn parse_generic_rate_limit(v: &Value) -> Option<AccountUsage> {
    if !v.is_object() {
        return None;
    }
    if let Some(u) = parse_claude_rate_limit(v) {
        return Some(u);
    }
    if let Some(u) = crate::codex::parse_codex_rate_limits(v) {
        return Some(u);
    }
    if let Some(u) = crate::gemini::parse_quota_value(v) {
        return Some(u);
    }
    for key in ["rateLimit", "rateLimits", "quota"] {
        if v[key].is_object() {
            if let Some(u) = parse_generic_rate_limit(&v[key]) {
                return Some(u);
            }
        }
    }
    None
}

/// Converts Claude Code's `rate_limit_info` (forwarded by the ACP adapter in a
/// `usage_update`'s `_meta["_claude/rateLimit"]`) into an account usage snapshot.
/// Utilization is a 0-1 fraction and `resetsAt` is unix seconds.
fn parse_claude_rate_limit(info: &Value) -> Option<AccountUsage> {
    fn window(w: &Value, mins: i64) -> Option<UsageWindow> {
        let util = w["utilization"].as_f64()?;
        Some(UsageWindow {
            used_percent: (util * 100.0).clamp(0.0, 100.0),
            window_mins: Some(mins),
            resets_at: w["resetsAt"].as_i64().map(|t| {
                if t < 1_000_000_000_000 {
                    t.saturating_mul(1000)
                } else {
                    t
                }
            }),
        })
    }
    if !info.is_object() {
        return None;
    }
    let windows = &info["unifiedWindows"];
    let mut primary = window(&windows["five_hour"], 300);
    let mut secondary = window(&windows["seven_day"], 10080);
    // Fable's own weekly allowance (Claude calls it the "Fable limit").
    let mut fable = window(&windows["seven_day_overage_included"], 10080);
    if primary.is_none() && secondary.is_none() && fable.is_none() {
        // Older CLIs: only the window that triggered the event.
        match info["rateLimitType"].as_str() {
            Some("five_hour") => primary = window(info, 300),
            Some("seven_day") => secondary = window(info, 10080),
            Some("seven_day_overage_included") => fable = window(info, 10080),
            _ => {}
        }
    }
    if primary.is_none() && secondary.is_none() && fable.is_none() {
        return None;
    }
    Some(AccountUsage {
        primary,
        secondary,
        fable,
        plan: None,
        updated_at: now_ms(),
    })
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    const CAPTURED: &str = r#"{"status":"allowed","resetsAt":1793218200,"rateLimitType":"five_hour","overageStatus":"rejected","overageDisabledReason":"org_level_disabled","isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.01,"resetsAt":1793218200,"status":"allowed"},"seven_day":{"utilization":0.22,"resetsAt":1793746800,"status":"allowed"}}}"#;

    #[test]
    fn parses_unified_windows() {
        let v: Value = serde_json::from_str(CAPTURED).unwrap();
        let u = parse_claude_rate_limit(&v).unwrap();
        let p = u.primary.unwrap();
        assert!((p.used_percent - 1.0).abs() < 1e-6);
        assert_eq!(p.window_mins, Some(300));
        assert_eq!(p.resets_at, Some(1793218200000));
        let s = u.secondary.unwrap();
        assert!((s.used_percent - 22.0).abs() < 1e-6);
        assert_eq!(s.window_mins, Some(10080));
        assert_eq!(s.resets_at, Some(1793746800000));
        assert!(u.plan.is_none());
        assert!(u.fable.is_none());
    }

    #[test]
    fn reads_the_fable_weekly_window() {
        let v = json!({"status":"allowed","unifiedWindows":{
            "five_hour":{"utilization":0.1,"resetsAt":1793218200},
            "seven_day":{"utilization":0.25,"resetsAt":1793746800},
            "seven_day_overage_included":{"utilization":0.4,"resetsAt":1793746800,"status":"allowed"}}});
        let f = parse_claude_rate_limit(&v).unwrap().fable.unwrap();
        assert!((f.used_percent - 40.0).abs() < 1e-6);
        assert_eq!(f.window_mins, Some(10080));
        assert_eq!(f.resets_at, Some(1793746800000));

        let only = json!({"rateLimitType":"seven_day_overage_included","utilization":0.9,"resetsAt":1793746800});
        let u = parse_claude_rate_limit(&only).unwrap();
        assert!(u.primary.is_none() && u.secondary.is_none());
        assert!((u.fable.unwrap().used_percent - 90.0).abs() < 1e-6);
    }

    #[test]
    fn falls_back_to_top_level_window() {
        let v = json!({"rateLimitType":"seven_day","utilization":0.5,"resetsAt":1793746800});
        let u = parse_claude_rate_limit(&v).unwrap();
        assert!(u.primary.is_none());
        assert!((u.secondary.unwrap().used_percent - 50.0).abs() < 1e-6);
    }

    #[test]
    fn ignores_missing_or_unusable() {
        assert!(parse_claude_rate_limit(&Value::Null).is_none());
        assert!(
            parse_claude_rate_limit(&json!({"status":"allowed","rateLimitType":"five_hour"}))
                .is_none()
        );
    }

    #[test]
    fn a_wild_reset_time_does_not_overflow() {
        let v = json!({"unifiedWindows": {"five_hour": {
            "utilization": 0.5, "resetsAt": i64::MIN
        }}});
        let u = parse_claude_rate_limit(&v).unwrap();
        assert_eq!(u.primary.unwrap().resets_at, Some(i64::MIN));
    }
}

#[cfg(test)]
mod subagent_tests {
    use super::*;

    fn blank_tool() -> ItemBody {
        ItemBody::ToolCall {
            tool_call_id: "toolu_1".into(),
            title: String::new(),
            tool_kind: ToolKind::Other,
            status: ToolStatus::Pending,
            locations: Vec::new(),
            diffs: Vec::new(),
            output: String::new(),
            command: None,
            images: Vec::new(),
            subagent: None,
            parent_tool_call_id: None,
        }
    }

    fn sub(b: &ItemBody) -> Option<&SubAgent> {
        match b {
            ItemBody::ToolCall { subagent, .. } => subagent.as_ref(),
            _ => None,
        }
    }

    #[test]
    fn sent_files_become_a_reply_with_their_pictures() {
        let text = sent_files_text(&json!({
            "files": ["/tmp/flow_title.png", " build/shots/a b.JPG ", "/tmp/report.pdf", ""],
            "caption": " Progress so far. ",
            "display": "attach"
        }))
        .unwrap();
        assert_eq!(
            text,
            "Progress so far.\n\n![flow_title.png](/tmp/flow_title.png)\n\n![a b.JPG](build/shots/a%20b.JPG)\n\n`/tmp/report.pdf`"
        );
        // No caption: just the pictures. No files: nothing to show.
        assert_eq!(
            sent_files_text(&json!({"files": ["/tmp/x.webp"]})).as_deref(),
            Some("![x.webp](/tmp/x.webp)")
        );
        assert_eq!(sent_files_text(&json!({"files": []})), None);
        assert_eq!(sent_files_text(&json!({"caption": "hi"})), None);
        assert_eq!(sent_files_text(&Value::Null), None);
    }

    #[test]
    fn background_launch_is_flagged_and_stays_flagged_after_completion() {
        let mut b = blank_tool();
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call", "toolCallId": "toolu_1", "title": "Agent",
                "status": "in_progress", "kind": "think",
                "rawInput": {"description": "Scan repo", "subagent_type": "Explore",
                              "prompt": "look around", "run_in_background": true},
                "_meta": {"claudeCode": {"toolName": "Agent"}}
            }),
        );
        let s = sub(&b).unwrap();
        assert!(s.background);
        assert_eq!(s.kind.as_deref(), Some("Explore"));
        // The completion carries no rawInput (as the adapter sends it): flag survives.
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text",
                    "text": "Async agent launched successfully."}}],
                "_meta": {"claudeCode": {"toolName": "Agent"}}
            }),
        );
        let s = sub(&b).unwrap();
        assert!(s.background);
        assert!(matches!(
            &b,
            ItemBody::ToolCall {
                status: ToolStatus::Completed,
                ..
            }
        ));
    }

    #[test]
    fn a_launch_reported_as_async_is_background_without_the_request_flag() {
        let mut b = blank_tool();
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call", "toolCallId": "toolu_9", "title": "Agent",
                "status": "in_progress", "kind": "think",
                "rawInput": {"description": "Finish card", "subagent_type": "godot-engineer", "prompt": "go"},
                "_meta": {"claudeCode": {"toolName": "Agent"}}
            }),
        );
        assert!(!sub(&b).unwrap().background);
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "toolu_9", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text",
                    "text": "Async agent launched successfully. (internal metadata)"}}],
                "_meta": {"claudeCode": {"toolName": "Agent"}}
            }),
        );
        assert!(sub(&b).unwrap().background);
        // Rows saved before this was read from the result are fixed when loaded.
        if let ItemBody::ToolCall {
            subagent: Some(sa), ..
        } = &mut b
        {
            sa.background = false;
        }
        b.adopt_async_launch();
        assert!(sub(&b).unwrap().background);
    }

    const WF_OUT: &str = "Workflow launched in background. Task ID: w4cpfsvul\nSummary: Five parallel agents\nTranscript dir: /h/projects/p/s/subagents/workflows/wf_d5cc071f-a40\nScript file: /h/x.js";

    #[test]
    fn workflow_launch_becomes_a_background_group() {
        let mut b = blank_tool();
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call", "toolCallId": "toolu_1", "title": "Workflow",
                "status": "in_progress", "_meta": {"claudeCode": {"toolName": "Workflow"}}
            }),
        );
        // Until the launch output arrives it is a plain tool call.
        assert!(sub(&b).is_none());
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": WF_OUT}}],
                "_meta": {"claudeCode": {"toolName": "Workflow"}}
            }),
        );
        let s = sub(&b).unwrap();
        assert!(s.background);
        assert_eq!(s.kind.as_deref(), Some("workflow"));
        assert_eq!(s.description.as_deref(), Some("Five parallel agents"));
        let w = s.workflow.as_ref().unwrap();
        assert_eq!(w.task_id.as_deref(), Some("w4cpfsvul"));
        assert_eq!(w.run_id.as_deref(), Some("wf_d5cc071f-a40"));
        assert!(w.transcript_dir.ends_with("wf_d5cc071f-a40"));
        // Old data (no `workflow`) still loads, and the new field round-trips.
        let old: SubAgent =
            serde_json::from_str(r#"{"kind":"Explore","description":null,"prompt":null}"#).unwrap();
        assert!(old.workflow.is_none());
        let again: SubAgent = serde_json::from_str(&serde_json::to_string(s).unwrap()).unwrap();
        assert_eq!(again.workflow, s.workflow);
    }

    #[test]
    fn workflow_output_that_is_not_a_launch_stays_a_plain_call() {
        let mut b = blank_tool();
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "title": "Workflow",
                "status": "failed",
                "content": [{"type": "content", "content": {"type": "text", "text": "Script error: boom"}}],
                "_meta": {"claudeCode": {"toolName": "Workflow"}}
            }),
        );
        assert!(sub(&b).is_none());
    }

    #[test]
    fn foreground_launch_is_not_background() {
        let mut b = blank_tool();
        apply_tool_fields(
            &mut b,
            &json!({
                "sessionUpdate": "tool_call", "toolCallId": "toolu_1", "status": "in_progress",
                "rawInput": {"description": "x", "subagent_type": "general-purpose", "prompt": "p"},
                "_meta": {"claudeCode": {"toolName": "Task"}}
            }),
        );
        assert!(!sub(&b).unwrap().background);
    }

    #[test]
    fn antigravity_invoke_subagent_and_parent_tool_call_id_are_recognized() {
        let mut parent = blank_tool();
        apply_tool_fields(
            &mut parent,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_sub_1",
                "title": "invoke_subagent",
                "status": "in_progress",
                "rawInput": {
                    "TypeName": "research",
                    "Role": "Codebase Researcher",
                    "Prompt": "Inspect all providers",
                    "Model": "inherit"
                }
            }),
        );
        let sa = sub(&parent).expect("subagent");
        assert_eq!(sa.kind.as_deref(), Some("research"));
        assert_eq!(sa.description.as_deref(), Some("Codebase Researcher"));
        assert_eq!(sa.prompt.as_deref(), Some("Inspect all providers"));
        // "inherit" leaves model unset so the UI shows "inherits <parent model>".
        assert_eq!(sa.model, None);
        // Antigravity's `invoke_subagent` always runs in the background right from launch.
        assert!(sa.background);

        // Completing with prose wrapping a conversationId stub (or empty output) keeps it background.
        apply_tool_fields(
            &mut parent,
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_sub_1",
                "status": "completed",
                "content": [{
                    "type": "text",
                    "text": "Created the following subagent:\n{\"conversationId\": \"conv-abc-123\"}\nThe subagent will send you a message when it has completed its task."
                }]
            }),
        );
        assert!(sub(&parent).unwrap().background);
        assert!(matches!(
            &parent,
            ItemBody::ToolCall { output, .. } if output.contains("conv-abc-123")
        ));

        // A generic subagent tool that returns prose-wrapped conversationId also adopts background.
        let mut generic = blank_tool();
        apply_tool_fields(
            &mut generic,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_gen_1",
                "title": "subagent",
                "status": "completed",
                "rawInput": { "role": "auditor", "prompt": "Check code" },
                "content": [{
                    "type": "text",
                    "text": "Created the following subagent:\n{\n  \"conversationId\": \"conv-xyz\"\n}\nThe subagent will send you a message when it has completed its task."
                }]
            }),
        );
        assert!(sub(&generic).unwrap().background);

        // Child tool calls nest via top-level or `_meta` parentToolCallId.
        let mut child = blank_tool();
        apply_tool_fields(
            &mut child,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_read_1",
                "parentToolCallId": "call_sub_1",
                "title": "Read src/lib.rs",
                "kind": "read",
                "status": "completed"
            }),
        );
        assert!(matches!(
            child,
            ItemBody::ToolCall {
                parent_tool_call_id: Some(ref p),
                ..
            } if p == "call_sub_1"
        ));
    }

    #[test]
    fn grok_subagent_and_swarm_add_are_recognized_without_false_positives() {
        let mut grok_sub = blank_tool();
        apply_tool_fields(
            &mut grok_sub,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "g_1",
                "title": "subagent",
                "status": "in_progress",
                "_meta": { "grok": { "toolName": "spawn_subagent" } },
                "rawInput": { "role": "reviewer", "prompt": "Check diffs", "model": "grok-4.5" }
            }),
        );
        let sa = sub(&grok_sub).expect("grok subagent");
        assert_eq!(sa.kind.as_deref(), Some("reviewer"));
        assert_eq!(sa.model.as_deref(), Some("grok-4.5"));

        // Swarm `add` launches a worker; `status` does not.
        let mut swarm_add = blank_tool();
        apply_tool_fields(
            &mut swarm_add,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sw_1",
                "title": "swarm",
                "status": "in_progress",
                "rawInput": { "action": "add", "name": "worker-1", "brief": "Audit tests" }
            }),
        );
        assert_eq!(sub(&swarm_add).unwrap().kind.as_deref(), Some("swarm"));

        let mut swarm_status = blank_tool();
        apply_tool_fields(
            &mut swarm_status,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "sw_2",
                "title": "swarm",
                "status": "completed",
                "rawInput": { "action": "status" }
            }),
        );
        assert!(sub(&swarm_status).is_none());

        // TaskCreate / manage_subagents are not subagent launches.
        let mut manage = blank_tool();
        apply_tool_fields(
            &mut manage,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "m_1",
                "title": "manage_subagents",
                "status": "completed",
                "rawInput": { "Action": "kill", "ConversationIds": ["conv-abc-123"] }
            }),
        );
        assert!(sub(&manage).is_none());
    }

    #[test]
    fn acp_rate_limit_parses_gemini_quota_and_generic_rate_limits() {
        let gemini = json!({
            "_meta": {
                "antigravity": {
                    "quota": {
                        "groups": [{
                            "groupId": "gemini-models",
                            "buckets": [
                                {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.6, "resetTime": "2026-11-23T15:00:00Z"}
                            ]
                        }]
                    }
                }
            }
        });
        let u = parse_acp_rate_limit(&gemini, &Value::Null).expect("gemini quota");
        assert!((u.primary.unwrap().used_percent - 40.0).abs() < 1e-6);

        let generic = json!({
            "rateLimits": {
                "primary": {"usedPercent": 33, "windowDurationMins": 300, "resetsAt": 1793218200},
                "planType": "supergrok"
            }
        });
        let u2 = parse_acp_rate_limit(&Value::Null, &generic).expect("generic limits");
        assert!((u2.primary.unwrap().used_percent - 33.0).abs() < 1e-6);
        assert_eq!(u2.plan.as_deref(), Some("supergrok"));
    }
}

#[cfg(test)]
mod session_meta_tests {
    use super::*;

    #[test]
    fn session_meta_is_attached_only_when_there_is_one() {
        let base = json!({ "cwd": "/p", "mcpServers": [] });
        assert_eq!(with_meta(base.clone(), &None), base);
        let meta = json!({ "claudeCode": { "options": { "settings": { "skillOverrides": { "pdf": "off" } } } } });
        let with = with_meta(base.clone(), &Some(meta.clone()));
        assert_eq!(with["_meta"], meta);
        assert_eq!(with["cwd"], "/p");
    }

    #[test]
    fn a_worktree_offers_its_repository_git_folder() {
        let root = std::env::temp_dir().join(format!("kv-wtgit-{}", uuid::Uuid::new_v4().simple()));
        let repo_git = root.join("repo/.git");
        let wt_meta = repo_git.join("worktrees/wt");
        let wt = root.join("wt");
        std::fs::create_dir_all(&wt_meta).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt_meta.join("commondir"), "../..\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_meta.display())).unwrap();
        assert_eq!(
            worktree_git_dirs(&wt),
            vec![repo_git.canonicalize().unwrap()]
        );
        // An ordinary checkout (a .git folder) and a folder without git need nothing more.
        assert!(worktree_git_dirs(&root.join("repo")).is_empty());
        assert!(worktree_git_dirs(&root).is_empty());
        // A gitdir inside the workspace itself isn't "outside".
        let inner = root.join("inner");
        std::fs::create_dir_all(inner.join("meta")).unwrap();
        std::fs::write(inner.join(".git"), "gitdir: meta\n").unwrap();
        assert!(worktree_git_dirs(&inner).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
mod mcp_tests {
    use super::*;

    fn server(name: &str, transport: McpTransport, enabled: bool) -> McpServer {
        McpServer {
            id: name.into(),
            name: name.into(),
            enabled,
            transport,
            command: if transport == McpTransport::Stdio {
                "npx".into()
            } else {
                String::new()
            },
            args: Vec::new(),
            env: Vec::new(),
            url: if transport == McpTransport::Http {
                "https://mcp.example.com/mcp".into()
            } else {
                String::new()
            },
            headers: Vec::new(),
            project_path: String::new(),
        }
    }

    /// An agent without HTTP support gets only the local servers, and the user is told
    /// which remote ones it went without (never the turned-off ones).
    #[test]
    fn remote_servers_an_agent_cannot_use_are_named() {
        let servers = vec![
            server("files", McpTransport::Stdio, true),
            server("linear", McpTransport::Http, true),
            server("off", McpTransport::Http, false),
            server(" kvistcode ", McpTransport::Http, true),
        ];
        let without = json!({ "mcpCapabilities": { "http": false } });
        let sent = mcp_json(&servers, &without);
        let names: Vec<&str> = sent
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["files"]);
        assert_eq!(
            http_servers_left_out(&servers, &without),
            vec!["linear", "kvistcode"]
        );
        assert_eq!(
            http_servers_left_out(&servers, &json!({})),
            vec!["linear", "kvistcode"],
            "no capabilities means no HTTP"
        );

        let with = json!({ "mcpCapabilities": { "http": true } });
        assert_eq!(mcp_json(&servers, &with).as_array().unwrap().len(), 3);
        assert!(http_servers_left_out(&servers, &with).is_empty());
    }
}
