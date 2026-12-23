//! Driver for OpenAI Codex's native `codex app-server` JSON-RPC protocol (v2 threads).
//! Schema: `codex app-server generate-json-schema --out <dir>`.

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

/// What kind of server request a pending approval answers (they differ in the
/// response shape).
#[derive(Clone)]
enum PermKind {
    /// `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`.
    Decision,
    /// `item/permissions/requestApproval`: grant (a subset of) what was asked.
    Permissions(Value),
    /// Legacy `execCommandApproval` / `applyPatchApproval` (`ReviewDecision`).
    Legacy,
    /// `mcpServer/elicitation/request` with `_meta.codex_approval_kind = "mcp_tool_call"`.
    McpElicitation,
}

impl PermKind {
    /// The JSON-RPC result for the option the user picked (ids as in `options`).
    fn response(&self, option_id: &str) -> Value {
        match self {
            PermKind::Decision => json!({ "decision": option_id }),
            PermKind::Permissions(requested) => match option_id {
                "accept" => json!({ "permissions": requested, "scope": "turn" }),
                "acceptForSession" => json!({ "permissions": requested, "scope": "session" }),
                _ => json!({ "permissions": {} }),
            },
            PermKind::Legacy => match option_id {
                "accept" => json!({ "decision": "approved" }),
                "acceptForSession" => json!({ "decision": "approved_for_session" }),
                "decline" => {
                    json!({ "decision": { "denied": { "rejection": "The user declined this request." } } })
                }
                _ => json!({ "decision": "abort" }),
            },
            PermKind::McpElicitation => match option_id {
                "accept" => json!({ "action": "accept", "content": {} }),
                "acceptForSession" => json!({
                    "action": "accept",
                    "content": {},
                    "_meta": { "persist": "session" },
                }),
                "acceptAlways" => json!({
                    "action": "accept",
                    "content": {},
                    "_meta": { "persist": "always" },
                }),
                "decline" => json!({ "action": "decline", "content": null }),
                _ => json!({ "action": "cancel", "content": null }),
            },
        }
    }
}

/// How the event loop should answer a server request.
/// A question Codex is waiting on, and how its answer goes back.
enum CodexQuestion {
    /// `item/tool/requestUserInput`: answered per question id.
    UserInput(Vec<QuestionField>),
    /// `mcpServer/elicitation/request`: answered like an MCP form (its schema).
    Form(Value),
}

impl CodexQuestion {
    /// Codex's reply: the answers, or `None` for skipped (or `cancel`led).
    fn reply(&self, answers: Option<&serde_json::Map<String, Value>>, cancel: bool) -> Value {
        match (self, answers) {
            (CodexQuestion::UserInput(fields), Some(a)) => {
                crate::questions::codex_answers(fields, a)
            }
            (CodexQuestion::UserInput(_), None) => json!({ "answers": {} }),
            (CodexQuestion::Form(schema), Some(a)) => json!({
                "action": "accept",
                "content": crate::questions::content_for_schema(schema, a),
            }),
            (CodexQuestion::Form(_), None) => {
                json!({ "action": if cancel { "cancel" } else { "decline" }, "content": null })
            }
        }
    }
}

enum RequestReply {
    /// Shown to the user; answered later.
    Deferred,
    /// Answered right away with this result.
    Now(Value),
    Unsupported,
}

/// A model's reasoning efforts, from model/list.
struct ModelEfforts {
    supported: Vec<ConfigOptionChoice>,
    default: Option<String>,
}

/// The efforts a model/list entry names (`supportedReasoningEfforts` holds plain names or
/// `{ reasoningEffort, description }`), or None when it names none.
fn model_efforts(m: &Value) -> Option<ModelEfforts> {
    let supported: Vec<ConfigOptionChoice> = m["supportedReasoningEfforts"]
        .as_array()?
        .iter()
        .filter_map(|e| {
            let value = e.as_str().or_else(|| e["reasoningEffort"].as_str())?;
            Some(ConfigOptionChoice {
                value: value.to_string(),
                name: capitalize(value),
                description: e["description"]
                    .as_str()
                    .filter(|d| !d.is_empty())
                    .map(str::to_string),
            })
        })
        .collect();
    if supported.is_empty() {
        return None;
    }
    let default = m["defaultReasoningEffort"]
        .as_str()
        .filter(|d| supported.iter().any(|c| c.value == *d))
        .map(str::to_string);
    Some(ModelEfforts { supported, default })
}

#[derive(Default)]
struct TurnState {
    id: Option<String>,
    /// Cancel was requested before Codex told us the turn id.
    cancel_requested: bool,
}

pub struct CodexDriver {
    peer: Arc<Peer>,
    ctx: Arc<AgentCtx>,
    /// Which process of this agent we drive (see `AgentCtx::retire_generation`).
    generation: u64,
    thread_id: String,
    turn: Mutex<TurnState>,
    /// Sub-agent thread id → the collaborator item that started it.
    sub_threads: Mutex<HashMap<String, String>>,
    /// Sub-agent thread id → whether Codex last reported it still working. A
    /// `spawnAgent` call completes as soon as the thread exists, so this is what
    /// tells whether the sub-agent itself has finished.
    sub_running: Mutex<HashMap<String, bool>>,
    /// Last turn Codex reported complete (its `turn/start` reply can arrive later).
    completed_turn: Mutex<Option<String>>,
    perms: Mutex<HashMap<String, (Value, PermKind)>>,
    /// our request id → (JSON-RPC id, kind) of a question Codex asked
    questions: Mutex<HashMap<String, (Value, CodexQuestion)>>,
    /// Items from a sub-agent thread we didn't know yet: thread id → item ids,
    /// re-parented once the collaborator call naming that thread shows up.
    orphans: Mutex<HashMap<String, Vec<String>>>,
    /// The Approvals choice: one of `APPROVAL_CHOICES` (Codex's own policy, or `FULL_ACCESS`).
    approval_policy: Mutex<String>,
    /// The thread runs without Codex's sandbox (`FULL_ACCESS`); a change is sent with the next turn.
    full_sandbox: std::sync::atomic::AtomicBool,
    /// Skill name → path, from `skills/list`; typing `/name` in the composer runs it.
    skills: Mutex<HashMap<String, String>>,
    attachments_dir: std::path::PathBuf,
    model: Mutex<Option<String>>,
    local_models: Option<Vec<LocalModel>>,
    effort: Mutex<Option<String>>,
    /// The models model/list offers (for the Model picker).
    model_choices: Mutex<Vec<ConfigOptionChoice>>,
    /// Model → the reasoning efforts model/list says it takes.
    model_efforts: Mutex<HashMap<String, ModelEfforts>>,
    /// Codex takes `turn/steer` (cleared if this Codex predates it).
    steering: std::sync::atomic::AtomicBool,
    /// Kvistcode's note went in as the thread's developer instructions.
    guided: bool,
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
    /// The Approvals choice to start with ("on-request" = run without asking, "untrusted" =
    /// ask first, `FULL_ACCESS` = no sandbox and never ask).
    pub approval_policy: &'a str,
    /// Where image attachments are written for Codex to read.
    pub attachments_dir: &'a Path,
    pub version: &'a str,
    pub mcp_servers: &'a [McpServer],
    /// Kvistcode's note to the agent (see `guidance`), given as developer instructions.
    pub guidance: &'a str,
    /// For local-model agents: the models the server offers (replaces the OpenAI
    /// model list in the model picker).
    pub local_models: Option<&'a [LocalModel]>,
    /// Optional Bubblewrap / Docker sandbox wrapping this agent process.
    pub sandbox: Option<&'a crate::sandbox::LaunchSandbox>,
    /// The agent's own temp folder (`agent_tmp`), None inside a sandbox.
    pub temp_dir: Option<&'a Path>,
}

/// Kvistcode's "Full access" Approvals choice: Codex's own `--yolo` (approval policy `never`
/// and no sandbox), so commands get the network and the whole user account.
pub const FULL_ACCESS: &str = "full-access";

/// What Codex is sent for an Approvals choice.
fn wire_policy(choice: &str) -> &str {
    if choice == FULL_ACCESS {
        "never"
    } else {
        choice
    }
}

/// The thread sandbox for an Approvals choice.
fn thread_sandbox(choice: &str) -> &'static str {
    if choice == FULL_ACCESS {
        "danger-full-access"
    } else {
        "workspace-write"
    }
}

const APPROVAL_CHOICES: [(&str, &str, &str); 4] = [
    (
        "on-request",
        "Run without asking",
        "Changes files and runs commands on its own in the project folder; Kvistcode approves anything that needs more",
    ),
    (
        "untrusted",
        "Ask first",
        "Asks before anything except simple read-only commands",
    ),
    (
        "never",
        "Sandbox only",
        "Never asks; anything that needs more than the project folder just fails",
    ),
    (
        FULL_ACCESS,
        "Full access",
        "No sandbox and never asks: commands can use the network and anything your user account can reach",
    ),
];

impl CodexDriver {
    pub async fn start(
        ctx: Arc<AgentCtx>,
        opts: StartOptions<'_>,
    ) -> anyhow::Result<Arc<CodexDriver>> {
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
                    Err(auth_hint(peer.with_stderr(e, 0)))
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
    ) -> anyhow::Result<Arc<CodexDriver>> {
        peer.request_timeout(
            "initialize",
            json!({ "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": opts.version } }),
            Some(Duration::from_secs(60)),
        )
        .await?;
        peer.notify("initialized", json!({})).await?;

        let cwd = opts.cwd.to_string_lossy().into_owned();
        let mut thread: Option<Value> = None;
        if let Some(prev) = opts.resume {
            match peer
                .request_timeout(
                    "thread/resume",
                    // Same sandbox and approval policy as a fresh thread: a resumed
                    // thread must not fall back to a looser value from config.toml.
                    json!({
                        "threadId": prev,
                        "cwd": cwd,
                        "excludeTurns": true,
                        "approvalPolicy": wire_policy(opts.approval_policy),
                        "sandbox": thread_sandbox(opts.approval_policy),
                        "config": codex_config(opts.mcp_servers)
                    }),
                    Some(Duration::from_secs(120)),
                )
                .await
            {
                Ok(v) => thread = Some(v),
                Err(e) => {
                    tracing::info!("thread/resume failed: {e:#}");
                    ctx.notice(
                        NoticeLevel::Warn,
                        "Couldn't reattach to the previous Codex thread, so Kvistcode started a fresh one and will brief the agent with the conversation so far.",
                    );
                }
            }
        }
        let guided = thread.is_none();
        let resp = match thread {
            Some(v) => v,
            None => {
                peer.request_timeout(
                    "thread/start",
                    json!({
                        "cwd": cwd,
                        "approvalPolicy": wire_policy(opts.approval_policy),
                        "sandbox": thread_sandbox(opts.approval_policy),
                        "serviceName": "kvistcode",
                        "developerInstructions": opts.guidance,
                        "config": codex_config(opts.mcp_servers)
                    }),
                    Some(Duration::from_secs(60)),
                )
                .await?
            }
        };
        let thread_id = resp["thread"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Codex returned no thread id"))?
            .to_string();

        let driver = Arc::new(CodexDriver {
            peer: peer.clone(),
            ctx: ctx.clone(),
            generation,
            thread_id,
            turn: Mutex::default(),
            sub_threads: Mutex::default(),
            sub_running: Mutex::default(),
            completed_turn: Mutex::new(None),
            perms: Mutex::default(),
            questions: Mutex::default(),
            orphans: Mutex::default(),
            approval_policy: Mutex::new(if opts.approval_policy == FULL_ACCESS {
                FULL_ACCESS.to_string()
            } else {
                resp["approvalPolicy"]
                    .as_str()
                    .unwrap_or(opts.approval_policy)
                    .to_string()
            }),
            full_sandbox: std::sync::atomic::AtomicBool::new(opts.approval_policy == FULL_ACCESS),
            skills: Mutex::default(),
            attachments_dir: opts.attachments_dir.to_path_buf(),
            model: Mutex::new(resp["model"].as_str().map(str::to_string)),
            local_models: opts.local_models.map(<[LocalModel]>::to_vec),
            effort: Mutex::new(resp["reasoningEffort"].as_str().map(str::to_string)),
            model_choices: Mutex::default(),
            model_efforts: Mutex::default(),
            steering: std::sync::atomic::AtomicBool::new(true),
            guided,
            sandbox_active,
        });
        tokio::spawn(event_loop(
            Arc::downgrade(&driver),
            peer.clone(),
            ctx.clone(),
            rx,
            generation,
        ));
        driver.publish_config().await;
        driver.publish_commands(opts.cwd.to_path_buf());
        ctx.set_steerable(true);
        // Fetch current account rate-limit windows right away (best effort, non-blocking) so
        // Codex accounts show their limits as soon as an agent starts.
        if opts.local_models.is_none() {
            let d = driver.clone();
            tokio::spawn(async move {
                if let Ok(v) = d
                    .peer
                    .request_timeout(
                        "account/rateLimits/read",
                        json!({}),
                        Some(Duration::from_secs(10)),
                    )
                    .await
                {
                    if let Some(usage) = parse_codex_rate_limits(&v) {
                        d.ctx.account_usage(usage);
                    }
                }
            });
        }
        Ok(driver)
    }

    pub fn session_id(&self) -> String {
        self.thread_id.clone()
    }

    /// Whether Kvistcode's note went in as this thread's developer instructions.
    pub fn guided(&self) -> bool {
        self.guided
    }

    pub fn sandbox_active(&self) -> Option<crate::sandbox::ActiveSandbox> {
        self.sandbox_active.clone()
    }

    async fn publish_config(&self) {
        let models = if self.local_models.is_some() {
            Vec::new()
        } else {
            self.peer
                .request_timeout("model/list", json!({}), Some(Duration::from_secs(20)))
                .await
                .ok()
                .and_then(|v| v["data"].as_array().cloned())
                .unwrap_or_default()
        };
        let mut choices: Vec<ConfigOptionChoice> = models
            .iter()
            .filter(|m| !m["hidden"].as_bool().unwrap_or(false))
            .filter_map(|m| {
                let value = m["model"].as_str().or_else(|| m["id"].as_str())?;
                Some(ConfigOptionChoice {
                    value: value.to_string(),
                    name: m["displayName"].as_str().unwrap_or(value).to_string(),
                    description: m["description"].as_str().map(str::to_string),
                })
            })
            .collect();
        if let Some(local) = &self.local_models {
            choices = local
                .iter()
                .map(|m| ConfigOptionChoice {
                    value: m.id.clone(),
                    name: m.id.clone(),
                    description: local_model_blurb(m),
                })
                .collect();
        }
        *self.model_choices.lock() = choices;
        *self.model_efforts.lock() = models
            .iter()
            .filter_map(|m| {
                let id = m["model"].as_str().or_else(|| m["id"].as_str())?;
                Some((id.to_string(), model_efforts(m)?))
            })
            .collect();
        // A remembered effort the model doesn't take is never sent.
        self.drop_unsupported_effort();
        self.publish_options();
    }

    /// Forgets the chosen effort when the current model doesn't support it (the model's own
    /// default applies then).
    fn drop_unsupported_effort(&self) {
        let model = self.model.lock().clone().unwrap_or_default();
        let efforts = self.model_efforts.lock();
        let Some(known) = efforts.get(&model) else {
            return;
        };
        let mut effort = self.effort.lock();
        if effort
            .as_ref()
            .is_some_and(|e| !known.supported.iter().any(|c| c.value == *e))
        {
            *effort = None;
        }
    }

    /// Shows the Model, Reasoning and Approvals pickers for the current choices.
    fn publish_options(&self) {
        let mut options = Vec::new();
        let current_model = self.model.lock().clone().unwrap_or_default();
        let mut choices = self.model_choices.lock().clone();
        if !current_model.is_empty() && !choices.iter().any(|c| c.value == current_model) {
            choices.insert(
                0,
                ConfigOptionChoice {
                    value: current_model.clone(),
                    name: current_model.clone(),
                    description: None,
                },
            );
        }
        if !choices.is_empty() {
            options.push(ConfigOption {
                id: "model".into(),
                name: "Model".into(),
                category: Some("model".into()),
                current_value: current_model.clone(),
                options: choices,
            });
        }
        let effort = self.effort.lock().clone();
        // The efforts model/list gives for this model; otherwise Codex's usual ones.
        let (efforts, current_effort) = match self.model_efforts.lock().get(&current_model) {
            Some(known) => (
                known.supported.clone(),
                effort.or_else(|| known.default.clone()).unwrap_or_default(),
            ),
            None => (
                ["low", "medium", "high", "xhigh"]
                    .iter()
                    .map(|e| ConfigOptionChoice {
                        value: e.to_string(),
                        name: capitalize(e),
                        description: None,
                    })
                    .collect(),
                effort.unwrap_or_else(|| "medium".into()),
            ),
        };
        options.push(ConfigOption {
            id: "effort".into(),
            name: "Reasoning".into(),
            category: Some("thought_level".into()),
            current_value: current_effort,
            options: efforts,
        });
        options.push(ConfigOption {
            id: "approval".into(),
            name: "Approvals".into(),
            category: Some("mode".into()),
            current_value: self.approval_policy.lock().clone(),
            options: APPROVAL_CHOICES
                .iter()
                .map(|(v, n, d)| ConfigOptionChoice {
                    value: v.to_string(),
                    name: n.to_string(),
                    description: Some(d.to_string()),
                })
                .collect(),
        });
        self.ctx.set_config_options(options);
    }

    /// The slash menu: `/compact` plus the skills Codex lists for this project. Other
    /// Codex commands are terminal-only and have no app-server method.
    fn publish_commands(self: &Arc<Self>, cwd: std::path::PathBuf) {
        let mut commands = vec![SlashCommand {
            name: "compact".into(),
            description: Some("Summarize the conversation to free up context".into()),
            hint: None,
        }];
        self.ctx.set_commands(commands.clone());
        // Skills arrive when Codex answers; an old Codex may never.
        let d = self.clone();
        tokio::spawn(async move {
            let Ok(listed) = d
                .peer
                .request_timeout(
                    "skills/list",
                    json!({ "cwds": [cwd.to_string_lossy()] }),
                    Some(Duration::from_secs(20)),
                )
                .await
            else {
                return;
            };
            let (skill_commands, paths) = skills_from_list(Some(&listed));
            commands.extend(skill_commands);
            *d.skills.lock() = paths;
            d.ctx.set_commands(commands);
        });
    }

    /// Starts a turn. The turn ends with a `turn/completed` notification.
    pub fn prompt(self: &Arc<Self>, prompt: Prompt) {
        let me = self.clone();
        tokio::spawn(async move { me.start_turn(prompt).await });
    }

    /// Runs `prompt`, then any queued prompt that follows a failed `turn/start`
    /// (a successful one continues via `turn/completed`).
    async fn start_turn(self: Arc<Self>, prompt: Prompt) {
        let mut next = Some(prompt);
        while let Some(prompt) = next {
            next = self.start_turn_once(prompt).await;
        }
    }

    async fn start_turn_once(&self, prompt: Prompt) -> Option<Prompt> {
        // Reset before the turn begins: a cancel from here on must stick.
        {
            let mut turn = self.turn.lock();
            turn.id = None;
            turn.cancel_requested = false;
        }
        // Stopped, cancelled or replaced while waiting: never send it.
        if !self.ctx.is_current(self.generation) || !self.ctx.begin_turn(prompt.token) {
            return None;
        }
        self.ctx.checkpoint_before_turn().await;
        // Cancelled while the checkpoint ran: the prompt is never sent.
        if self.ctx.cancel_was_requested() && self.ctx.is_current(self.generation) {
            self.turn.lock().cancel_requested = false;
            return self.ctx.turn_finished_for(
                self.generation,
                prompt.token,
                TurnOutcome::Cancelled,
            );
        }
        // Ended some other way while the checkpoint ran (stopped, or a cancel that was
        // forced through): the prompt is not sent either.
        if !self.ctx.prompt_is_current(prompt.token) {
            return None;
        }
        self.peer.mark_turn();
        let mark = self.peer.stderr_mark();
        let compact = is_compact(&prompt.text);
        // `/compact` sends no text, so a pending briefing waits for the next real turn.
        let preamble = if compact {
            None
        } else {
            self.ctx.take_preamble()
        };
        let skill = if compact {
            None
        } else {
            skill_call(&prompt.text, &self.skills.lock())
        };
        let text = skill.as_ref().map_or(&prompt.text, |s| &s.text);
        let body = match &preamble {
            Some(pre) => format!("{pre}\n\n---\n\n{text}"),
            None => text.clone(),
        };
        let mut input = self.input(body, &prompt.attachments).await;
        if let Some(s) = &skill {
            input.insert(
                1,
                json!({ "type": "skill", "name": s.name, "path": s.path }),
            );
        }
        let choice = self.approval_policy.lock().clone();
        let mut params = json!({
            "threadId": self.thread_id,
            "input": input,
            "approvalPolicy": wire_policy(&choice),
        });
        // Switching into or out of Full access changes the thread's sandbox from this turn on.
        // Only apply on `turn/start` (not `/compact`) and only commit `full_sandbox` after success.
        let full = choice == FULL_ACCESS;
        let sandbox_changed =
            !compact && self.full_sandbox.load(std::sync::atomic::Ordering::SeqCst) != full;
        if sandbox_changed {
            params["sandboxPolicy"] = if full {
                json!({ "type": "dangerFullAccess" })
            } else {
                json!({ "type": "workspaceWrite" })
            };
        }
        if let Some(m) = self.model.lock().clone() {
            params["model"] = json!(m);
        }
        if let Some(e) = self.effort.lock().clone() {
            params["effort"] = json!(e);
        }
        // `/compact` is its own call; Codex then runs it as a turn of its own.
        let started = if compact {
            self.peer
                .request(
                    "thread/compact/start",
                    json!({ "threadId": self.thread_id }),
                )
                .await
        } else {
            self.peer.request("turn/start", params).await
        };
        match started {
            Ok(v) => {
                if sandbox_changed {
                    self.full_sandbox
                        .store(full, std::sync::atomic::Ordering::SeqCst);
                }
                let id = v["turn"]["id"].as_str().map(str::to_string);
                let finished = id.is_some() && *self.completed_turn.lock() == id;
                if !finished {
                    // A reply without an id must not erase the one `turn/started` gave.
                    let should_interrupt = {
                        let mut turn = self.turn.lock();
                        turn.id = known_turn(turn.id.take(), id.as_deref());
                        // Still no id (`/compact` answers without one): `turn/started`
                        // interrupts it instead.
                        turn.id.is_some() && std::mem::take(&mut turn.cancel_requested)
                    };
                    if should_interrupt {
                        let _ = self.interrupt().await;
                    }
                }
            }
            Err(e) => {
                if let Some(pre) = preamble {
                    // The briefing never reached Codex; send it with the next turn.
                    self.ctx.restore_preamble(pre);
                }
                if self.ctx.is_current(self.generation) {
                    if self.ctx.cancel_was_requested() {
                        return self.ctx.turn_finished_for(
                            self.generation,
                            prompt.token,
                            TurnOutcome::Cancelled,
                        );
                    }
                    let gone = crate::jsonrpc::process_gone(&e);
                    let msg = format!("{:#}", auth_hint(self.peer.with_stderr(e, mark)));
                    if gone {
                        // The process died under the turn: like its exit handler, keep
                        // the message if Codex may never have got it.
                        self.ctx.turn_lost_with_process(
                            self.generation,
                            Some(prompt.token),
                            msg,
                            true,
                        );
                        return None;
                    }
                    return self.ctx.turn_finished_for(
                        self.generation,
                        prompt.token,
                        TurnOutcome::Failed(msg),
                    );
                }
            }
        }
        None
    }

    /// A turn's input items (Codex takes images as local files).
    async fn input(&self, text: String, attachments: &[Attachment]) -> Vec<Value> {
        let mut input = vec![json!({ "type": "text", "text": text })];
        for a in attachments {
            match write_attachment(&self.attachments_dir, a).await {
                Ok(path) => input.push(json!({ "type": "localImage", "path": path })),
                Err(e) => self.ctx.notice(
                    NoticeLevel::Warn,
                    format!("Couldn't attach {}: {e:#}", a.name),
                ),
            }
        }
        input
    }

    pub fn steerable(&self) -> bool {
        self.steering.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Sends a message into the running turn (`turn/steer`): Codex reads it at its
    /// next step and keeps going instead of the turn being interrupted.
    /// Codex records the message in the turn when it reads it (a `userMessage` item,
    /// see `on_item_body`); `_key` isn't needed for that.
    pub async fn steer(&self, prompt: &Prompt, _key: u64) -> anyhow::Result<Steer> {
        if !self.steerable() {
            return Ok(Steer::Unsupported);
        }
        let Some(turn_id) = self.turn.lock().id.clone() else {
            return Ok(Steer::NotRunning);
        };
        let input = self.input(prompt.text.clone(), &prompt.attachments).await;
        let res = self
            .peer
            .request_timeout(
                "turn/steer",
                json!({ "threadId": self.thread_id, "expectedTurnId": turn_id, "input": input }),
                Some(crate::session::steer_timeout()),
            )
            .await;
        match res {
            Ok(_) => Ok(Steer::Injected),
            Err(e) => {
                if e.downcast_ref::<crate::jsonrpc::RpcError>()
                    .is_some_and(|r| r.code == -32601)
                {
                    // An older Codex: interrupt-and-send from now on.
                    self.steering
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    self.ctx.set_steerable(false);
                    return Ok(Steer::Unsupported);
                }
                // The turn ended (or moved on) while the request was in flight. Not
                // after a timeout: Codex may have taken it before the turn ended.
                if !crate::jsonrpc::timed_out(&e)
                    && self.turn.lock().id.as_deref() != Some(turn_id.as_str())
                {
                    return Ok(Steer::NotRunning);
                }
                Err(e)
            }
        }
    }

    pub async fn cancel(&self) -> anyhow::Result<()> {
        let pending: Vec<(String, (Value, PermKind))> = self.perms.lock().drain().collect();
        for (req, (rpc_id, kind)) in pending {
            let _ = self.peer.respond(rpc_id, kind.response("cancel")).await;
            self.ctx.permission_resolved(&req, "cancelled");
        }
        let questions: Vec<(String, (Value, CodexQuestion))> =
            self.questions.lock().drain().collect();
        for (req, (rpc_id, q)) in questions {
            let _ = self.peer.respond(rpc_id, q.reply(None, true)).await;
            self.ctx.question_resolved(&req, "cancelled", None);
        }
        {
            let mut turn = self.turn.lock();
            if turn.id.is_none() {
                // turn/start hasn't answered yet; interrupt as soon as it does.
                turn.cancel_requested = true;
                return Ok(());
            }
        }
        self.interrupt().await
    }

    async fn interrupt(&self) -> anyhow::Result<()> {
        let turn = self.turn.lock().id.clone();
        if let Some(turn_id) = turn {
            self.peer
                .request_timeout(
                    "turn/interrupt",
                    json!({ "threadId": self.thread_id, "turnId": turn_id }),
                    Some(Duration::from_secs(15)),
                )
                .await?;
        }
        Ok(())
    }

    /// Answers a question (`None` skips it).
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
        let (rpc_id, question) = self
            .questions
            .lock()
            .remove(request_id)
            .ok_or_else(|| anyhow!("This question is no longer waiting for an answer."))?;
        let reply = question.reply(answers.as_ref(), false);
        if let Err(e) = self.peer.respond(rpc_id.clone(), reply).await {
            // Still answerable while its turn runs; otherwise releasing it closes the card
            // (`AnswerGuard`), and the entry goes with it.
            drop(answering);
            if self.ctx.is_pending(request_id) {
                self.questions
                    .lock()
                    .insert(request_id.to_string(), (rpc_id, question));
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
        let (rpc_id, kind) = self
            .perms
            .lock()
            .remove(request_id)
            .ok_or_else(|| anyhow!("This approval is no longer pending."))?;
        if let Err(e) = self
            .peer
            .respond(rpc_id.clone(), kind.response(option_id))
            .await
        {
            drop(answering);
            if self.ctx.is_pending(request_id) {
                self.perms
                    .lock()
                    .insert(request_id.to_string(), (rpc_id, kind));
            }
            return Err(e);
        }
        self.ctx.permission_resolved(request_id, option_id);
        Ok(())
    }

    pub async fn set_config(&self, option_id: &str, value: &str) -> anyhow::Result<()> {
        match option_id {
            "model" => {
                *self.model.lock() = Some(value.to_string());
                // The new model may not take the effort chosen for the old one.
                self.drop_unsupported_effort();
                self.publish_options();
                return Ok(());
            }
            "effort" => {
                let model = self.model.lock().clone().unwrap_or_default();
                if let Some(known) = self.model_efforts.lock().get(&model) {
                    if !known.supported.iter().any(|c| c.value == value) {
                        return Err(anyhow!("{model} doesn't support {value} reasoning"));
                    }
                }
                *self.effort.lock() = Some(value.to_string());
            }
            "approval" => {
                if !APPROVAL_CHOICES.iter().any(|(v, ..)| *v == value) {
                    return Err(anyhow!("Unknown Codex approval choice {value}"));
                }
                *self.approval_policy.lock() = value.to_string();
            }
            other => return Err(anyhow!("Unknown Codex setting {other}")),
        }
        // Codex applies these per turn (they're sent with the next turn/start).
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

    fn on_item(&self, item: &Value, completed: bool, thread: Option<&str>) {
        let ctx = &self.ctx;
        let Some(id) = item["id"].as_str() else {
            return;
        };
        // Items from a sub-agent's thread nest under the call that started it; the
        // sub-agent's own messages/reasoning stay out of the main conversation.
        let sub_thread = thread.filter(|t| *t != self.thread_id);
        let parent = sub_thread.and_then(|t| self.sub_threads.lock().get(t).cloned());
        let from_sub_thread = sub_thread.is_some();
        if from_sub_thread
            && matches!(
                item["type"].as_str(),
                Some("agentMessage" | "reasoning" | "userMessage" | "plan")
            )
        {
            return;
        }
        self.on_item_body(item, completed, id);
        if !ctx.has_tool_call(id) {
            return;
        }
        match (parent, sub_thread) {
            (Some(parent), _) => self.set_parent(id, parent),
            // Its collaborator call hasn't named this thread yet: remember it.
            (None, Some(t)) => {
                let mut orphans = self.orphans.lock();
                let list = orphans.entry(t.to_string()).or_default();
                if !list.iter().any(|x| x == id) {
                    list.push(id.to_string());
                }
            }
            (None, None) => {}
        }
    }

    fn set_parent(&self, item_id: &str, parent: String) {
        self.ctx.tool_call(item_id, |b| {
            if let ItemBody::ToolCall {
                parent_tool_call_id,
                ..
            } = b
            {
                *parent_tool_call_id = Some(parent);
            }
        });
    }

    fn on_item_body(&self, item: &Value, completed: bool, id: &str) {
        let ctx = &self.ctx;
        match item["type"].as_str().unwrap_or("") {
            // A message sent into the turn shows up here once Codex took it in.
            "userMessage" => {
                let text: String = item["content"]
                    .as_array()
                    .map(|parts| {
                        parts
                            .iter()
                            .filter_map(|p| p["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                if !text.is_empty() {
                    ctx.steer_read_matching(&text);
                }
            }
            "hookPrompt" | "contextCompaction" => {}
            "agentMessage" => {
                if completed {
                    ctx.finish_text(StreamKind::Message, id, item["text"].as_str().unwrap_or(""));
                }
            }
            "reasoning" => {
                if completed {
                    let summary = match &item["summary"] {
                        Value::Array(a) => a
                            .iter()
                            .filter_map(|s| s.as_str().or_else(|| s["text"].as_str()))
                            .collect::<Vec<_>>()
                            .join("\n\n"),
                        _ => String::new(),
                    };
                    if !summary.is_empty() {
                        ctx.finish_text(StreamKind::Thought, id, &summary);
                    }
                }
            }
            "commandExecution" => {
                let command = item["command"].as_str().unwrap_or("").to_string();
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        output,
                        command: cmd,
                        ..
                    } = b
                    {
                        *title = format!("Run {}", short(&command, 80));
                        *tool_kind = ToolKind::Execute;
                        *cmd = Some(command.clone());
                        *status = codex_status(item["status"].as_str(), completed);
                        if let Some(o) = item["aggregatedOutput"].as_str() {
                            *output = o.to_string();
                        }
                        if completed {
                            if let Some(code) = item["exitCode"].as_i64().filter(|c| *c != 0) {
                                output.push_str(&format!("\n[exit code {code}]"));
                            }
                        }
                    }
                });
            }
            "fileChange" => {
                let changes = item["changes"].as_array().cloned().unwrap_or_default();
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        locations,
                        diffs,
                        ..
                    } = b
                    {
                        *tool_kind = ToolKind::Edit;
                        *status = codex_status(item["status"].as_str(), completed);
                        diffs.clear();
                        locations.clear();
                        for c in &changes {
                            let path = c["path"].as_str().unwrap_or("").to_string();
                            // Renames: record the destination too, so both sides are committed.
                            if let Some(to) = c["kind"]["move_path"].as_str() {
                                locations.push(to.to_string());
                            }
                            locations.push(path.clone());
                            diffs.push(FileDiff {
                                path,
                                old_text: None,
                                new_text: None,
                                unified: c["diff"].as_str().map(str::to_string),
                            });
                        }
                        *title = match locations.as_slice() {
                            [one] => format!("Edit {}", file_name(one)),
                            many => format!("Edit {} files", many.len()),
                        };
                    }
                });
            }
            "mcpToolCall" | "dynamicToolCall" => {
                let tool = item["tool"].as_str().unwrap_or("tool");
                let server = item["server"]
                    .as_str()
                    .or_else(|| item["namespace"].as_str());
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        output,
                        ..
                    } = b
                    {
                        *title = match server {
                            Some(s) => format!("{s} · {tool}"),
                            None => tool.to_string(),
                        };
                        *tool_kind = ToolKind::Other;
                        *status = codex_status(item["status"].as_str(), completed);
                        if completed {
                            let result = item.get("result").or_else(|| item.get("contentItems"));
                            if let Some(r) = result.filter(|r| !r.is_null()) {
                                *output = serde_json::to_string_pretty(r).unwrap_or_default();
                            }
                            if let Some(err) = item["error"]["message"].as_str() {
                                *output = err.to_string();
                            }
                        }
                    }
                });
            }
            "webSearch" => {
                let query = item["query"].as_str().unwrap_or("").to_string();
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        ..
                    } = b
                    {
                        *title = format!("Search the web: {}", short(&query, 80));
                        *tool_kind = ToolKind::Fetch;
                        *status = if completed {
                            ToolStatus::Completed
                        } else {
                            ToolStatus::InProgress
                        };
                    }
                });
            }
            "imageView" => {
                let path = item["path"].as_str().unwrap_or("").to_string();
                // Show the picture itself, not just its path.
                let image = crate::files::read_image_file(Path::new(&path)).ok();
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        locations,
                        images,
                        ..
                    } = b
                    {
                        *title = format!("View image {}", file_name(&path));
                        *tool_kind = ToolKind::Read;
                        *status = ToolStatus::Completed;
                        *locations = vec![path.clone()];
                        if let Some(image) = image {
                            *images = vec![image];
                        }
                    }
                });
            }
            "collabAgentToolCall" | "subAgentActivity" => {
                let label = item["agentRole"]
                    .as_str()
                    .or_else(|| item["role"].as_str())
                    .or_else(|| item["nickname"].as_str())
                    .or_else(|| item["tool"].as_str())
                    .or_else(|| item["kind"].as_str())
                    .unwrap_or("Sub-agent")
                    .to_string();
                // Remember which threads belong to this sub-agent call, and adopt
                // items those threads produced before we knew.
                let adopted: Vec<String> = {
                    let mut threads = self.sub_threads.lock();
                    let mut orphans = self.orphans.lock();
                    let ids = item["receiverThreadIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .chain(item["agentThreadId"].as_str());
                    let mut adopted = Vec::new();
                    for t in ids {
                        threads.insert(t.to_string(), id.to_string());
                        adopted.extend(orphans.remove(t).unwrap_or_default());
                    }
                    adopted
                };
                let prompt = item["prompt"].as_str().map(str::to_string);
                let model = item["model"].as_str().map(str::to_string);
                let effort = item["reasoningEffort"].as_str().map(str::to_string);
                let tool = item["tool"].as_str().unwrap_or("");
                // spawn/resume start a sub-agent; wait / close / send-input only
                // manage existing ones.
                let control = !tool.is_empty() && !matches!(tool, "spawnAgent" | "resumeAgent");
                let finished = self.record_sub_states(&item["agentsStates"]);
                let owned: Vec<String> = item["receiverThreadIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .chain(item["agentThreadId"].as_str())
                    .map(str::to_string)
                    .collect();
                // A `spawnAgent`/`resumeAgent` call completing only means the thread exists;
                // until `agentsStates` reports a terminal state (or the turn ends), treat it as running.
                if matches!(tool, "spawnAgent" | "resumeAgent") {
                    let mut running = self.sub_running.lock();
                    for t in &owned {
                        running.entry(t.clone()).or_insert(true);
                    }
                }
                let still_running = !control && self.any_running(&owned);
                let result_text = collect_sub_agent_messages(&item["agentsStates"], &owned);
                ctx.tool_call(id, |b| {
                    if let ItemBody::ToolCall {
                        title,
                        tool_kind,
                        status,
                        output,
                        subagent,
                        ..
                    } = b
                    {
                        let description = item["description"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or_else(|| prompt.as_deref().map(|p| short(p, 80)))
                            .or_else(|| model.clone());
                        *title = description
                            .clone()
                            .unwrap_or_else(|| format!("Sub-agent: {label}"));
                        *tool_kind = ToolKind::Think;
                        *status = codex_status(item["status"].as_str(), completed);
                        // The call completing only means the thread was created.
                        if still_running && *status == ToolStatus::Completed {
                            *status = ToolStatus::InProgress;
                        }
                        if let Some(ref text) = result_text {
                            if !text.is_empty() {
                                *output = text.clone();
                            }
                        }
                        *subagent = Some(SubAgent {
                            kind: Some(label.clone()),
                            description,
                            prompt: prompt.clone(),
                            model: model.clone(),
                            effort: effort.clone(),
                            background: false,
                            control,
                            workflow: None,
                        });
                    }
                });
                // A `wait` (or any later call) can report that sub-agents started
                // by earlier calls have now finished: close those calls.
                self.close_finished_spawns(&finished, id, &item["agentsStates"]);
                for child in adopted {
                    self.set_parent(&child, id.to_string());
                }
            }
            _ => {}
        }
    }

    /// Record the sub-agent states a collaborator call reports; returns the
    /// threads that are no longer working.
    fn record_sub_states(&self, states: &Value) -> Vec<String> {
        let mut finished = Vec::new();
        let Some(map) = states.as_object() else {
            return finished;
        };
        let mut running = self.sub_running.lock();
        for (thread, st) in map {
            let working = sub_state_working(st["status"].as_str());
            running.insert(thread.clone(), working);
            if !working {
                finished.push(thread.clone());
            }
        }
        finished
    }

    fn any_running(&self, threads: &[String]) -> bool {
        let running = self.sub_running.lock();
        threads
            .iter()
            .any(|t| running.get(t).copied().unwrap_or(false))
    }

    /// Mark spawn calls (other than `current`) completed once every thread they
    /// started has finished, copying any final message reported in `states`.
    fn close_finished_spawns(&self, finished: &[String], current: &str, states: &Value) {
        if finished.is_empty() {
            return;
        }
        let owners: Vec<(String, String)> = {
            let threads = self.sub_threads.lock();
            finished
                .iter()
                .filter_map(|t| threads.get(t).map(|c| (t.clone(), c.clone())))
                .collect()
        };
        for (_, call) in owners {
            if call == current {
                continue;
            }
            let siblings: Vec<String> = self
                .sub_threads
                .lock()
                .iter()
                .filter(|(_, c)| **c == call)
                .map(|(t, _)| t.clone())
                .collect();
            if self.any_running(&siblings) || !self.ctx.has_tool_call(&call) {
                continue;
            }
            let text = collect_sub_agent_messages(states, &siblings);
            self.ctx.tool_call(&call, |b| {
                if let ItemBody::ToolCall { status, output, .. } = b {
                    if matches!(status, ToolStatus::InProgress | ToolStatus::Pending) {
                        *status = ToolStatus::Completed;
                    }
                    if output.is_empty() {
                        if let Some(ref t) = text {
                            *output = t.clone();
                        }
                    }
                }
            });
        }
    }

    fn on_notification(self: &Arc<Self>, method: &str, p: &Value) {
        let ctx = &self.ctx;
        // Turn-level events from sub-agent threads must not end or alter our turn,
        // and their text deltas aren't part of the main conversation.
        let other_thread = p["threadId"].as_str().is_some_and(|t| t != self.thread_id);
        if other_thread
            && !matches!(
                method,
                "item/started" | "item/completed" | "item/commandExecution/outputDelta"
            )
        {
            return;
        }
        match method {
            "item/started" => self.on_item(&p["item"], false, p["threadId"].as_str()),
            "item/completed" => self.on_item(&p["item"], true, p["threadId"].as_str()),
            "item/agentMessage/delta" => {
                if let (Some(id), Some(d)) = (p["itemId"].as_str(), p["delta"].as_str()) {
                    ctx.append_text(StreamKind::Message, Some(id), d);
                }
            }
            "item/reasoning/summaryTextDelta" => {
                if let (Some(id), Some(d)) = (p["itemId"].as_str(), p["delta"].as_str()) {
                    ctx.append_text(StreamKind::Thought, Some(id), d);
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(id), Some(d)) = (p["itemId"].as_str(), p["delta"].as_str()) {
                    ctx.append_tool_output(id, d);
                }
            }
            "turn/plan/updated" => {
                let entries = p["plan"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|s| PlanEntry {
                                content: s["step"].as_str().unwrap_or("").to_string(),
                                status: match s["status"].as_str() {
                                    Some("inProgress") => PlanStatus::InProgress,
                                    Some("completed") => PlanStatus::Completed,
                                    _ => PlanStatus::Pending,
                                },
                                priority: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ctx.plan(entries);
            }
            "thread/tokenUsage/updated" => {
                let usage = &p["tokenUsage"];
                if let Some(total) = usage["total"]["totalTokens"].as_i64() {
                    ctx.set_tokens(total);
                }
                ctx.usage(
                    usage["last"]["totalTokens"].as_i64(),
                    usage["modelContextWindow"].as_i64(),
                    None,
                );
            }
            "thread/name/updated" => {
                if let Some(name) = p["name"].as_str().or_else(|| p["threadName"].as_str()) {
                    ctx.set_title_suggestion(name);
                }
            }
            "account/rateLimits/updated" => {
                if let Some(usage) = parse_codex_rate_limits(p) {
                    ctx.account_usage(usage);
                }
            }
            "turn/started" => {
                // An event without an id says nothing new; never forget the running turn.
                let cancelled = {
                    let mut turn = self.turn.lock();
                    turn.id = known_turn(turn.id.take(), p["turn"]["id"].as_str());
                    turn.id.is_some() && std::mem::take(&mut turn.cancel_requested)
                };
                // Cancelled before its id was known (a `/compact`): stop it now.
                if cancelled {
                    let me = self.clone();
                    tokio::spawn(async move {
                        let _ = me.interrupt().await;
                    });
                }
            }
            "turn/completed" => {
                // Without an id it ended the turn we know of, so remember that one.
                let ended = {
                    let mut turn = self.turn.lock();
                    turn.cancel_requested = false;
                    known_turn(turn.id.take(), p["turn"]["id"].as_str())
                };
                *self.completed_turn.lock() = ended;
                // Spawn calls are kept open while their sub-agents run; none may outlive
                // the turn, or its card would spin on an idle agent.
                let mut calls: Vec<String> = self.sub_threads.lock().values().cloned().collect();
                calls.sort();
                calls.dedup();
                // (`tool_call` would create an item for an unknown id: only patch known ones.)
                for call in calls {
                    if !self.ctx.has_tool_call(&call) {
                        continue;
                    }
                    self.ctx.tool_call(&call, |b| {
                        if let ItemBody::ToolCall { status, .. } = b {
                            if matches!(status, ToolStatus::InProgress | ToolStatus::Pending) {
                                *status = ToolStatus::Completed;
                            }
                        }
                    });
                }
                // Approvals and questions from the finished turn can't be answered anymore.
                self.perms.lock().clear();
                self.questions.lock().clear();
                let turn = &p["turn"];
                let outcome = match turn["status"].as_str() {
                    Some("interrupted") => TurnOutcome::Cancelled,
                    Some("failed") => TurnOutcome::Failed(error_message(&turn["error"])),
                    _ => TurnOutcome::Completed,
                };
                if let Some(next) = ctx.turn_finished_by(self.generation, outcome) {
                    tokio::spawn(self.clone().start_turn(next));
                }
            }
            "error" if !p["willRetry"].as_bool().unwrap_or(false) => {
                tracing::info!("codex error: {}", error_message(&p["error"]));
            }
            _ => {}
        }
    }

    fn on_request(&self, rpc_id: Value, method: &str, p: &Value) -> RequestReply {
        let options = |cmd: bool| {
            vec![
                PermissionOption {
                    id: "accept".into(),
                    name: "Allow".into(),
                    kind: PermissionOptionKind::AllowOnce,
                },
                PermissionOption {
                    id: "acceptForSession".into(),
                    name: if cmd {
                        "Allow for this session".into()
                    } else {
                        "Allow edits to these files for this session".into()
                    },
                    kind: PermissionOptionKind::AllowAlways,
                },
                PermissionOption {
                    id: "decline".into(),
                    name: "Deny".into(),
                    kind: PermissionOptionKind::RejectOnce,
                },
                PermissionOption {
                    id: "cancel".into(),
                    name: "Deny and stop".into(),
                    kind: PermissionOptionKind::RejectAlways,
                },
            ]
        };
        let item_id = p["itemId"].as_str().unwrap_or("");
        let reason = p["reason"].as_str().map(str::to_string);
        match method {
            "item/commandExecution/requestApproval" => {
                let command = p["command"].as_str().map(str::to_string).or_else(|| {
                    match self.ctx.tool_call_body(item_id) {
                        Some(ItemBody::ToolCall { command, .. }) => command,
                        _ => None,
                    }
                });
                let title = match (&command, &reason) {
                    (Some(c), _) => format!("Run {}", short(c, 120)),
                    (None, Some(r)) => r.clone(),
                    _ => "Run a command".into(),
                };
                self.ask(
                    rpc_id,
                    PermKind::Decision,
                    title,
                    Some(ToolKind::Execute),
                    command,
                    Vec::new(),
                    options(true),
                )
            }
            "item/fileChange/requestApproval" => {
                let (diffs, locations) = match self.ctx.tool_call_body(item_id) {
                    Some(ItemBody::ToolCall {
                        diffs, locations, ..
                    }) => (diffs, locations),
                    _ => (Vec::new(), Vec::new()),
                };
                let title = match locations.as_slice() {
                    [] => reason.unwrap_or_else(|| "Edit files".into()),
                    [one] => format!("Edit {}", file_name(one)),
                    many => format!("Edit {} files", many.len()),
                };
                self.ask(
                    rpc_id,
                    PermKind::Decision,
                    title,
                    Some(ToolKind::Edit),
                    None,
                    diffs,
                    options(false),
                )
            }
            "item/permissions/requestApproval" => {
                let requested = p["permissions"].clone();
                let title = describe_permissions(&requested, reason.as_deref());
                let mut opts = options(true);
                // Granting can't be "deny and stop": the turn continues either way.
                opts.retain(|o| o.id != "cancel");
                self.ask(
                    rpc_id,
                    PermKind::Permissions(requested),
                    title,
                    None,
                    None,
                    Vec::new(),
                    opts,
                )
            }
            "execCommandApproval" => {
                let command = match &p["command"] {
                    Value::Array(a) => Some(
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                };
                let title = match (&command, &reason) {
                    (Some(c), _) => format!("Run {}", short(c, 120)),
                    (None, Some(r)) => r.clone(),
                    _ => "Run a command".into(),
                };
                self.ask(
                    rpc_id,
                    PermKind::Legacy,
                    title,
                    Some(ToolKind::Execute),
                    command,
                    Vec::new(),
                    options(true),
                )
            }
            "applyPatchApproval" => {
                let mut diffs = Vec::new();
                if let Some(changes) = p["fileChanges"].as_object() {
                    for (path, c) in changes {
                        let (old_text, new_text, unified) = match c["type"].as_str() {
                            Some("add") => (None, c["content"].as_str().map(str::to_string), None),
                            Some("delete") => {
                                (c["content"].as_str().map(str::to_string), None, None)
                            }
                            _ => (None, None, c["unified_diff"].as_str().map(str::to_string)),
                        };
                        diffs.push(FileDiff {
                            path: path.clone(),
                            old_text,
                            new_text,
                            unified,
                        });
                    }
                }
                let title = match diffs.as_slice() {
                    [] => reason.unwrap_or_else(|| "Edit files".into()),
                    [one] => format!("Edit {}", file_name(&one.path)),
                    many => format!("Edit {} files", many.len()),
                };
                self.ask(
                    rpc_id,
                    PermKind::Legacy,
                    title,
                    Some(ToolKind::Edit),
                    None,
                    diffs,
                    options(false),
                )
            }
            "item/tool/requestUserInput" => {
                let questions = p["questions"].as_array().cloned().unwrap_or_default();
                let fields = crate::questions::fields_from_codex(&questions);
                // Nothing to show, or asked after the user cancelled the turn: no answers.
                if fields.is_empty() || self.ctx.cancel_was_requested() {
                    return RequestReply::Now(json!({ "answers": {} }));
                }
                // One question reads as its own heading; several get an introduction.
                let main: Vec<&QuestionField> =
                    fields.iter().filter(|f| f.other_for.is_none()).collect();
                let message = match main.as_slice() {
                    [one] => one
                        .description
                        .clone()
                        .or_else(|| one.title.clone())
                        .unwrap_or_else(|| "Codex has a question".into()),
                    _ => "Please answer the following questions.".into(),
                };
                let request_id = uuid::Uuid::new_v4().to_string();
                self.questions.lock().insert(
                    request_id.clone(),
                    (rpc_id, CodexQuestion::UserInput(fields.clone())),
                );
                self.ctx
                    .question_requested(&request_id, message, None, fields);
                RequestReply::Deferred
            }
            "mcpServer/elicitation/request" => {
                let meta = &p["_meta"];
                // Codex sends MCP tool call approvals as form elicitations with an empty
                // schema and `_meta.codex_approval_kind = "mcp_tool_call"`. Handle them as
                // permission requests before inspecting form fields.
                if meta["codex_approval_kind"].as_str() == Some("mcp_tool_call")
                    && p["mode"].as_str().is_none_or(|m| m == "form")
                {
                    let title = mcp_approval_title(p, meta);
                    let args = mcp_approval_args(meta);
                    let opts = mcp_approval_options(meta);
                    return self.ask(
                        rpc_id,
                        PermKind::McpElicitation,
                        title,
                        Some(ToolKind::Other),
                        args,
                        Vec::new(),
                        opts,
                    );
                }
                let server = p["serverName"].as_str().map(str::to_string);
                let schema = p["requestedSchema"].clone();
                let fields = crate::questions::fields_from_schema(&schema);
                if fields.is_empty() {
                    // A URL elicitation (or an empty form): nothing Kvistcode can show.
                    self.ctx.notice(
                        NoticeLevel::Warn,
                        format!(
                            "{} asked for input Kvistcode can't show, so it was declined.",
                            server.as_deref().unwrap_or("An MCP server")
                        ),
                    );
                    return RequestReply::Now(json!({ "action": "decline", "content": null }));
                }
                if self.ctx.cancel_was_requested() {
                    return RequestReply::Now(json!({ "action": "cancel", "content": null }));
                }
                let message = p["message"]
                    .as_str()
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .unwrap_or("An MCP server needs some information")
                    .to_string();
                let request_id = uuid::Uuid::new_v4().to_string();
                self.questions
                    .lock()
                    .insert(request_id.clone(), (rpc_id, CodexQuestion::Form(schema)));
                self.ctx
                    .question_requested(&request_id, message, server, fields);
                RequestReply::Deferred
            }
            _ => RequestReply::Unsupported,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        rpc_id: Value,
        kind: PermKind,
        title: String,
        tool_kind: Option<ToolKind>,
        command: Option<String>,
        diffs: Vec<FileDiff>,
        options: Vec<PermissionOption>,
    ) -> RequestReply {
        // Asked after the user cancelled the turn: never shown, never allowed for them.
        if self.ctx.cancel_was_requested() {
            return RequestReply::Now(kind.response("cancel"));
        }
        // "Run without asking" (on-request): Kvistcode allows it for the user, like
        // Claude's bypass mode, so nothing waits on a click.
        if matches!(
            self.approval_policy.lock().as_str(),
            "on-request" | FULL_ACCESS
        ) {
            if let Some(allow) = crate::session::auto_allow_option(&options) {
                return RequestReply::Now(kind.response(&allow));
            }
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        self.perms.lock().insert(request_id.clone(), (rpc_id, kind));
        self.ctx
            .permission_requested(&request_id, title, tool_kind, command, diffs, options);
        RequestReply::Deferred
    }
}

async fn event_loop(
    driver: std::sync::Weak<CodexDriver>,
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
                    if let Some(d) = driver.upgrade() {
                        d.on_notification(&method, &params);
                    }
                });
            }
            Incoming::Request { id, method, params } => {
                // None: the process was retired meanwhile; nobody waits for a reply.
                let reply = ctx.with_current_generation(generation, || match driver.upgrade() {
                    Some(d) => d.on_request(id.clone(), &method, &params),
                    None => RequestReply::Unsupported,
                });
                match reply {
                    None | Some(RequestReply::Deferred) => {}
                    Some(RequestReply::Now(result)) => {
                        let _ = peer.respond(id, result).await;
                    }
                    Some(RequestReply::Unsupported) => {
                        let _ = peer
                            .respond_error(
                                id,
                                -32601,
                                &format!("{method} is not supported by Kvistcode"),
                            )
                            .await;
                    }
                }
            }
            Incoming::Barrier(_) => {}
            Incoming::Closed => {
                ctx.process_exited(generation, peer.turn_stderr(8));
                // The agent exited on its own: make sure nothing it started lives on.
                peer.kill().await;
                break;
            }
        }
    }
}

/// `/compact`, alone or with trailing words (Codex's compaction takes no arguments).
fn is_compact(text: &str) -> bool {
    text.split_whitespace().next() == Some("/compact")
}

/// A turn that names a skill: the skill's name and path, and the text with `/name` turned
/// into the `$name` Codex reads.
struct SkillCall {
    name: String,
    path: String,
    text: String,
}

fn skill_call(text: &str, skills: &HashMap<String, String>) -> Option<SkillCall> {
    let rest = text.trim_start().strip_prefix('/')?;
    // The name follows the slash directly ("/ deploy" is not a command).
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (word, tail) = rest.split_at(end);
    let path = skills.get(word)?;
    Some(SkillCall {
        name: word.to_string(),
        path: path.clone(),
        text: format!("${word}{tail}"),
    })
}

/// The enabled skills in a `skills/list` reply, as slash commands and name → path.
fn skills_from_list(v: Option<&Value>) -> (Vec<SlashCommand>, HashMap<String, String>) {
    let mut commands = Vec::new();
    let mut paths = HashMap::new();
    let entries = v.and_then(|v| v["data"].as_array()).into_iter().flatten();
    for skill in entries.flat_map(|e| e["skills"].as_array().into_iter().flatten()) {
        let (Some(name), Some(path)) = (skill["name"].as_str(), skill["path"].as_str()) else {
            continue;
        };
        if !skill["enabled"].as_bool().unwrap_or(true) || name == "compact" {
            continue;
        }
        if paths.insert(name.to_string(), path.to_string()).is_none() {
            commands.push(SlashCommand {
                name: name.to_string(),
                description: skill["shortDescription"]
                    .as_str()
                    .or_else(|| skill["description"].as_str())
                    .map(str::to_string),
                hint: None,
            });
        }
    }
    (commands, paths)
}

/// "30.5B · Q4_K_M · 256k context" for the model picker.
fn local_model_blurb(m: &LocalModel) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(m.parameters.clone());
    parts.extend(m.quantization.clone());
    if let Some(c) = m.context_length {
        parts.push(format!("{}k context", c / 1000));
    }
    if m.tools == Some(false) {
        parts.push("no tool support".into());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn codex_config(servers: &[McpServer]) -> Value {
    let mut map = serde_json::Map::new();
    for s in servers.iter().filter(|s| s.enabled) {
        let key: String = s
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if key.is_empty() {
            continue;
        }
        let kv = |list: &[KeyValue]| -> Value {
            Value::Object(
                list.iter()
                    .filter(|e| !crate::secrets::is_unresolved(&e.value))
                    .map(|e| (e.name.clone(), Value::String(e.value.clone())))
                    .collect(),
            )
        };
        let entry = match s.transport {
            McpTransport::Stdio if !s.command.trim().is_empty() => {
                let (command, args) = crate::childenv::mcp_launch(&s.command, &s.args);
                json!({ "command": command, "args": args, "env": kv(&s.env) })
            }
            McpTransport::Http if !s.url.trim().is_empty() => {
                json!({ "url": s.url, "http_headers": kv(&s.headers) })
            }
            _ => continue,
        };
        map.insert(key, entry);
    }
    // Network access follows the user's own Codex config (agents can't write it from the
    // workspace-write sandbox), so it isn't overridden here.
    // Codex offers its question tool (request_user_input, shown as a picker) only in Plan mode
    // unless this is on; Kvistcode can show the questions in any mode.
    let mut config = json!({ "features.default_mode_request_user_input": true });
    if !map.is_empty() {
        config["mcp_servers"] = Value::Object(map);
    }
    config
}

/// Codex reads attachments when the turn starts; anything older than a day is done.
/// Run at startup (blocking; call from `spawn_blocking`).
pub(crate) fn prune_old_attachments(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let day = Duration::from_secs(24 * 60 * 60);
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Writes an image for Codex to read into `dir` (private to the user: 0700).
async fn write_attachment(dir: &Path, a: &Attachment) -> anyhow::Result<String> {
    use base64::Engine;
    let data = a.data.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        base64::engine::general_purpose::STANDARD.decode(data.as_bytes())
    })
    .await??;
    let ext = match a.mime_type.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "img",
    };
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir).await?;
    let path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    tokio::fs::write(&path, bytes).await?;
    Ok(path.to_string_lossy().into_owned())
}

/// Whether a Codex collaborator-agent state means the sub-agent is still working.
/// The turn we are tracking after an event named `reported` (None = it carried no id,
/// so what we already knew stays).
fn known_turn(current: Option<String>, reported: Option<&str>) -> Option<String> {
    reported.map(str::to_string).or(current)
}

/// Parses Codex's `account/rateLimits/updated` notification or `account/rateLimits/read`
/// reply (supporting both `rateLimitsByLimitId` and `rateLimits`, as well as generic
/// `{ primary, secondary }` rate-limit envelopes).
pub(crate) fn parse_codex_rate_limits(v: &Value) -> Option<AccountUsage> {
    let bucket = v["rateLimitsByLimitId"]
        .as_object()
        .and_then(|map| {
            map.get("codex").filter(|b| b.is_object()).or_else(|| {
                map.values()
                    .find(|b| b["primary"].is_object() || b["secondary"].is_object())
            })
        })
        .or_else(|| v["rateLimits"].is_object().then_some(&v["rateLimits"]))
        .unwrap_or(v);
    if !bucket.is_object() {
        return None;
    }
    let window = |w: &Value| -> Option<UsageWindow> {
        let used = w["usedPercent"]
            .as_f64()
            .or_else(|| w["used_percent"].as_f64())
            .or_else(|| {
                w["utilization"]
                    .as_f64()
                    .map(|u| if u <= 1.0 { u * 100.0 } else { u })
            })
            .or_else(|| {
                w["remainingFraction"]
                    .as_f64()
                    .or_else(|| w["remaining_fraction"].as_f64())
                    .map(|rem| (1.0 - rem) * 100.0)
            })?
            .clamp(0.0, 100.0);
        let window_mins = w["windowDurationMins"]
            .as_i64()
            .or_else(|| w["windowMins"].as_i64())
            .or_else(|| w["window_mins"].as_i64());
        let resets_at = crate::gemini::parse_reset_timestamp(
            w.get("resetsAt")
                .or_else(|| w.get("resets_at"))
                .or_else(|| w.get("resetTime"))
                .or_else(|| w.get("reset_time")),
        );
        Some(UsageWindow {
            used_percent: used,
            window_mins,
            resets_at,
        })
    };
    let primary = window(&bucket["primary"]);
    let secondary = window(&bucket["secondary"]);
    if primary.is_none() && secondary.is_none() {
        return None;
    }
    Some(AccountUsage {
        primary,
        secondary,
        fable: None,
        plan: bucket["planType"]
            .as_str()
            .or_else(|| bucket["plan"].as_str())
            .map(str::to_string),
        updated_at: now_ms(),
    })
}

/// Queries a Codex account's current rate-limit snapshot via `codex app-server`'s
/// `account/rateLimits/read` RPC (best effort, short timeout, skipped for API-key accounts).
pub async fn fetch_rate_limits(account: &Account, data_dir: &Path) -> Option<AccountUsage> {
    if account.provider != Provider::Codex || account.auth_kind == AuthKind::ApiKey {
        return None;
    }
    let (program, args) = crate::providers::launch_spec(Provider::Codex, data_dir).ok()?;
    let mut env = crate::accounts::account_env(account);
    // A background check: never let Codex open a browser.
    let no_browser = crate::nobrowser::no_browser_env(&env);
    env.extend(no_browser);
    let env_remove = crate::accounts::env_to_remove(account);
    let cwd = std::env::temp_dir();
    let (peer, _rx) = Peer::spawn(SpawnOptions {
        program: &program,
        args: &args,
        cwd: &cwd,
        env: &env,
        env_remove: &env_remove,
        label: "codex-limits",
        children_file: None,
        temp_dir: None,
    })
    .ok()?;
    let timeout = Duration::from_secs(8);
    let res = async {
        peer.request_timeout(
            "initialize",
            json!({ "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": env!("CARGO_PKG_VERSION") } }),
            Some(timeout),
        )
        .await
        .ok()?;
        let _ = peer.notify("initialized", json!({})).await;
        let v = peer
            .request_timeout("account/rateLimits/read", json!({}), Some(timeout))
            .await
            .ok()?;
        parse_codex_rate_limits(&v)
    }
    .await;
    peer.kill().await;
    res
}

/// Runs a single read-only prompt on a short-lived Codex app-server process (sandboxed
/// `read-only` with `approvalPolicy: "never"`, declining any approval request and always
/// killing the process before returning).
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
        label: "auto-review-codex",
        children_file,
        temp_dir,
    })?;

    let work = async {
        peer.request_timeout(
            "initialize",
            json!({ "clientInfo": { "name": "kvistcode", "title": "Kvistcode", "version": env!("CARGO_PKG_VERSION") } }),
            Some(Duration::from_secs(60)),
        )
        .await
        .map_err(|e| auth_hint(peer.with_stderr(e, 0)))?;
        peer.notify("initialized", json!({})).await?;

        let resp = peer
            .request_timeout(
                "thread/start",
                json!({
                    "cwd": cwd.to_string_lossy(),
                    "approvalPolicy": "never",
                    "sandbox": "read-only",
                    "serviceName": "kvistcode",
                    "developerInstructions": guidance,
                    "config": {}
                }),
                Some(Duration::from_secs(60)),
            )
            .await
            .map_err(|e| auth_hint(peer.with_stderr(e, 0)))?;
        let thread_id = resp["thread"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Codex reviewer returned no thread id"))?
            .to_string();

        let mark = peer.stderr_mark();
        let mut turn_params = json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": prompt }],
            "approvalPolicy": "never",
        });
        if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
            turn_params["model"] = json!(m);
        }
        peer.request_timeout("turn/start", turn_params, Some(Duration::from_secs(60)))
            .await
            .map_err(|e| auth_hint(peer.with_stderr(e, mark)))?;

        let mut streamed = String::new();
        let mut final_msg: Option<String> = None;

        let collect = async {
            while let Some(msg) = rx.recv().await {
                match msg {
                    Incoming::Notification { method, params } => {
                        let same_thread = params["threadId"]
                            .as_str()
                            .is_none_or(|t| t == thread_id);
                        if !same_thread {
                            continue;
                        }
                        if method == "item/agentMessage/delta" {
                            if let Some(delta) = params["delta"].as_str() {
                                streamed.push_str(delta);
                            }
                        } else if method == "item/completed" {
                            let item = &params["item"];
                            if item["type"].as_str() == Some("agentMessage") {
                                if let Some(text) = item["text"].as_str() {
                                    if !text.trim().is_empty() {
                                        final_msg = Some(text.to_string());
                                    }
                                }
                            }
                        } else if method == "turn/completed" {
                            let status = params["turn"]["status"].as_str().unwrap_or("completed");
                            if status == "failed" {
                                let err_text = error_message(&params["turn"]["error"]);
                                return Err(anyhow!(err_text));
                            }
                            if status == "interrupted" {
                                return Err(anyhow!("Reviewer turn was interrupted"));
                            }
                            break;
                        }
                    }
                    Incoming::Request { id, method, .. } => {
                        // Never allow mutations or interactive prompts during auto-review.
                        let reply = match method.as_str() {
                            "item/commandExecution/requestApproval"
                            | "item/fileChange/requestApproval" => json!({ "decision": "decline" }),
                            "item/permissions/requestApproval" => json!({ "permissions": {} }),
                            "execCommandApproval" | "applyPatchApproval" => {
                                json!({ "decision": { "denied": { "rejection": "Read-only auto-review" } } })
                            }
                            "item/tool/requestUserInput" => json!({ "answers": {} }),
                            "mcpServer/elicitation/request" => {
                                json!({ "action": "decline", "content": null })
                            }
                            _ => {
                                let _ = peer
                                    .respond_error(id, -32601, "unsupported in read-only review")
                                    .await;
                                continue;
                            }
                        };
                        let _ = peer.respond(id, reply).await;
                    }
                    Incoming::Closed => {
                        if final_msg.is_none() && streamed.trim().is_empty() {
                            return Err(auth_hint(peer.with_stderr(
                                anyhow!("Codex reviewer exited before finishing"),
                                mark,
                            )));
                        }
                        break;
                    }
                    Incoming::Barrier(_) => {}
                }
            }
            Ok(final_msg.unwrap_or(streamed))
        };

        tokio::time::timeout(timeout, collect)
            .await
            .map_err(|_| anyhow!("Auto-review timed out after {}s", timeout.as_secs()))?
    }
    .await;

    peer.kill().await;
    work
}

fn collect_sub_agent_messages(states: &Value, threads: &[String]) -> Option<String> {
    let map = states.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for t in threads {
        let Some(st) = map.get(t) else { continue };
        if let Some(msg) = st["message"]
            .as_str()
            .or_else(|| st["output"].as_str())
            .or_else(|| st["result"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(msg.to_string());
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn sub_state_working(status: Option<&str>) -> bool {
    matches!(status, Some("pendingInit" | "running"))
}

fn codex_status(s: Option<&str>, completed: bool) -> ToolStatus {
    match s {
        Some("completed") => ToolStatus::Completed,
        Some("failed") | Some("declined") => ToolStatus::Failed,
        Some("inProgress") => ToolStatus::InProgress,
        _ if completed => ToolStatus::Completed,
        _ => ToolStatus::InProgress,
    }
}

fn error_message(e: &Value) -> String {
    // Shown in the timeline, alerts and logs: never with a credential the error quoted.
    let msg = crate::redact::redact_secrets(e["message"].as_str().unwrap_or("The turn failed"))
        .into_owned();
    if looks_like_auth_error(&msg) {
        format!("Sign-in required: open Accounts and sign in to this Codex account.\n\n{msg}")
    } else {
        msg
    }
}

fn auth_hint(e: anyhow::Error) -> anyhow::Error {
    if looks_like_auth_error(&format!("{e:#}")) {
        e.context("Sign-in required: open Accounts and sign in to this Codex account")
    } else {
        e
    }
}

/// Card title for a Codex MCP tool call approval (`_meta.codex_approval_kind = "mcp_tool_call"`).
fn mcp_approval_title(p: &Value, meta: &Value) -> String {
    fn non_empty(v: &Value) -> Option<&str> {
        v.as_str().map(str::trim).filter(|s| !s.is_empty())
    }
    let server = non_empty(&meta["connector_name"]).or_else(|| non_empty(&p["serverName"]));
    let tool = non_empty(&meta["tool_name"]).or_else(|| non_empty(&meta["tool_title"]));
    let message = non_empty(&p["message"]);
    match (server, tool) {
        (Some(s), Some(t)) => format!("Run {s} \u{b7} {t}"),
        (None, Some(t)) => format!("Run {t}"),
        // Older Codex versions (e.g. 0.166.0) omit `tool_name`; `message` carries the full prompt.
        _ => message
            .map(str::to_string)
            .or_else(|| server.map(|s| format!("Run a tool on {s}")))
            .unwrap_or_else(|| "Run an MCP tool".into()),
    }
}

/// Formatted MCP tool arguments from `_meta.tool_params_display` or `_meta.tool_params`,
/// omitted when the tool was called with no arguments.
fn mcp_approval_args(meta: &Value) -> Option<String> {
    let from_display = meta["tool_params_display"]
        .as_array()
        .filter(|a| !a.is_empty())
        .and_then(|items| {
            let mut map = serde_json::Map::new();
            for item in items {
                let key = item["display_name"]
                    .as_str()
                    .or_else(|| item["name"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(k) = key {
                    map.insert(k.to_string(), item["value"].clone());
                }
            }
            (!map.is_empty()).then_some(Value::Object(map))
        });
    let value = from_display.or_else(|| match &meta["tool_params"] {
        Value::Null => None,
        Value::Object(map) if map.is_empty() => None,
        Value::Array(arr) if arr.is_empty() => None,
        other => Some(other.clone()),
    });
    value
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .map(|s| {
            let redacted = crate::redact::redact_secrets(&s).into_owned();
            const MAX_ARGS_CHARS: usize = 4096;
            if redacted.chars().count() > MAX_ARGS_CHARS {
                format!(
                    "{}\n\u{2026}",
                    redacted.chars().take(MAX_ARGS_CHARS).collect::<String>()
                )
            } else {
                redacted
            }
        })
}

/// Permission choices for a Codex MCP tool approval, matching the `_meta.persist` scopes
/// Codex advertised (`"session"`, `"always"`, or an array of them).
fn mcp_approval_options(meta: &Value) -> Vec<PermissionOption> {
    let mut allow_session = false;
    let mut allow_always = false;
    match &meta["persist"] {
        Value::String(s) => {
            allow_session |= s == "session";
            allow_always |= s == "always";
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    allow_session |= s == "session";
                    allow_always |= s == "always";
                }
            }
        }
        _ => {}
    }
    let mut opts = vec![PermissionOption {
        id: "accept".into(),
        name: "Allow".into(),
        kind: PermissionOptionKind::AllowOnce,
    }];
    if allow_session {
        opts.push(PermissionOption {
            id: "acceptForSession".into(),
            name: "Allow for this session".into(),
            kind: PermissionOptionKind::AllowAlways,
        });
    }
    if allow_always {
        opts.push(PermissionOption {
            id: "acceptAlways".into(),
            name: "Always allow".into(),
            kind: PermissionOptionKind::AllowAlways,
        });
    }
    opts.push(PermissionOption {
        id: "decline".into(),
        name: "Deny".into(),
        kind: PermissionOptionKind::RejectOnce,
    });
    opts.push(PermissionOption {
        id: "cancel".into(),
        name: "Deny and stop".into(),
        kind: PermissionOptionKind::RejectAlways,
    });
    opts
}

/// Card title for an `item/permissions/requestApproval` (network / file access).
fn describe_permissions(p: &Value, reason: Option<&str>) -> String {
    let mut wants = Vec::new();
    if p["network"]["enabled"].as_bool() == Some(true) {
        wants.push("network access".to_string());
    }
    let fs = &p["fileSystem"];
    let paths = |key: &str| -> Vec<String> {
        fs[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    let mut write = paths("write");
    let mut read = paths("read");
    for e in fs["entries"].as_array().into_iter().flatten() {
        let path = e["path"]["path"]
            .as_str()
            .or_else(|| e["path"]["pattern"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| "a special folder".into());
        match e["access"].as_str() {
            Some("write") => write.push(path),
            Some("read") => read.push(path),
            _ => {}
        }
    }
    if !write.is_empty() {
        wants.push(format!("write access to {}", short(&write.join(", "), 120)));
    }
    if !read.is_empty() {
        wants.push(format!("read access to {}", short(&read.join(", "), 120)));
    }
    match (wants.is_empty(), reason) {
        (true, Some(r)) => r.to_string(),
        (true, None) => "Allow more access".into(),
        (false, _) => format!("Allow {}", wants.join(" and ")),
    }
}

fn short(s: &str, max: usize) -> String {
    let flat = s.replace('\n', " ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max - 1).collect::<String>())
    } else {
        flat
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod subagent_state_tests {
    use super::*;

    #[test]
    fn an_event_without_a_turn_id_keeps_the_known_turn() {
        let known = Some("t1".to_string());
        assert_eq!(known_turn(known.clone(), None), known);
        assert_eq!(known_turn(known, Some("t2")), Some("t2".to_string()));
        assert_eq!(known_turn(None, None), None);
    }

    #[test]
    fn compact_and_skill_commands() {
        assert!(is_compact("/compact"));
        assert!(is_compact("  /compact  now"));
        assert!(!is_compact("/compactor"));
        assert!(!is_compact("please /compact"));
        let listed = json!({ "data": [
            { "cwd": "/p", "errors": [], "skills": [
                { "name": "deploy", "path": "/s/deploy/SKILL.md", "enabled": true, "description": "long", "shortDescription": "Ship it" },
                { "name": "off", "path": "/s/off/SKILL.md", "enabled": false, "description": "x" },
                { "name": "compact", "path": "/s/c/SKILL.md", "enabled": true, "description": "x" } ] } ] });
        let (commands, paths) = skills_from_list(Some(&listed));
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].description.as_deref(), Some("Ship it"));
        let c = skill_call("/deploy to prod", &paths).unwrap();
        assert_eq!(
            (c.name.as_str(), c.text.as_str()),
            ("deploy", "$deploy to prod")
        );
        assert!(skill_call("/nope", &paths).is_none());
        assert!(skill_call("deploy", &paths).is_none());
        assert!(skills_from_list(None).0.is_empty());
    }

    #[test]
    fn working_states() {
        for s in ["pendingInit", "running"] {
            assert!(sub_state_working(Some(s)), "{s}");
        }
        for s in [
            "completed",
            "errored",
            "shutdown",
            "interrupted",
            "notFound",
        ] {
            assert!(!sub_state_working(Some(s)), "{s}");
        }
        assert!(!sub_state_working(None));
    }

    #[test]
    fn parses_codex_rate_limits_from_multi_bucket_and_legacy_shapes() {
        let multi = json!({
            "rateLimits": {
                "primary": {"usedPercent": 10, "windowDurationMins": 300, "resetsAt": 1793218200},
                "planType": "plus"
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 1793218200},
                    "secondary": {"usedPercent": 18, "windowDurationMins": 10080, "resetsAt": 1793746800},
                    "planType": "pro"
                }
            }
        });
        let u = parse_codex_rate_limits(&multi).expect("multi bucket");
        assert!((u.primary.unwrap().used_percent - 42.0).abs() < 1e-6);
        assert!((u.secondary.unwrap().used_percent - 18.0).abs() < 1e-6);
        assert_eq!(u.plan.as_deref(), Some("pro"));

        let legacy = json!({
            "rateLimits": {
                "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1793218200}
            }
        });
        let u2 = parse_codex_rate_limits(&legacy).expect("legacy");
        assert!((u2.primary.unwrap().used_percent - 25.0).abs() < 1e-6);
        assert!(u2.secondary.is_none());
    }

    #[test]
    fn mcp_elicitation_approval_responses_match_codex_protocol() {
        let kind = PermKind::McpElicitation;
        assert_eq!(
            kind.response("accept"),
            json!({ "action": "accept", "content": {} })
        );
        assert_eq!(
            kind.response("acceptForSession"),
            json!({ "action": "accept", "content": {}, "_meta": { "persist": "session" } })
        );
        assert_eq!(
            kind.response("acceptAlways"),
            json!({ "action": "accept", "content": {}, "_meta": { "persist": "always" } })
        );
        assert_eq!(
            kind.response("decline"),
            json!({ "action": "decline", "content": null })
        );
        assert_eq!(
            kind.response("cancel"),
            json!({ "action": "cancel", "content": null })
        );
    }

    #[test]
    fn mcp_approval_options_follow_persist_metadata() {
        let ids = |meta: Value| -> Vec<String> {
            mcp_approval_options(&meta)
                .into_iter()
                .map(|o| o.id)
                .collect()
        };
        assert_eq!(
            ids(json!({ "persist": ["session", "always"] })),
            [
                "accept",
                "acceptForSession",
                "acceptAlways",
                "decline",
                "cancel"
            ]
        );
        assert_eq!(
            ids(json!({ "persist": "session" })),
            ["accept", "acceptForSession", "decline", "cancel"]
        );
        assert_eq!(
            ids(json!({ "persist": "always" })),
            ["accept", "acceptAlways", "decline", "cancel"]
        );
        assert_eq!(ids(json!({})), ["accept", "decline", "cancel"]);
    }

    #[test]
    fn mcp_approval_title_and_args_cover_codex_versions() {
        // Codex 0.172+: serverName + _meta.tool_name
        let p172 = json!({
            "serverName": "pinwright",
            "message": "Allow the pinwright MCP server to run tool \"system.identity\"?",
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": "system.identity",
                "tool_params": {}
            }
        });
        assert_eq!(
            mcp_approval_title(&p172, &p172["_meta"]),
            "Run pinwright \u{b7} system.identity"
        );
        assert_eq!(mcp_approval_args(&p172["_meta"]), None);

        // Connector source uses connector_name over codex_apps.
        let conn = json!({
            "serverName": "codex_apps",
            "_meta": {
                "connector_name": "Calendar",
                "tool_name": "create_event",
                "tool_params": { "title": "Standup" },
                "tool_params_display": [
                    { "name": "title", "display_name": "Event title", "value": "Standup" }
                ]
            }
        });
        assert_eq!(
            mcp_approval_title(&conn, &conn["_meta"]),
            "Run Calendar \u{b7} create_event"
        );
        let args = mcp_approval_args(&conn["_meta"]).expect("display args");
        assert!(args.contains("\"Event title\": \"Standup\""), "{args}");

        // Codex 0.166: no tool_name; falls back to message when tool_title is absent.
        let p166 = json!({
            "serverName": "pinwright",
            "message": "Allow the pinwright MCP server to run tool \"system.identity\"?",
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_params": { "level": "/Game/Main" }
            }
        });
        assert_eq!(
            mcp_approval_title(&p166, &p166["_meta"]),
            "Allow the pinwright MCP server to run tool \"system.identity\"?"
        );
        let args166 = mcp_approval_args(&p166["_meta"]).expect("raw params");
        assert!(args166.contains("\"level\": \"/Game/Main\""), "{args166}");
    }

    /// Only "/name" is a skill: a space after the slash, or a multi-byte character there,
    /// never corrupts the text or panics.
    #[test]
    fn a_skill_name_follows_the_slash_directly() {
        let paths: HashMap<String, String> = [
            ("deploy".to_string(), "/s/deploy/SKILL.md".to_string()),
            ("déploy".to_string(), "/s/d/SKILL.md".to_string()),
        ]
        .into();
        assert!(skill_call("/ deploy to prod", &paths).is_none());
        assert!(skill_call("/  déploy", &paths).is_none());
        let c = skill_call("  /déploy\tnow", &paths).unwrap();
        assert_eq!(
            (c.name.as_str(), c.text.as_str()),
            ("déploy", "$déploy\tnow")
        );
        assert_eq!(skill_call("/deploy", &paths).unwrap().text, "$deploy");
    }

    #[test]
    fn turn_errors_are_shown_without_credentials() {
        let key = ["sk-ant-api03-", "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"].concat();
        let msg = error_message(&json!({ "message": format!("bad key {key}") }));
        assert!(!msg.contains(&key), "{msg}");
        assert!(msg.contains("bad key"), "{msg}");
    }
}

#[cfg(test)]
mod question_tool_tests {
    use super::*;

    #[test]
    fn every_thread_may_ask_questions_outside_plan_mode() {
        let config = codex_config(&[]);
        assert_eq!(
            config["features.default_mode_request_user_input"],
            json!(true)
        );
        assert!(config.get("mcp_servers").is_none());
    }
}
