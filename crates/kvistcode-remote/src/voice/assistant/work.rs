//! The assistant's tools for the work itself: what changed, reviews and checks, handing
//! work over, helpers, automations, side questions, and the backlog and issues.
//! Arguments, schemas and labels first, then the executor (`impl KvistcodeTools`).
//!
//! As in `tools.rs`, nothing here merges, pushes, approves, deletes an agent or raises a
//! limit. Whatever starts an agent, spends money or sends text goes through `propose`.

use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

use kvistcode_core::auto_review::{
    format_findings_prompt, AutoReviewFinding, AutoReviewState, AutoReviewStatus,
};
use kvistcode_core::board::BoardCard;
use kvistcode_core::worktree_hooks::WorktreeSetupStatus;
use kvistcode_core::{
    now_ms, Agent, CreateAgentRequest, Provider, Schedule, SideChatEntry, SideChatStatus,
    VoiceAgentMode,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::git_review::{self, looks_like_secret, ChangeStatus};
use crate::github_work::{self, IssueList};
use crate::pr_status;

use super::host::{
    ago, done, fail, failed, ok, pick_start, propose, provider_label, start_waits, KvistcodeTools,
    ASSISTANT_AGENT_MODE,
};
use super::session::{ToolOutcome, TOOL_TIMEOUT};
use super::tools::{
    self, basename, clean, project_key, wrap_ambiguous, AgentRef, Listing, NumberError, Resolved,
    MAX_PROMPT_CHARS,
};
use super::undo::{sent_key, Undo};

/// Reading a diff may take this long.
const DIFF_DEADLINE: Duration = Duration::from_secs(10);
/// GitHub gets this long in `list_work`; the backlog is given without it after that.
const ISSUES_DEADLINE: Duration = Duration::from_secs(12);
/// For tools that fetch logs, copy a workspace or summarise a conversation first.
const SLOW_TOOL: Duration = Duration::from_secs(120);
/// How long a review is watched for its result, and how often it is looked at.
const REVIEW_WATCH: Duration = Duration::from_secs(30 * 60);
const REVIEW_LOOK: Duration = Duration::from_secs(3);

const MAX_FILES: usize = 15;
const MAX_FINDINGS: usize = 5;
const MAX_WORK_ITEMS: usize = 10;
const MAX_AUTOMATIONS: usize = 20;
const MAX_QUESTION_CHARS: usize = 1000;
/// `board.rs` refuses longer titles.
const MAX_CARD_TITLE: usize = 200;
/// Longest text sent or shown whole (an issue, a card's notes, trimmed logs).
const MAX_SENT_CHARS: usize = 60_000;
/// Room for a file's hunks in one answer, as JSON (the whole answer: `MAX_RESULT_CHARS`).
const PATCH_BUDGET: usize = 4500;
/// One string of an answer (`wrap_data` cuts at 600).
const PIECE_CHARS: usize = 560;
/// Longest line shown of a patch.
const LINE_CHARS: usize = 240;
/// A file's patch is read up to here.
const MAX_SECTION_BYTES: usize = 256 * 1024;

/// The app's own second-opinion request (AgentDialogs.tsx), kept to reading.
const REVIEW_INSTRUCTION: &str = "Review the work so far and give a critical second opinion: \
bugs, risks, simpler alternatives. Do not change files.";
/// An agent came to a limit while the card was up.
const AT_LIMIT: &str =
    "The agent stopped at a spending limit. Only the user can let it go on, on screen.";
const CONTINUE_INSTRUCTION: &str = "Continue the work where the previous agent left off.";

/// What these tools remember between calls (in `HostMemory`).
#[derive(Default)]
pub struct WorkMemory {
    /// Ids of the last `list_automations`.
    automations: Listing,
    /// Ids of the backlog cards of the last `list_work`.
    cards: Listing,
    /// By agent: the review findings the user was last told.
    findings: HashMap<String, ToldFindings>,
}

/// What "finding 2" means. Every review calls its findings `finding-1`, `finding-2`…, so the
/// ids only hold for the review they came from.
struct ToldFindings {
    checked_at: i64,
    ids: Listing,
}

// ---- arguments -----------------------------------------------------------------------

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum FollowUp {
    FailingChecks,
    ReviewComments,
    ReviewFindings,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum WorkSource {
    All,
    Issues,
    Backlog,
}

/// An empty `agent` is the one on screen.
#[derive(Debug, PartialEq)]
pub enum WorkCall {
    GetChanges {
        agent: String,
        last_turn: bool,
        file: Option<String>,
    },
    FollowUpOn {
        agent: String,
        what: FollowUp,
        /// Numbers of review findings; empty means all.
        which: Vec<usize>,
    },
    RunReview {
        agent: String,
    },
    WorktreeSetup {
        agent: String,
        retry: bool,
    },
    HandOff {
        agent: String,
        review: bool,
        provider: Option<String>,
        account: Option<String>,
        instruction: Option<String>,
    },
    StartHelper {
        agent: String,
        prompt: String,
    },
    ListAutomations,
    RunAutomation {
        automation: String,
    },
    SetAutomation {
        automation: String,
        enabled: bool,
    },
    AskAboutWork {
        agent: String,
        question: String,
    },
    ListWork {
        project: Option<String>,
        source: WorkSource,
    },
    AddToBacklog {
        project: Option<String>,
        title: String,
        notes: String,
    },
    StartFromWork {
        project: Option<String>,
        item: WorkItem,
        provider: Option<String>,
        account: Option<String>,
    },
}

#[derive(Debug, PartialEq, Clone)]
pub enum WorkItem {
    /// GitHub's number.
    Issue(u64),
    /// A number from `list_work`, or part of the card's title.
    Card(String),
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Args {
    agent: Option<String>,
    scope: Option<String>,
    file: Option<String>,
    what: Option<String>,
    which: Value,
    action: Option<String>,
    kind: Option<String>,
    provider: Option<String>,
    account: Option<String>,
    instruction: Option<String>,
    prompt: Option<String>,
    automation: Value,
    enabled: Option<bool>,
    question: Option<String>,
    project: Option<String>,
    source: Option<String>,
    title: Option<String>,
    notes: Option<String>,
    issue: Value,
    card: Value,
}

fn given(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn need(v: Option<String>, name: &str) -> Result<String, String> {
    given(v).ok_or_else(|| format!("missing required argument \"{name}\""))
}

/// A string argument the model may also give as a bare number.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => given(Some(s.clone())),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn number_of(v: &Value) -> Option<u64> {
    text_of(v)?.trim_start_matches('#').parse().ok()
}

/// The call `name` means, or `None` when it isn't one of these tools.
pub fn parse(name: &str, arguments: &str) -> Option<Result<WorkCall, String>> {
    working_label(name)?;
    Some(parse_known(name, arguments))
}

fn parse_known(name: &str, arguments: &str) -> Result<WorkCall, String> {
    let raw = match arguments.trim() {
        "" => "{}",
        other => other,
    };
    let a: Args = serde_json::from_str(raw).map_err(|e| format!("invalid arguments: {e}"))?;
    let agent = given(a.agent).unwrap_or_default();
    let provider = given(a.provider);
    if let Some(p) = &provider {
        if Provider::parse(p).is_none() {
            return Err(format!("unknown provider \"{p}\""));
        }
    }
    let account = given(a.account);
    Ok(match name {
        "get_changes" => WorkCall::GetChanges {
            agent,
            last_turn: match a.scope.as_deref() {
                None | Some("" | "all") => false,
                Some("last_turn") => true,
                Some(_) => return Err("scope must be all or last_turn".into()),
            },
            file: given(a.file),
        },
        "follow_up_on" => {
            let what = match need(a.what, "what")?.as_str() {
                "failing_checks" => FollowUp::FailingChecks,
                "review_comments" => FollowUp::ReviewComments,
                "review_findings" => FollowUp::ReviewFindings,
                _ => {
                    return Err(
                        "what must be failing_checks, review_comments or review_findings".into(),
                    )
                }
            };
            let which = match &a.which {
                Value::Null => Vec::new(),
                Value::Array(list) => list
                    .iter()
                    .map(|v| number_of(v).map(|n| n as usize))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("which must be a list of numbers")?,
                one => vec![number_of(one).ok_or("which must be a list of numbers")? as usize],
            };
            WorkCall::FollowUpOn { agent, what, which }
        }
        "run_review" => WorkCall::RunReview { agent },
        "worktree_setup" => WorkCall::WorktreeSetup {
            agent,
            retry: match need(a.action, "action")?.as_str() {
                "retry" => true,
                "skip" => false,
                _ => return Err("action must be retry or skip".into()),
            },
        },
        "hand_off" => WorkCall::HandOff {
            agent,
            review: match need(a.kind, "kind")?.as_str() {
                "review" => true,
                "continue" => false,
                _ => return Err("kind must be continue or review".into()),
            },
            provider,
            account,
            instruction: given(a.instruction),
        },
        "start_helper" => WorkCall::StartHelper {
            agent,
            prompt: need(a.prompt, "prompt")?,
        },
        "list_automations" => WorkCall::ListAutomations,
        "run_automation" => WorkCall::RunAutomation {
            automation: need(text_of(&a.automation), "automation")?,
        },
        "set_automation" => WorkCall::SetAutomation {
            automation: need(text_of(&a.automation), "automation")?,
            enabled: a.enabled.ok_or("missing required argument \"enabled\"")?,
        },
        "ask_about_work" => WorkCall::AskAboutWork {
            agent,
            question: need(a.question, "question")?,
        },
        "list_work" => WorkCall::ListWork {
            project: given(a.project),
            source: match a.source.as_deref() {
                None | Some("" | "all") => WorkSource::All,
                Some("issues") => WorkSource::Issues,
                Some("backlog") => WorkSource::Backlog,
                Some(_) => return Err("source must be all, issues or backlog".into()),
            },
        },
        "add_to_backlog" => WorkCall::AddToBacklog {
            project: given(a.project),
            title: need(a.title, "title")?,
            notes: given(a.notes).unwrap_or_default(),
        },
        "start_from_work" => WorkCall::StartFromWork {
            project: given(a.project),
            item: match (&a.issue, text_of(&a.card)) {
                (Value::Null, Some(card)) => WorkItem::Card(card),
                (issue, None) if !issue.is_null() => {
                    WorkItem::Issue(number_of(issue).ok_or("issue must be a GitHub issue number")?)
                }
                _ => return Err("give either issue or card".into()),
            },
            provider,
            account,
        },
        other => return Err(format!("unknown tool \"{other}\"")),
    })
}

/// What the panel shows while one of these tools runs; `None` for other tools.
pub fn working_label(name: &str) -> Option<&'static str> {
    Some(match name {
        "get_changes" => "Reading the changes",
        "follow_up_on" => "Collecting what to send",
        "run_review" => "Starting a review",
        "worktree_setup" => "Working on the setup",
        "hand_off" => "Handing over the work",
        "start_helper" => "Starting a helper",
        "list_automations" => "Looking at your automations",
        "run_automation" => "Starting an automation",
        "set_automation" => "Changing an automation",
        "ask_about_work" => "Asking about the work",
        "list_work" => "Looking at issues and the backlog",
        "add_to_backlog" => "Adding to the backlog",
        "start_from_work" => "Starting an agent",
        _ => return None,
    })
}

/// How long one of these tools may take; `None` for other tools.
pub fn timeout(name: &str) -> Option<Duration> {
    working_label(name)?;
    Some(match name {
        "follow_up_on" | "run_review" | "hand_off" | "start_helper" | "run_automation"
        | "start_from_work" => SLOW_TOOL,
        _ => TOOL_TIMEOUT,
    })
}

/// Sent with every session, so the descriptions are short.
pub fn schemas() -> Vec<Value> {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type": "function", "name": name, "description": description,
            "parameters": { "type": "object", "properties": properties, "required": required,
                            "additionalProperties": false }
        })
    };
    let agent = json!({ "type": "string", "description": "Agent number, id or part of its title. Leave out for the one on screen." });
    let project = json!({ "type": "string", "description": "Project number or name. Leave out for the one on screen." });
    let automation =
        json!({ "type": "string", "description": "Number from list_automations, or its name." });
    let provider = json!({ "type": "string", "enum": ["claude", "codex", "grok", "opencode", "cursor", "gemini", "local", "custom"] });
    let account = json!({ "type": "string", "description": "Part of the account's name, only if the user names one." });
    vec![
        tool(
            "get_changes",
            "What an agent changed in the code: files with added and deleted lines, or with file the changes inside that file.",
            json!({ "agent": agent,
                    "scope": { "type": "string", "enum": ["all", "last_turn"], "description": "Default all." },
                    "file": { "type": "string", "description": "Name or path of one changed file." } }),
            &[],
        ),
        tool(
            "follow_up_on",
            "Send an agent what it has to fix: failing checks (with logs) or review comments of its pull request, or findings of Kvistcode's review. Kvistcode writes the message.",
            json!({ "agent": agent,
                    "what": { "type": "string", "enum": ["failing_checks", "review_comments", "review_findings"] },
                    "which": { "type": "array", "items": { "type": "integer" }, "description": "Only for review_findings: their numbers from the last get_agent. Leave out for all." } }),
            &["what"],
        ),
        tool(
            "run_review",
            "Have another model review an agent's changes. Costs money and takes minutes; the result comes by itself.",
            json!({ "agent": agent }),
            &[],
        ),
        tool(
            "worktree_setup",
            "Retry an agent's failed worktree setup, or skip it and start without it. A setup script that waits for approval is answered on screen only.",
            json!({ "agent": agent, "action": { "type": "string", "enum": ["retry", "skip"] } }),
            &["action"],
        ),
        tool(
            "hand_off",
            "Start another agent in the same folder that takes over an agent's work (continue) or gives a second opinion on it (review).",
            json!({ "agent": agent,
                    "kind": { "type": "string", "enum": ["continue", "review"] },
                    "provider": provider, "account": account,
                    "instruction": { "type": "string", "description": "What it should do, if the user said." } }),
            &["kind"],
        ),
        tool(
            "start_helper",
            "Start a helper for part of an agent's work. It works on a copy; its changes are merged into that agent's folder.",
            json!({ "agent": agent, "prompt": { "type": "string" } }),
            &["prompt"],
        ),
        tool(
            "list_automations",
            "The user's automations (scheduled agents): number, when they run, on or off, last run and its error.",
            json!({}),
            &[],
        ),
        tool(
            "run_automation",
            "Run an automation now.",
            json!({ "automation": automation }),
            &["automation"],
        ),
        tool(
            "set_automation",
            "Pause (enabled false) or resume an automation.",
            json!({ "automation": automation, "enabled": { "type": "boolean" } }),
            &["automation", "enabled"],
        ),
        tool(
            "ask_about_work",
            "Ask a question about an agent's work without disturbing it. Read only, never for orders. The answer comes later by itself. Try get_agent and get_changes first.",
            json!({ "agent": agent, "question": { "type": "string" } }),
            &["question"],
        ),
        tool(
            "list_work",
            "What there is to do in a project: backlog cards and open GitHub issues (titles only).",
            json!({ "project": project,
                    "source": { "type": "string", "enum": ["all", "issues", "backlog"], "description": "Default all." } }),
            &[],
        ),
        tool(
            "add_to_backlog",
            "Put an idea or task on a project's backlog for later. Starts nothing.",
            json!({ "project": project, "title": { "type": "string" }, "notes": { "type": "string" } }),
            &["title"],
        ),
        tool(
            "start_from_work",
            "Start an agent on a GitHub issue or a backlog card. Give one of issue and card.",
            json!({ "project": project,
                    "issue": { "type": "integer", "description": "GitHub issue number." },
                    "card": { "type": "string", "description": "Card number from list_work, or part of its title." },
                    "provider": provider, "account": account }),
            &[],
        ),
    ]
}

// ---- changes -------------------------------------------------------------------------

struct FileRow {
    path: String,
    status: &'static str,
    additions: i64,
    deletions: i64,
}

struct Changes {
    files: Vec<FileRow>,
    patch: String,
    truncated: bool,
    uncommitted: Option<i64>,
}

/// What makes a changed file worth a mention.
fn mark(path: &str) -> Option<&'static str> {
    let lower = path.to_lowercase();
    let name = basename(&lower);
    let within = |dirs: &[&str]| lower.split('/').rev().skip(1).any(|d| dirs.contains(&d));
    if looks_like_secret(path) {
        return Some("may hold secrets");
    }
    if lower.starts_with(".github/workflows/")
        || within(&[".circleci", ".buildkite"])
        || matches!(
            name.as_str(),
            ".gitlab-ci.yml" | "jenkinsfile" | "azure-pipelines.yml" | ".travis.yml"
        )
    {
        return Some("CI config");
    }
    if within(&["migrations", "migration", "migrate"]) {
        return Some("database migration");
    }
    if matches!(
        name.as_str(),
        "package.json"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "bun.lock"
            | "cargo.toml"
            | "cargo.lock"
            | "go.mod"
            | "go.sum"
            | "pyproject.toml"
            | "poetry.lock"
            | "uv.lock"
            | "pipfile"
            | "pipfile.lock"
            | "gemfile"
            | "gemfile.lock"
            | "composer.json"
            | "composer.lock"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
    ) || (name.starts_with("requirements") && name.ends_with(".txt"))
    {
        return Some("dependencies");
    }
    if within(&["test", "tests", "__tests__", "spec", "e2e"])
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.contains("_tests.")
        || name.starts_with("test_")
    {
        return Some("tests");
    }
    None
}

/// The answer without `file`: totals and the biggest files.
fn changes_json(title: &str, last_turn: bool, c: &mut Changes) -> Value {
    c.files
        .sort_by_key(|f| std::cmp::Reverse(f.additions + f.deletions));
    let mut notable = std::collections::BTreeMap::new();
    for m in c.files.iter().filter_map(|f| mark(&f.path)) {
        *notable.entry(m).or_insert(0usize) += 1;
    }
    let files: Vec<Value> = c
        .files
        .iter()
        .take(MAX_FILES)
        .map(|f| {
            let mut row = json!({ "path": clean(&f.path, 160), "status": f.status,
                                  "added": f.additions, "deleted": f.deletions });
            if let Some(m) = mark(&f.path) {
                row["mark"] = m.into();
            }
            row
        })
        .collect();
    json!({
        "agent": clean(title, 80),
        "scope": if last_turn { "last_turn" } else { "all" },
        "fileCount": c.files.len(),
        "linesAdded": c.files.iter().map(|f| f.additions).sum::<i64>(),
        "linesDeleted": c.files.iter().map(|f| f.deletions).sum::<i64>(),
        "uncommittedFiles": c.uncommitted,
        "notable": notable,
        "files": files,
        "moreFiles": c.files.len().saturating_sub(MAX_FILES),
    })
}

/// The part of `patch` about `path`. Content lines never start with "diff --git": they
/// have a leading ' ', '+' or '-'.
fn section_for<'a>(patch: &'a str, path: &str) -> Option<&'a str> {
    let mut starts: Vec<usize> = patch
        .match_indices("diff --git ")
        .map(|(i, _)| i)
        .filter(|i| *i == 0 || patch.as_bytes()[i - 1] == b'\n')
        .collect();
    starts.push(patch.len());
    let sections = || starts.windows(2).map(|w| &patch[w[0]..w[1]]);
    let header = |s: &'a str| s.lines().next().unwrap_or_default();
    let exact = format!("diff --git a/{path} b/{path}");
    let renamed = format!(" b/{path}");
    sections()
        .find(|s| header(s) == exact)
        .or_else(|| sections().find(|s| header(s).ends_with(&renamed)))
}

struct Hunks {
    /// Strings of at most [`PIECE_CHARS`], in order.
    pieces: Vec<String>,
    shown: usize,
    total: usize,
    /// The first hunk alone was too long.
    partial: bool,
}

/// A file's hunks as far as they fit, whole ones only (except when the first is too long).
/// Secrets go before anything is cut, so a cut can't leave half of one behind.
fn hunks_of(section: &str) -> Hunks {
    let mut end = section.len().min(MAX_SECTION_BYTES);
    while !section.is_char_boundary(end) {
        end -= 1;
    }
    let text = clean(&section[..end], usize::MAX);
    let mut hunks: Vec<Vec<String>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("@@ ") {
            hunks.push(Vec::new());
        }
        // Everything before the first hunk is git's own header.
        if let Some(h) = hunks.last_mut() {
            let mut shown: String = line.chars().take(LINE_CHARS).collect();
            if line.chars().count() > LINE_CHARS {
                shown.push('…');
            }
            h.push(shown);
        }
    }
    // As it will be counted: escaped, plus its line break ("\n").
    let cost = |line: &String| json!(line).to_string().chars().count();
    let total = hunks.len();
    let (mut lines, mut used, mut shown, mut partial) = (Vec::new(), 0, 0, false);
    for hunk in hunks {
        let size: usize = hunk.iter().map(cost).sum();
        if used + size <= PATCH_BUDGET {
            used += size;
            shown += 1;
            lines.extend(hunk);
            continue;
        }
        if shown == 0 {
            partial = true;
            for line in hunk {
                used += cost(&line);
                if used > PATCH_BUDGET {
                    break;
                }
                lines.push(line);
            }
        }
        break;
    }
    let mut pieces: Vec<String> = Vec::new();
    for line in lines {
        match pieces.last_mut() {
            Some(p) if p.chars().count() + line.chars().count() < PIECE_CHARS => {
                p.push('\n');
                p.push_str(&line);
            }
            _ => pieces.push(line),
        }
    }
    Hunks {
        pieces,
        shown,
        total,
        partial,
    }
}

/// The changed file a spoken name means.
fn find_file(files: &[FileRow], query: &str) -> Result<usize, Box<ToolOutcome>> {
    let q = query.trim().trim_start_matches("./");
    let at = |p: &str| files.iter().position(|f| f.path == p);
    if let Some(i) = at(q) {
        return Ok(i);
    }
    let names: Vec<String> = files.iter().map(|f| basename(&f.path)).collect();
    let refs: Vec<AgentRef> = files
        .iter()
        .zip(&names)
        .map(|(f, name)| AgentRef {
            id: &f.path,
            title: name,
            project: &f.path,
        })
        .collect();
    match tools::resolve_agent(&refs, q, false) {
        Resolved::One(p) => at(&p).ok_or_else(|| Box::new(fail("That file isn't there."))),
        Resolved::Ambiguous(c) => Err(ambiguous("changed files", &c)),
        Resolved::None => Err(Box::new(fail(
            "No changed file has that name. Call get_changes without file to see them.",
        ))),
    }
}

/// The answer for one file.
fn file_json(c: &Changes, file: &FileRow) -> Result<Value, &'static str> {
    const SECRET: &str =
        "That file may hold secrets, so its contents are never read out. The user can see it on the review screen.";
    if looks_like_secret(&file.path) {
        return Err(SECRET);
    }
    let mut out = json!({ "path": clean(&file.path, 160), "status": file.status,
                          "added": file.additions, "deleted": file.deletions });
    let Some(section) = section_for(&c.patch, &file.path) else {
        out["note"] = if c.truncated {
            "The changes are too large to include this file."
        } else {
            "There is no text to show for this file."
        }
        .into();
        return Ok(out);
    };
    // Moved from a name that says it holds secrets: its lines are still those.
    let old_name = section
        .lines()
        .take_while(|l| !l.starts_with("@@ "))
        .find_map(|l| {
            l.strip_prefix("rename from ")
                .or(l.strip_prefix("copy from "))
        });
    if old_name.is_some_and(looks_like_secret) {
        return Err(SECRET);
    }
    let h = hunks_of(section);
    if h.total == 0 {
        out["note"] = "There is no text to show for this file.".into();
        return Ok(out);
    }
    out["cutShort"] = (h.partial || h.shown < h.total).into();
    out["partsShown"] = format!("{} of {}", h.shown.max(1), h.total).into();
    out["diff"] = h.pieces.into();
    Ok(out)
}

// ---- reviews -------------------------------------------------------------------------

/// The state of Kvistcode's review of the agent's changes.
fn review_json(agent: &Agent) -> Option<Value> {
    let s = agent.auto_review_state.as_ref()?;
    let findings: Vec<Value> = s
        .findings
        .iter()
        .take(MAX_FINDINGS)
        .enumerate()
        .map(|(i, f)| {
            json!({ "number": i + 1, "severity": f.severity.as_str(),
                    "title": clean(&f.title, 120), "file": clean(&f.path, 120) })
        })
        .collect();
    Some(json!({
        "status": s.status,
        "by": s.reviewer_provider.as_str(),
        "when": ago(now_ms(), s.checked_at),
        "summary": clean(&s.summary, 300),
        "error": s.error.as_deref().map(|e| clean(e, 200)),
        "findingCount": s.findings.len(),
        "findings": findings,
    }))
}

/// What a finished review found, in a few plain lines. `None` while it runs.
fn review_result(agent: &Agent) -> Option<Result<String, String>> {
    let s = agent.auto_review_state.as_ref()?;
    match s.status {
        AutoReviewStatus::Running => None,
        AutoReviewStatus::Failed => Some(Err(s
            .error
            .clone()
            .unwrap_or_else(|| "The review failed.".into()))),
        _ => {
            let mut text = s.summary.clone();
            for (i, f) in s.findings.iter().take(MAX_FINDINGS).enumerate() {
                text.push_str(&format!(
                    "\n{}. {}: {}",
                    i + 1,
                    f.severity.as_str(),
                    clean(&f.title, 120)
                ));
            }
            if s.findings.len() > MAX_FINDINGS {
                text.push_str(&format!("\nand {} more", s.findings.len() - MAX_FINDINGS));
            }
            Some(Ok(text))
        }
    }
}

/// The findings numbered `which` (all when empty). A number means what the user was `told`,
/// not a place in the list as it is now: findings that were sent leave it.
fn pick_findings(
    state: &AutoReviewState,
    which: &[usize],
    told: Option<&ToldFindings>,
    now: Instant,
) -> Result<Vec<AutoReviewFinding>, String> {
    if state.findings.is_empty() {
        return Err("That agent has no open review findings.".into());
    }
    if which.is_empty() {
        return Ok(state.findings.clone());
    }
    let told = told.ok_or("Call get_agent first, then use the numbers of its findings.")?;
    if told.checked_at != state.checked_at {
        return Err("There was a new review since, so those numbers are old. Call get_agent to see its findings. Nothing was sent.".into());
    }
    let mut out: Vec<AutoReviewFinding> = Vec::new();
    for n in which {
        let id = told.ids.get(*n, now).map_err(|e| match e {
            NumberError::OutOfRange(len) => {
                format!(
                    "There is no finding number {n}: there were {len}. Call get_agent to see them."
                )
            }
            _ => "The finding numbers are old. Call get_agent and use its numbers.".into(),
        })?;
        let f = state.findings.iter().find(|f| f.id == id).ok_or_else(|| {
            format!("Finding number {n} is no longer open: it was already sent or dismissed. Nothing was sent. get_agent shows what is left, with new numbers.")
        })?;
        if !out.iter().any(|x| x.id == f.id) {
            out.push(f.clone());
        }
    }
    Ok(out)
}

// ---- automations ---------------------------------------------------------------------

/// "Every day at 02:00", "Weekdays, every 2 hours from 08:30" (as the Automations screen says it).
fn when_words(s: &Schedule) -> String {
    const LONG: [&str; 7] = [
        "Sundays",
        "Mondays",
        "Tuesdays",
        "Wednesdays",
        "Thursdays",
        "Fridays",
        "Saturdays",
    ];
    let mut days: Vec<u8> = s.days.iter().copied().filter(|d| *d <= 6).collect();
    // The week starts on Monday.
    days.sort_unstable_by_key(|d| (d + 6) % 7);
    days.dedup();
    let when = match days.as_slice() {
        [] | [1, 2, 3, 4, 5, 6, 0] => None,
        [1, 2, 3, 4, 5] => Some("Weekdays".to_string()),
        [6, 0] => Some("Weekends".to_string()),
        some => Some(
            some.iter()
                .map(|d| LONG[*d as usize])
                .collect::<Vec<_>>()
                .join(", "),
        ),
    };
    match (s.every_hours, when) {
        (Some(1), None) => format!("Every hour from {}", s.time),
        (Some(h), None) => format!("Every {h} hours from {}", s.time),
        (Some(1), Some(w)) => format!("{w}, every hour from {}", s.time),
        (Some(h), Some(w)) => format!("{w}, every {h} hours from {}", s.time),
        (None, None) => format!("Every day at {}", s.time),
        (None, Some(w)) => format!("{w} at {}", s.time),
    }
}

/// How the agents of an automation handle approvals.
fn approval_words(mode: Option<&str>) -> &'static str {
    match mode {
        Some("ask") => "asks before acting",
        Some("auto") => "acts without asking",
        _ => "your default for new agents",
    }
}

/// The mode of a helper: the main agent's own or that of new agents, whichever is stricter.
/// `ask` is the user's setting for agents started by voice, `default` for all new ones.
fn helper_mode(main: Option<&str>, ask: bool, default: &str) -> &'static str {
    let asks = |m: &str| !matches!(m, "auto" | "full");
    if ask || asks(default) || asks(main.unwrap_or(default)) {
        "ask"
    } else {
        "auto"
    }
}

// ---- issues and backlog --------------------------------------------------------------

/// Titles only: issue text is written by strangers.
fn work_json(
    project: &str,
    cards: Option<&[BoardCard]>,
    issues: Option<Result<IssueList, String>>,
) -> Value {
    let mut out = json!({ "project": basename(project) });
    if let Some(cards) = cards {
        out["backlog"] = cards
            .iter()
            .take(MAX_WORK_ITEMS)
            .enumerate()
            .map(|(i, c)| {
                json!({ "card": i + 1, "title": clean(&c.title, 120), "hasNotes": !c.notes.is_empty() })
            })
            .collect();
        out["moreCards"] = cards.len().saturating_sub(MAX_WORK_ITEMS).into();
    }
    match issues {
        Some(Ok(list)) => {
            out["moreIssues"] = (list.truncated || list.issues.len() > MAX_WORK_ITEMS).into();
            out["issues"] = list
                .issues
                .iter()
                .take(MAX_WORK_ITEMS)
                .map(|i| {
                    let labels: Vec<String> = i
                        .labels
                        .iter()
                        .take(3)
                        .map(|l| clean(&l.name, 30))
                        .collect();
                    json!({ "issue": i.number, "title": clean(&i.title, 120), "labels": labels })
                })
                .collect();
        }
        Some(Err(e)) => out["issuesUnavailable"] = clean(&e, 200).into(),
        None => {}
    }
    out
}

/// The task a card stands for, as the board starts it (Board.tsx `cardPrompt`).
fn card_prompt(c: &BoardCard) -> String {
    if c.notes.is_empty() {
        c.title.clone()
    } else {
        format!("{}\n\n{}", c.title, c.notes)
    }
}

// ---- outcomes ------------------------------------------------------------------------

fn ambiguous(what: &str, candidates: &[tools::Candidate]) -> Box<ToolOutcome> {
    Box::new(ToolOutcome {
        output: wrap_ambiguous(what, candidates),
        action: None,
        pending: None,
    })
}

/// Adds the whole text that was sent, for the panel to unfold.
fn with_detail(mut o: ToolOutcome, text: &str) -> ToolOutcome {
    if let Some(a) = &mut o.action {
        a.detail = Some(clean(text, MAX_SENT_CHARS));
    }
    o
}

/// A refusal of `cannot_send`, in the action log as what was asked for.
fn of_kind(mut o: ToolOutcome, kind: &str) -> ToolOutcome {
    if let Some(a) = &mut o.action {
        a.kind = kind.into();
    }
    o
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("the {one}")
    } else {
        format!("the {n} {one}s")
    }
}

/// An agent about to be started, for `propose_start`.
struct NewAgent {
    kind: &'static str,
    /// Tells a repeat from a new request.
    key: String,
    /// The card's line.
    summary: String,
    /// Begins the line in the action log.
    log: String,
    /// The full text sent.
    detail: String,
    /// The backlog card that becomes the agent.
    card: Option<BoardCard>,
}

impl KvistcodeTools {
    pub(super) async fn run_work(&self, call: WorkCall) -> ToolOutcome {
        let out = match call {
            WorkCall::GetChanges {
                agent,
                last_turn,
                file,
            } => self.get_changes(&agent, last_turn, file.as_deref()).await,
            WorkCall::FollowUpOn { agent, what, which } => {
                self.follow_up_on(&agent, what, &which).await
            }
            WorkCall::RunReview { agent } => self.run_review(&agent),
            WorkCall::WorktreeSetup { agent, retry } => self.worktree_setup(&agent, retry),
            WorkCall::HandOff {
                agent,
                review,
                provider,
                account,
                instruction,
            } => self.hand_off(&agent, review, provider, account, instruction),
            WorkCall::StartHelper { agent, prompt } => self.start_helper(&agent, &prompt),
            WorkCall::ListAutomations => self.list_automations(),
            WorkCall::RunAutomation { automation } => self.run_automation(&automation),
            WorkCall::SetAutomation {
                automation,
                enabled,
            } => self.set_automation(&automation, enabled),
            WorkCall::AskAboutWork { agent, question } => {
                self.ask_about_work(&agent, &question).await
            }
            WorkCall::ListWork { project, source } => {
                self.list_work(project.as_deref(), source).await
            }
            WorkCall::AddToBacklog {
                project,
                title,
                notes,
            } => {
                self.add_to_backlog(project.as_deref(), &title, &notes)
                    .await
            }
            WorkCall::StartFromWork {
                project,
                item,
                provider,
                account,
            } => {
                self.start_from_work(project.as_deref(), item, provider, account)
                    .await
            }
        };
        out.unwrap_or_else(|o| *o)
    }

    /// Permission mode of an agent the assistant starts, from the user's setting.
    fn new_agent_mode(&self) -> Option<String> {
        let mode = self
            .core
            .settings()
            .map(|s| s.voice_assistant.agent_mode)
            .unwrap_or_default();
        (mode == VoiceAgentMode::Ask).then(|| ASSISTANT_AGENT_MODE.to_string())
    }

    /// A card for something that starts an agent, and what follows once it is confirmed.
    fn propose_start(
        &self,
        what: NewAgent,
        start: impl Future<Output = anyhow::Result<Agent>> + Send + 'static,
    ) -> ToolOutcome {
        let NewAgent {
            kind,
            key,
            summary,
            log,
            detail,
            card,
        } = what;
        let key = format!("{kind}\u{0}{key}");
        if let Some(existing) = self.duplicate(&key) {
            return existing;
        }
        let host = self.clone();
        propose(
            kind,
            summary,
            Box::pin(async move {
                let starting = match host.claim_start(&key) {
                    Ok(claim) => claim,
                    Err(existing) => return *existing,
                };
                // On its own, as in `start_agent`: an answer that comes too late still starts
                // one agent, and a retry finds it.
                let (memory, core) = (host.memory.clone(), host.core.clone());
                let made = tokio::spawn(async move {
                    let agent = start.await?;
                    // As on the board. Only now that the agent exists.
                    let card = card.filter(|c| match core.delete_board_card(&c.id) {
                        Ok(()) => true,
                        Err(e) => {
                            tracing::warn!("could not take the card off the board: {e:#}");
                            false
                        }
                    });
                    memory
                        .recent
                        .lock()
                        .push((key, Instant::now(), agent.id.clone()));
                    memory.mark_mine(&agent.id);
                    drop(starting);
                    anyhow::Ok((agent, card))
                })
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("something went wrong")));
                let (agent, card) = match made {
                    Ok((a, card)) => (host.settled_start(a, false).await, card),
                    Err(e) => {
                        return failed(
                            kind,
                            "Couldn't start the agent".into(),
                            &format!("Couldn't start the agent: {e:#}"),
                            None,
                        )
                        .with_more(&detail)
                    }
                };
                let out = done(
                    json!({ "started": agent.worktree_setup.is_none() && agent.budget_hold.is_none(),
                            "waitsFor": start_waits(&agent),
                            "id": agent.id, "title": agent.title,
                            "provider": agent.provider.as_str(),
                            "project": basename(&agent.project_path) }),
                    kind,
                    format!("{log}: '{}'", clean(&agent.title, 60)),
                    Some(agent.id.clone()),
                );
                let agent_id = agent.id;
                let how = match card {
                    Some(card) => Undo::StartedFromCard { agent_id, card },
                    None => Undo::Started { agent_id },
                };
                host.undoable(with_detail(out, &detail), how)
            }),
        )
    }

    async fn get_changes(
        &self,
        query: &str,
        last_turn: bool,
        file: Option<&str>,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let agent = self.resolve_to_read(query)?;
        let read = async {
            let mut changes = self.read_changes(&agent, last_turn).await?;
            if changes.files.is_empty() {
                return Ok(ok(json!({
                    "agent": agent.title, "fileCount": 0,
                    "note": if last_turn { "The last turn changed no files." } else { "No files are changed." }
                })));
            }
            let Some(q) = file else {
                return Ok(ok(changes_json(&agent.title, last_turn, &mut changes)));
            };
            let i = match find_file(&changes.files, q) {
                Ok(i) => i,
                Err(o) => return Ok(*o),
            };
            // A patch can be megabytes: searched and redacted off the async threads.
            let answer =
                tokio::task::spawn_blocking(move || file_json(&changes, &changes.files[i])).await?;
            Ok(answer.map_or_else(fail, ok))
        };
        let out: anyhow::Result<ToolOutcome> = tokio::time::timeout(DIFF_DEADLINE, read)
            .await
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "it took too long. The user can look at them on the review screen"
                ))
            });
        Ok(out.unwrap_or_else(|e| fail(&format!("Couldn't read the changes: {e:#}"))))
    }

    async fn read_changes(&self, agent: &Agent, last_turn: bool) -> anyhow::Result<Changes> {
        if !last_turn {
            let d = git_review::get_diff(agent).await?;
            return Ok(Changes {
                files: d
                    .files
                    .into_iter()
                    .map(|f| FileRow {
                        path: f.path,
                        status: match f.status {
                            ChangeStatus::Added => "added",
                            ChangeStatus::Modified => "modified",
                            ChangeStatus::Deleted => "deleted",
                            ChangeStatus::Renamed => "renamed",
                        },
                        additions: f.additions,
                        deletions: f.deletions,
                    })
                    .collect(),
                patch: d.patch,
                truncated: d.truncated,
                uncommitted: Some(d.uncommitted),
            });
        }
        let list = self.core.list_checkpoints(&agent.id).await?;
        let last = list
            .checkpoints
            .iter()
            .filter(|c| c.kind == "turn")
            .max_by_key(|c| c.seq)
            .ok_or_else(|| anyhow::anyhow!("nothing is saved from the last turn. Use scope all"))?;
        let d = self.core.turn_diff(&agent.id, &last.id).await?;
        Ok(Changes {
            files: d
                .files
                .into_iter()
                .map(|f| FileRow {
                    status: match f.status.as_str() {
                        "added" => "added",
                        "deleted" => "deleted",
                        _ => "modified",
                    },
                    path: f.path,
                    additions: f.additions,
                    deletions: f.deletions,
                })
                .collect(),
            patch: d.patch,
            truncated: d.truncated,
            uncommitted: None,
        })
    }

    async fn follow_up_on(
        &self,
        query: &str,
        what: FollowUp,
        which: &[usize],
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let agent = self.resolve(query)?;
        let refused = |e: anyhow::Error| Box::new(fail(&format!("{e:#}")));
        match what {
            FollowUp::FailingChecks => {
                let p = pr_status::build_fix_ci_prompt(&self.pr, &agent)
                    .await
                    .map_err(refused)?;
                // Just refreshed by the line above.
                let pr = self.pr.status(&agent, false).await.pr;
                let named = pr.map_or_else(
                    || "the failing checks".to_string(),
                    |pr| {
                        let failing = pr.checks.iter().filter(|c| c.status == "failing");
                        format!(
                            "{} on pull request {}",
                            plural(failing.count(), "failing check"),
                            pr.number
                        )
                    },
                );
                Ok(self.propose_follow_up(agent, named, &p.text))
            }
            FollowUp::ReviewComments => {
                let p = pr_status::build_review_prompt(&self.pr, &agent, false)
                    .await
                    .map_err(refused)?;
                Ok(self.propose_comments(agent, &p))
            }
            FollowUp::ReviewFindings => self.follow_up_on_findings(agent, which),
        }
    }

    fn propose_comments(&self, agent: Agent, p: &pr_status::PrPrompt) -> ToolOutcome {
        if p.text.trim().is_empty() {
            return ok(json!({
                "sent": false,
                "note": format!("Only people outside the project commented ({}). Kvistcode doesn't pass those on by voice; the user can look at them on the pull request.", p.omitted)
            }));
        }
        let mut named = "the review comments on its pull request".to_string();
        if p.omitted > 0 {
            named.push_str(&format!(
                " (without {} from people outside the project)",
                p.omitted
            ));
        }
        self.propose_follow_up(agent, named, &p.text)
    }

    /// What keeps an agent stopped at a spending limit from being given work or money by voice:
    /// a turn would lift the hold, which is the user's own step.
    fn at_limit(&self, agent: &Agent, kind: &str) -> Option<ToolOutcome> {
        agent.budget_hold?;
        self.cannot_send(agent).map(|o| of_kind(o, kind))
    }

    /// `at_limit`, looked at again once a card is confirmed.
    fn limit_since(&self, agent_id: &str, kind: &str) -> Option<ToolOutcome> {
        self.at_limit(&self.core.agent(agent_id).ok()?, kind)
    }

    /// A card that sends `text` (made by Kvistcode, other people's words fenced in it).
    fn propose_follow_up(&self, agent: Agent, named: String, text: &str) -> ToolOutcome {
        let text = clean(text, MAX_SENT_CHARS);
        let summary = format!("Send {named} to '{}' to fix", clean(&agent.title, 80));
        self.propose_fix(agent, named, summary, text, None)
    }

    fn follow_up_on_findings(
        &self,
        agent: Agent,
        which: &[usize],
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let Some(state) = agent.auto_review_state.clone() else {
            return Err(Box::new(fail(
                "That agent's changes haven't been reviewed. run_review does that.",
            )));
        };
        if state.status == AutoReviewStatus::Running {
            return Err(Box::new(fail("The review is still running.")));
        }
        let chosen = {
            let work = self.memory.work.lock();
            let told = work.findings.get(&agent.id);
            pick_findings(&state, which, told, Instant::now()).map_err(|e| Box::new(fail(&e)))?
        };
        let titles: Vec<String> = chosen.iter().map(|f| clean(&f.title, 100)).collect();
        // The same text the core sends.
        let reviewer = match state.reviewer_model.as_deref() {
            Some(m) if !m.trim().is_empty() => {
                format!("{} · {m}", state.reviewer_provider.display_name())
            }
            _ => state.reviewer_provider.display_name().to_string(),
        };
        let text = format_findings_prompt(&chosen, &reviewer, false);
        let named = plural(chosen.len(), "review finding");
        let summary = format!(
            "Send {named} to '{}' to fix: {}",
            clean(&agent.title, 80),
            titles.join("; ")
        );
        let findings = Some((
            state.checked_at,
            chosen.into_iter().map(|f| f.id).collect::<Vec<_>>(),
        ));
        Ok(self.propose_fix(agent, named, summary, text, findings))
    }

    /// Sends `text`, or the `findings` it is made of (the review's time and their ids).
    fn propose_fix(
        &self,
        agent: Agent,
        named: String,
        summary: String,
        text: String,
        findings: Option<(i64, Vec<String>)>,
    ) -> ToolOutcome {
        const KIND: &str = "follow_up_on";
        if let Some(no) = self.cannot_send(&agent) {
            return of_kind(no, KIND);
        }
        let host = self.clone();
        propose(
            KIND,
            summary,
            Box::pin(async move {
                // It may have waited on the card for a while.
                let agent = host.core.agent(&agent.id).unwrap_or(agent);
                if let Some(no) = host.cannot_send(&agent) {
                    return of_kind(no, KIND);
                }
                let key = sent_key(&agent.id, &text);
                if !host.claim_send(&key) {
                    return ok(json!({
                        "sent": true, "alreadySent": true,
                        "note": "The same went to this agent just now; it was not sent again."
                    }));
                }
                if let Some((checked_at, ids)) = &findings {
                    let all_open = agent.auto_review_state.as_ref().is_some_and(|s| {
                        s.checked_at == *checked_at
                            && ids.iter().all(|id| s.findings.iter().any(|f| f.id == *id))
                    });
                    if !all_open {
                        host.release_send(&key);
                        return fail("The findings changed in the meantime. Nothing was sent. get_agent shows them.");
                    }
                }
                let to = clean(&agent.title, 80);
                let queued = agent.status.is_busy();
                // On its own, as in `send_message`: an answer that comes too late still sends
                // once, and the claim is given back only when nothing went out.
                let (task, id, body) = (host.clone(), agent.id.clone(), text.clone());
                let sent = tokio::spawn(async move {
                    let sent = match findings {
                        Some((_, ids)) => {
                            let sent = task.core.send_auto_review_findings(&id, ids).await;
                            sent.map(|_| ())
                        }
                        None => task.core.send_prompt(&id, &body, Vec::new()).await,
                    };
                    if sent.is_err() {
                        task.release_send(&key);
                    }
                    sent
                })
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("something went wrong")));
                match sent {
                    Ok(()) => with_detail(
                        done(
                            json!({ "sent": true, "what": named, "agent": agent.title, "queued": queued }),
                            KIND,
                            format!("Sent {named} to '{to}'"),
                            Some(agent.id),
                        ),
                        &text,
                    ),
                    Err(e) => failed(
                        KIND,
                        format!("Couldn't send {named} to '{to}'"),
                        &format!("Couldn't send it: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        )
    }

    /// The review for `get_agent`; from now on its numbers mean these findings.
    pub(super) fn review_told(&self, agent: &Agent) -> Option<Value> {
        let state = agent.auto_review_state.as_ref()?;
        let mut ids = Listing::default();
        ids.set(
            state.findings.iter().map(|f| f.id.clone()).collect(),
            Instant::now(),
        );
        let told = ToldFindings {
            checked_at: state.checked_at,
            ids,
        };
        self.memory
            .work
            .lock()
            .findings
            .insert(agent.id.clone(), told);
        review_json(agent)
    }

    fn run_review(&self, query: &str) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let agent = self.resolve(query)?;
        if agent
            .auto_review_state
            .as_ref()
            .is_some_and(|s| s.status == AutoReviewStatus::Running)
        {
            return Err(Box::new(fail(
                "A review of that agent's changes is already running.",
            )));
        }
        if let Some(no) = self.at_limit(&agent, "run_review") {
            return Err(Box::new(no));
        }
        let host = self.clone();
        let title = clean(&agent.title, 80);
        Ok(propose(
            "run_review",
            format!("Review the changes of '{title}' with another model (this costs money)"),
            Box::pin(async move {
                if let Some(no) = host.limit_since(&agent.id, "run_review") {
                    return no;
                }
                match host.core.run_auto_review(&agent.id).await {
                    Ok(a) => {
                        let running = review_result(&a).is_none();
                        if running {
                            host.watch_review(a.id.clone());
                        }
                        done(
                            json!({ "started": running, "agent": a.title, "review": host.review_told(&a) }),
                            "run_review",
                            if running {
                                format!("Started a review of '{title}'")
                            } else {
                                format!("Nothing to review for '{title}'")
                            },
                            Some(a.id),
                        )
                    }
                    Err(e) => failed(
                        "run_review",
                        format!("Couldn't review '{title}'"),
                        &format!("Couldn't start the review: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        ))
    }

    /// Hands the review's result to the conversation when it is there, as the answer to a
    /// side question is.
    fn watch_review(&self, agent_id: String) {
        let host = self.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            while started.elapsed() < REVIEW_WATCH {
                tokio::time::sleep(REVIEW_LOOK).await;
                let Ok(agent) = host.core.agent(&agent_id) else {
                    return;
                };
                if agent.auto_review_state.is_none() {
                    return;
                }
                let Some(result) = review_result(&agent) else {
                    continue;
                };
                host.review_told(&agent);
                let entry = SideChatEntry {
                    id: format!("review-{}", uuid::Uuid::new_v4()),
                    agent_id,
                    question: "What did the review of its changes find?".into(),
                    status: match result {
                        Ok(_) => SideChatStatus::Done,
                        Err(_) => SideChatStatus::Error,
                    },
                    error: result.as_ref().err().cloned(),
                    answer: result.unwrap_or_default(),
                    created_at: now_ms(),
                    finished_at: Some(now_ms()),
                };
                let mut news = host.news.lock();
                news.expect_side_answer(entry.id.clone());
                news.side_answer(&entry);
                return;
            }
        });
    }

    fn worktree_setup(&self, query: &str, retry: bool) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let agent = self.resolve(query)?;
        let status = agent.worktree_setup.as_ref().map(|s| s.status);
        // `skip_worktree_hooks` itself doesn't look at the state.
        match (status, retry) {
            (Some(WorktreeSetupStatus::Failed), _) => {}
            // Skipping it would be saying no to it.
            (Some(WorktreeSetupStatus::NeedsTrust), _) => {
                return Err(Box::new(fail(
                    "The project's setup script waits for the user's yes or no, which is given on screen only. Offer to open it: request_approval_review does that.",
                )))
            }
            (Some(WorktreeSetupStatus::Running), _) => {
                return Err(Box::new(fail("The setup is still running.")))
            }
            _ => return Err(Box::new(fail("That agent isn't waiting for a worktree setup."))),
        }
        // Both go on to the agent's first turn.
        if let Some(no) = self.at_limit(&agent, "worktree_setup") {
            return Err(Box::new(no));
        }
        let title = clean(&agent.title, 80);
        let host = self.clone();
        let summary = if retry {
            format!("Run the worktree setup of '{title}' again")
        } else {
            format!(
                "Skip the worktree setup of '{title}' (it may lack dependencies or copied files)"
            )
        };
        Ok(propose(
            "worktree_setup",
            summary,
            Box::pin(async move {
                let core = &host.core;
                if let Some(no) = host.limit_since(&agent.id, "worktree_setup") {
                    return no;
                }
                // Someone may have dealt with it on screen while the card was up.
                let now = core.agent(&agent.id).ok().and_then(|a| a.worktree_setup);
                if now.map(|s| s.status) != status {
                    return fail("The setup changed in the meantime. Nothing was done.");
                }
                let result = if retry {
                    core.retry_worktree_setup(&agent.id).await
                } else {
                    core.skip_worktree_hooks(&agent.id).await
                };
                match result {
                    Ok(a) => {
                        let waits = a
                            .worktree_setup
                            .is_some_and(|s| s.status == WorktreeSetupStatus::NeedsTrust);
                        done(
                            json!({ "done": !waits, "agent": a.title,
                                    "note": waits.then_some("The setup script has to be approved on screen first.") }),
                            "worktree_setup",
                            match (waits, retry) {
                                (true, _) => format!("The setup of '{title}' waits for approval"),
                                (_, true) => format!("Running the setup of '{title}' again"),
                                _ => format!("Skipped the setup of '{title}'"),
                            },
                            Some(a.id),
                        )
                    }
                    Err(e) => failed(
                        "worktree_setup",
                        format!("Couldn't change the setup of '{title}'"),
                        &format!("Couldn't do that: {e:#}"),
                        Some(agent.id),
                    ),
                }
            }),
        ))
    }

    /// The provider, account and custom agent to use; the source agent's own by default.
    fn pick_for(
        &self,
        like: Option<&Agent>,
        provider: Option<String>,
        account: Option<String>,
    ) -> Result<(Provider, String, Option<String>), Box<ToolOutcome>> {
        let refused = |e: String| Box::new(fail(&e));
        if let (Some(a), None, None) = (like, &provider, &account) {
            return Ok((a.provider, a.account_id.clone(), a.custom_agent_id.clone()));
        }
        let provider =
            provider.unwrap_or_else(|| like.map_or("claude", |a| a.provider.as_str()).to_string());
        let accounts = self
            .core
            .accounts()
            .map_err(|e| refused(format!("{e:#}")))?;
        let custom = self
            .core
            .settings()
            .map(|s| s.custom_agents)
            .unwrap_or_default();
        pick_start(&provider, account.as_deref(), &accounts, &custom).map_err(refused)
    }

    fn hand_off(
        &self,
        query: &str,
        review: bool,
        provider: Option<String>,
        account: Option<String>,
        instruction: Option<String>,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let src = self.resolve(query)?;
        const BUSY: &str =
            "That agent is still working in the folder. Stop it or wait for it before another one takes over.";
        if !review && src.status.is_busy() {
            return Err(Box::new(fail(BUSY)));
        }
        // A new agent has a limit of its own: it would spend past this one's.
        if let Some(no) = self.at_limit(&src, "hand_off") {
            return Err(Box::new(no));
        }
        let (provider, account_id, custom) = self.pick_for(Some(&src), provider, account)?;
        let asked = instruction.map(|i| clean(&i, MAX_PROMPT_CHARS));
        let instruction = match (review, asked) {
            (true, None) => REVIEW_INSTRUCTION.to_string(),
            (true, Some(i)) => format!("{REVIEW_INSTRUCTION}\n\nLook at this in particular: {i}"),
            (false, i) => i.unwrap_or_else(|| CONTINUE_INSTRUCTION.into()),
        };
        let title = clean(&src.title, 80);
        let to = provider_label(provider);
        let (summary, log) = if review {
            (
                format!("Get a second opinion on '{title}' from {to}: {instruction}"),
                format!("Asked {to} for a second opinion"),
            )
        } else {
            (
                format!("Hand '{title}' over to {to}: {instruction}"),
                format!("Handed the work over to {to}"),
            )
        };
        let key = format!(
            "{}\u{0}{account_id}\u{0}{}\u{0}{instruction}",
            src.id,
            custom.as_deref().unwrap_or_default()
        );
        let mode = self.new_agent_mode();
        let core = self.core.clone();
        let detail = instruction.clone();
        Ok(self.propose_start(
            NewAgent {
                kind: "hand_off",
                key,
                summary,
                log,
                detail,
                card: None,
            },
            async move {
                let now = core.agent(&src.id)?;
                if !review && now.status.is_busy() {
                    anyhow::bail!(BUSY);
                }
                if now.budget_hold.is_some() {
                    anyhow::bail!(AT_LIMIT);
                }
                core.handoff_agent_as(
                    &src.id,
                    provider,
                    &account_id,
                    &instruction,
                    custom.as_deref(),
                    mode,
                )
                .await
            },
        ))
    }

    fn start_helper(&self, query: &str, prompt: &str) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let main = self.resolve(query)?;
        if main.parent_id.is_some() {
            return Err(Box::new(fail(
                "That agent is a helper itself. Helpers belong to a main agent.",
            )));
        }
        if let Some(no) = self.at_limit(&main, "start_helper") {
            return Err(Box::new(no));
        }
        let prompt = clean(prompt, MAX_PROMPT_CHARS);
        let title = clean(&main.title, 80);
        let core = self.core.clone();
        let settings = core.settings().unwrap_or_default();
        let ask = settings.voice_assistant.agent_mode == VoiceAgentMode::Ask;
        let default = settings.default_permission_mode;
        let mode = helper_mode(main.permission_mode.as_deref(), ask, &default);
        let key = format!("{}\u{0}{prompt}", main.id);
        let what = NewAgent {
            kind: "start_helper",
            key,
            summary: format!(
                "Start a helper for '{title}' ({}): {prompt}",
                approval_words(Some(mode))
            ),
            log: format!("Started a helper for '{title}'"),
            detail: prompt.clone(),
            card: None,
        };
        Ok(self.propose_start(what, async move {
            // Both may have changed while the card was up.
            let now = core.agent(&main.id)?;
            if now.budget_hold.is_some() {
                anyhow::bail!(AT_LIMIT);
            }
            let mode = match mode {
                "auto" => helper_mode(now.permission_mode.as_deref(), false, &default),
                strict => strict,
            };
            core.spawn_helper_as(&main.id, &prompt, Vec::new(), Some(mode.into()))
                .await
        }))
    }

    fn list_automations(&self) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let all = self
            .core
            .schedules()
            .map_err(|e| Box::new(fail(&format!("{e:#}"))))?;
        self.memory.work.lock().automations.set(
            all.iter()
                .take(MAX_AUTOMATIONS)
                .map(|s| s.id.clone())
                .collect(),
            Instant::now(),
        );
        let now = now_ms();
        let rows: Vec<Value> = all
            .iter()
            .take(MAX_AUTOMATIONS)
            .enumerate()
            .map(|(i, s)| {
                json!({
                    "number": i + 1,
                    "name": clean(&s.name, 80),
                    "project": basename(&s.project_path),
                    "provider": s.provider.as_str(),
                    "on": s.enabled,
                    "when": when_words(s),
                    "approvals": approval_words(s.permission_mode.as_deref()),
                    "lastRun": s.last_run_at.map(|t| ago(now, t)),
                    "lastError": s.last_error.as_deref().map(|e| clean(e, 160)),
                    "lastSkipped": s.last_skipped_at.map(|t| ago(now, t)),
                    "agentNumber": s.last_agent_id.as_deref().and_then(|id| self.agent_number(id)),
                })
            })
            .collect();
        Ok(ok(json!({ "count": all.len(), "automations": rows })))
    }

    /// An automation by its number in the last list or by name.
    fn automation(&self, query: &str) -> Result<Schedule, Box<ToolOutcome>> {
        let refused = |e: &str| Box::new(fail(e));
        let all = self
            .core
            .schedules()
            .map_err(|e| refused(&format!("{e:#}")))?;
        let id = if let Some(n) = tools::parse_number(query, "automation") {
            let work = self.memory.work.lock();
            work.automations
                .get(n, Instant::now())
                .map(str::to_string)
                .map_err(|e| refused(&tools::number_error("automation", n, &e)))?
        } else {
            let refs: Vec<AgentRef> = all
                .iter()
                .map(|s| AgentRef {
                    id: &s.id,
                    title: &s.name,
                    project: &s.project_path,
                })
                .collect();
            match tools::resolve_agent(&refs, query, true) {
                Resolved::One(id) => id,
                Resolved::Ambiguous(c) => return Err(ambiguous("automations", &c)),
                Resolved::None => {
                    return Err(refused(
                        "No automation has that name. list_automations shows them.",
                    ))
                }
            }
        };
        all.into_iter().find(|s| s.id == id).ok_or_else(|| {
            refused("That automation is no longer there. Call list_automations again.")
        })
    }

    fn run_automation(&self, query: &str) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let s = self.automation(query)?;
        let name = clean(&s.name, 80);
        let core = self.core.clone();
        let what = NewAgent {
            kind: "run_automation",
            key: s.id.clone(),
            summary: format!(
                "Run the automation '{name}' now in {} with {} ({})",
                basename(&s.project_path),
                provider_label(s.provider),
                approval_words(s.permission_mode.as_deref())
            ),
            log: format!("Ran the automation '{name}'"),
            detail: s.prompt.clone(),
            card: None,
        };
        Ok(self.propose_start(what, async move { core.run_schedule(&s.id).await }))
    }

    fn set_automation(&self, query: &str, enabled: bool) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let s = self.automation(query)?;
        let name = clean(&s.name, 80);
        if s.enabled == enabled {
            return Ok(ok(json!({
                "changed": false, "name": name, "on": enabled, "when": when_words(&s)
            })));
        }
        let when = when_words(&s);
        let core = self.core.clone();
        let (id, shown) = (s.id, name.clone());
        let apply = move || {
            // Read again: it may have been edited on screen while the card was up.
            let saved = core.schedules().and_then(|all| {
                let mut s = all
                    .into_iter()
                    .find(|s| s.id == id)
                    .ok_or_else(|| anyhow::anyhow!("it is no longer there"))?;
                s.enabled = enabled;
                core.save_schedule(s)
            });
            match saved {
                Ok(s) => done(
                    json!({ "changed": true, "name": s.name, "on": enabled, "when": when_words(&s) }),
                    "set_automation",
                    if enabled {
                        format!("Resumed the automation '{shown}'")
                    } else {
                        format!("Paused the automation '{shown}'")
                    },
                    None,
                ),
                Err(e) => failed(
                    "set_automation",
                    format!("Couldn't change the automation '{shown}'"),
                    &format!("Couldn't change the automation: {e:#}"),
                    None,
                ),
            }
        };
        // Pausing only stops things. Resuming starts agents again with nobody watching.
        if !enabled {
            return Ok(apply());
        }
        Ok(propose(
            "set_automation",
            format!("Resume the automation '{name}': {when}"),
            Box::pin(async move { apply() }),
        ))
    }

    async fn ask_about_work(
        &self,
        query: &str,
        question: &str,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let agent = self.resolve(query)?;
        if let Some(no) = self.at_limit(&agent, "ask_about_work") {
            return Err(Box::new(no));
        }
        let question = clean(question, MAX_QUESTION_CHARS);
        let entry = self
            .core
            .ask_side_question(&agent.id, &question)
            .await
            .map_err(|e| Box::new(fail(&format!("Couldn't ask: {e:#}"))))?;
        self.news.lock().expect_side_answer(entry.id);
        Ok(with_detail(
            done(
                json!({ "asked": true, "agent": agent.title,
                        "note": "The answer comes by itself within two minutes. Go on meanwhile." }),
                "ask_about_work",
                format!("Asked about '{}': {question}", clean(&agent.title, 60)),
                Some(agent.id),
            ),
            &question,
        ))
    }

    /// The project named, or else the one on screen.
    async fn work_project(&self, query: Option<&str>) -> Result<String, Box<ToolOutcome>> {
        if let Some(q) = query.filter(|q| !tools::means_this(q)) {
            let known = self.known_projects().await;
            return self.project_by_query(&known, q);
        }
        if self.screen_agent().is_some() {
            return self.resolve("").map(|a| a.project_path);
        }
        let last = self.screen.lock().project.clone();
        last.ok_or_else(|| {
            Box::new(fail(
                "No project is open on screen. Ask the user which project they mean.",
            ))
        })
    }

    async fn list_work(
        &self,
        project: Option<&str>,
        source: WorkSource,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let path = self.work_project(project).await?;
        let cards = if source == WorkSource::Issues {
            None
        } else {
            let cards = self
                .core
                .board_cards(project_key(&path))
                .map_err(|e| Box::new(fail(&format!("Couldn't read the backlog: {e:#}"))))?;
            let shown = cards.iter().take(MAX_WORK_ITEMS).map(|c| c.id.clone());
            self.memory
                .work
                .lock()
                .cards
                .set(shown.collect(), Instant::now());
            Some(cards)
        };
        let issues = if source == WorkSource::Backlog {
            None
        } else {
            let list = tokio::time::timeout(ISSUES_DEADLINE, github_work::list_issues(&path, None));
            Some(match list.await {
                Ok(r) => r.map_err(|e| format!("{e:#}")),
                Err(_) => Err("GitHub didn't answer in time.".into()),
            })
        };
        Ok(ok(work_json(&path, cards.as_deref(), issues)))
    }

    async fn add_to_backlog(
        &self,
        project: Option<&str>,
        title: &str,
        notes: &str,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let path = self.work_project(project).await?;
        let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
        // `clean` adds "…" when it cuts.
        let title = clean(&line, MAX_CARD_TITLE - 1);
        let notes = clean(notes, MAX_PROMPT_CHARS);
        let card = self
            .core
            .add_board_card(project_key(&path), &title, &notes)
            .map_err(|e| Box::new(fail(&format!("Couldn't add it to the backlog: {e:#}"))))?;
        let project = basename(&path);
        let out = done(
            json!({ "added": true, "title": card.title, "project": project }),
            "add_to_backlog",
            format!("Added to the backlog of {project}: {}", card.title),
            None,
        );
        Ok(with_detail(out, &card_prompt(&card)))
    }

    /// A backlog card by its number in the last `list_work` or by title.
    fn card(&self, path: &str, query: &str) -> Result<BoardCard, Box<ToolOutcome>> {
        let refused = |e: &str| Box::new(fail(e));
        let cards = self
            .core
            .board_cards(project_key(path))
            .map_err(|e| refused(&format!("{e:#}")))?;
        let id = if let Some(n) = tools::parse_number(query, "card") {
            let work = self.memory.work.lock();
            work.cards
                .get(n, Instant::now())
                .map(str::to_string)
                .map_err(|e| match e {
                    NumberError::OutOfRange(len) => refused(&format!(
                        "There is no card number {n}: the last list had {len}. Call list_work again."
                    )),
                    _ => refused("Call list_work first, then use its card numbers."),
                })?
        } else {
            let refs: Vec<AgentRef> = cards
                .iter()
                .map(|c| AgentRef {
                    id: &c.id,
                    title: &c.title,
                    project: "",
                })
                .collect();
            match tools::resolve_agent(&refs, query, true) {
                Resolved::One(id) => id,
                Resolved::Ambiguous(c) => return Err(ambiguous("cards", &c)),
                Resolved::None => {
                    return Err(refused("No card has that title. list_work shows them."))
                }
            }
        };
        cards.into_iter().find(|c| c.id == id).ok_or_else(|| {
            refused(
                "That card isn't in this project's backlog. Call list_work for the project again.",
            )
        })
    }

    async fn start_from_work(
        &self,
        project: Option<&str>,
        item: WorkItem,
        provider: Option<String>,
        account: Option<String>,
    ) -> Result<ToolOutcome, Box<ToolOutcome>> {
        let path = self.work_project(project).await?;
        let (provider, account_id, custom_agent_id) = self.pick_for(None, provider, account)?;
        let to = provider_label(provider);
        let place = basename(&path);
        let (key, title, prompt, card, worktree, mode, summary) = match item {
            WorkItem::Issue(n) => {
                let s = github_work::start_issue(&path, n)
                    .await
                    .map_err(|e| Box::new(fail(&format!("Couldn't read issue {n}: {e:#}"))))?;
                let title = clean(&s.title, 120);
                let summary = format!("Start {to} agent in {place} on {title}");
                // An issue is written by strangers: its own copy, and it always asks.
                let mode = Some(ASSISTANT_AGENT_MODE.to_string());
                (
                    format!("issue {n}"),
                    title,
                    s.prompt,
                    None,
                    true,
                    mode,
                    summary,
                )
            }
            WorkItem::Card(q) => {
                let c = self.card(&path, &q)?;
                let prompt = card_prompt(&c);
                let title = clean(&c.title, MAX_CARD_TITLE);
                let summary = format!("Start {to} agent in {place} on the card '{title}'");
                let worktree = self
                    .core
                    .settings()
                    .map(|s| s.default_worktree)
                    .unwrap_or(true);
                let mode = self.new_agent_mode();
                (
                    format!("card {}", c.id),
                    title,
                    prompt,
                    Some(c),
                    worktree,
                    mode,
                    summary,
                )
            }
        };
        let prompt = clean(&prompt, MAX_SENT_CHARS);
        let core = self.core.clone();
        let detail = prompt.clone();
        let key = format!("{}\u{0}{key}", project_key(&path));
        let log = format!("Started {to} agent in {place}");
        let req = CreateAgentRequest {
            provider,
            account_id,
            project_path: path,
            prompt,
            title: Some(title),
            worktree,
            model: None,
            group_id: None,
            custom_agent_id,
            permission_mode: mode,
            attachments: Vec::new(),
            config_choices: Default::default(),
            base_ref: None,
        };
        Ok(self.propose_start(
            NewAgent {
                kind: "start_from_work",
                key,
                summary,
                log,
                detail,
                card,
            },
            async move {
                let agent = core.create_agent(req).await?;
                if let Err(e) = crate::ops::remember_project(&core, &agent.project_path) {
                    tracing::warn!("could not update recent projects: {e:#}");
                }
                Ok(agent)
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "get_changes",
        "follow_up_on",
        "run_review",
        "worktree_setup",
        "hand_off",
        "start_helper",
        "list_automations",
        "run_automation",
        "set_automation",
        "ask_about_work",
        "list_work",
        "add_to_backlog",
        "start_from_work",
    ];

    fn call(name: &str, args: &str) -> Result<WorkCall, String> {
        parse(name, args).expect("one of these tools")
    }

    #[test]
    fn every_tool_has_a_schema_a_label_and_a_time_limit() {
        let schemas = schemas();
        let names: Vec<&str> = schemas.iter().filter_map(|s| s["name"].as_str()).collect();
        assert_eq!(names, NAMES);
        for name in NAMES {
            assert!(working_label(name).is_some(), "{name}");
            assert!(timeout(name).unwrap() >= TOOL_TIMEOUT, "{name}");
            // Whatever is required is really asked for, and nothing else is.
            let schema = schemas.iter().find(|s| s["name"] == *name).unwrap();
            let required = schema["parameters"]["required"].as_array().unwrap();
            let bare = call(name, "{}");
            assert_eq!(
                bare.is_ok(),
                required.is_empty() && *name != "start_from_work",
                "{name}: {bare:?}"
            );
        }
        assert!(parse("send_message", "{}").is_none());
        assert!(working_label("send_message").is_none());
        assert!(timeout("send_message").is_none());
        // Sent with every session.
        let size = json!(schemas).to_string().len();
        assert!(size < 8000, "{size}");
    }

    #[test]
    fn arguments_are_checked() {
        assert_eq!(
            call("get_changes", ""),
            Ok(WorkCall::GetChanges {
                agent: String::new(),
                last_turn: false,
                file: None
            })
        );
        assert!(call("get_changes", r#"{"scope":"week"}"#).is_err());
        assert_eq!(
            call(
                "follow_up_on",
                r#"{"agent":"2","what":"review_findings","which":[1,"3"]}"#
            ),
            Ok(WorkCall::FollowUpOn {
                agent: "2".into(),
                what: FollowUp::ReviewFindings,
                which: vec![1, 3]
            })
        );
        assert!(call(
            "follow_up_on",
            r#"{"what":"review_findings","which":["all"]}"#
        )
        .is_err());
        assert!(call("worktree_setup", r#"{"action":"approve"}"#).is_err());
        assert!(call("hand_off", r#"{"kind":"review","provider":"skynet"}"#).is_err());
        assert_eq!(
            call("run_automation", r#"{"automation":2}"#),
            Ok(WorkCall::RunAutomation {
                automation: "2".into()
            })
        );
        assert!(call("set_automation", r#"{"automation":"2"}"#).is_err());
        let item = |args: &str| match call("start_from_work", args) {
            Err(e) => Err(e),
            Ok(WorkCall::StartFromWork { item, .. }) => Ok(item),
            other => panic!("{other:?}"),
        };
        assert_eq!(item(r##"{"issue":"#42"}"##), Ok(WorkItem::Issue(42)));
        assert_eq!(item(r#"{"issue":42}"#), Ok(WorkItem::Issue(42)));
        assert_eq!(item(r#"{"card":3}"#), Ok(WorkItem::Card("3".into())));
        assert!(item(r#"{"card":"3","issue":4}"#).is_err());
        assert!(item(r#"{"issue":"the login one"}"#).is_err());
    }

    fn row(path: &str, additions: i64, deletions: i64) -> FileRow {
        FileRow {
            path: path.into(),
            status: "modified",
            additions,
            deletions,
        }
    }

    #[test]
    fn notable_files_are_marked() {
        for (path, want) in [
            (".env", Some("may hold secrets")),
            (".github/workflows/ci.yml", Some("CI config")),
            ("db/migrations/003_users.sql", Some("database migration")),
            ("apps/web/package.json", Some("dependencies")),
            ("src/login.test.ts", Some("tests")),
            ("tests/login.rs", Some("tests")),
            ("src/login.rs", None),
            ("src/latest.rs", None),
        ] {
            assert_eq!(mark(path), want, "{path}");
        }
    }

    #[test]
    fn the_overview_lists_the_biggest_files_and_counts_the_rest() {
        let mut files: Vec<FileRow> = (0..40)
            .map(|i| row(&format!("src/f{i}.rs"), i, 0))
            .collect();
        files.push(row("Cargo.lock", 0, 0));
        let mut c = Changes {
            files,
            patch: String::new(),
            truncated: false,
            uncommitted: Some(3),
        };
        let v = changes_json("Fix login", false, &mut c);
        assert_eq!(v["fileCount"], 41);
        assert_eq!(v["linesAdded"], 780);
        assert_eq!(v["files"].as_array().unwrap().len(), MAX_FILES);
        assert_eq!(v["files"][0]["path"], "src/f39.rs");
        assert_eq!(v["moreFiles"], 26);
        // Too small to be listed, but still mentioned.
        assert_eq!(v["notable"]["dependencies"], 1);
        assert!(!tools::wrap_data(v).contains("\"truncated\""));
    }

    fn patch_of(path: &str, hunks: &[String]) -> String {
        format!(
            "diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n{}",
            hunks.concat()
        )
    }

    fn one_file(patch: String, path: &str) -> Result<Value, &'static str> {
        let c = Changes {
            files: vec![row(path, 1, 1)],
            patch,
            truncated: false,
            uncommitted: None,
        };
        file_json(&c, &c.files[0])
    }

    #[test]
    fn a_files_changes_are_cut_between_hunks() {
        let hunk = |n: usize| {
            let lines: String = (0..30)
                .map(|i| format!("+let \"value\" = {n}{i}; // {}\n", "x".repeat(20)))
                .collect();
            format!("@@ -{n},0 +{n},30 @@\n{lines}")
        };
        let hunks: Vec<String> = (1..9).map(hunk).collect();
        let v = one_file(patch_of("src/a.rs", &hunks), "src/a.rs").unwrap();
        assert_eq!(v["cutShort"], true);
        let shown = v["diff"].as_array().unwrap();
        let text: Vec<&str> = shown.iter().filter_map(Value::as_str).collect();
        assert!(text.iter().all(|p| p.chars().count() <= PIECE_CHARS));
        let text = text.join("\n");
        // Whole hunks only, and the answer survives the wrapping in one piece.
        assert_eq!(text.lines().count() % 31, 0);
        assert!(text.starts_with("@@ -1,0"));
        assert!(!text.contains("index 1..2"));
        let wrapped: Value = serde_json::from_str(&tools::wrap_data(v)).unwrap();
        assert!(wrapped.get("truncated").is_none());

        let small = one_file(patch_of("src/a.rs", &hunks[..1]), "src/a.rs").unwrap();
        assert_eq!(small["cutShort"], false);
        assert_eq!(small["partsShown"], "1 of 1");

        // One endless hunk is cut inside.
        let long = format!("@@ -1 +1,900 @@\n{}", "+line\n".repeat(3000));
        let v = one_file(patch_of("src/a.rs", &[long]), "src/a.rs").unwrap();
        assert_eq!(v["cutShort"], true);
        assert!(!v["diff"].as_array().unwrap().is_empty());
        let wrapped: Value = serde_json::from_str(&tools::wrap_data(v)).unwrap();
        assert!(wrapped.get("truncated").is_none());
    }

    #[test]
    fn secrets_never_leave_with_the_changes() {
        // The key's end is far behind the cut.
        let key = format!(
            "@@ -1 +1,400 @@\n+const K = \"-----BEGIN RSA PRIVATE KEY-----\n{}+-----END RSA PRIVATE KEY-----\n+after\n",
            "+MIIEowIBAAKCAQEAt0pSecretBody\n".repeat(400)
        );
        let v = one_file(patch_of("src/a.rs", &[key]), "src/a.rs").unwrap();
        assert!(!v.to_string().contains("MIIE"), "{v}");
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let v = one_file(
            patch_of(
                "src/a.rs",
                &[format!("@@ -1 +1 @@\n+let t = \"{token}\";\n")],
            ),
            "src/a.rs",
        )
        .unwrap();
        assert!(!v.to_string().contains("a1B2"), "{v}");

        let env = patch_of(".env", &["@@ -1 +1 @@\n+A=b\n".into()]);
        assert!(one_file(env, ".env").is_err());
        let moved = "diff --git a/.env b/notes.txt\nsimilarity index 90%\nrename from .env\nrename to notes.txt\n@@ -1 +1 @@\n+A=b\n";
        assert!(one_file(moved.into(), "notes.txt").is_err());
    }

    #[test]
    fn a_file_is_found_in_its_own_part_of_the_patch() {
        // A line of the file that looks like the start of another.
        let patch = patch_of(
            "docs/a.md",
            &["@@ -1 +1,2 @@\n+diff --git a/src/b.rs b/src/b.rs\n+@@ fake\n".into()],
        ) + &patch_of("src/b.rs", &["@@ -1 +1 @@\n+real\n".into()]);
        let s = section_for(&patch, "src/b.rs").unwrap();
        assert!(s.contains("+real") && !s.contains("fake"));
        assert!(section_for(&patch, "src/c.rs").is_none());

        let files = [
            row("src/auth/login.rs", 1, 0),
            row("src/logout.rs", 1, 0),
            row("web/login.css", 1, 0),
        ];
        assert_eq!(find_file(&files, "src/logout.rs").ok(), Some(1));
        assert_eq!(find_file(&files, "login.rs").ok(), Some(0));
        assert!(find_file(&files, "login")
            .unwrap_err()
            .output
            .contains("ambiguous"));
        assert!(find_file(&files, "database").is_err());
    }

    fn agent(extra: Value) -> Agent {
        let mut v = json!({
            "id": "a", "title": "Fix login", "provider": "claude", "accountId": "acc",
            "projectPath": "/p", "cwd": "/p", "worktree": false, "status": "idle",
            "running": false, "createdAt": 0, "updatedAt": 0, "lastActivityAt": 0,
            "costUsd": 0.0, "tokensUsed": 0, "unread": false, "archived": false,
            "pendingPermissions": 0
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(v).expect("a minimal agent")
    }

    fn reviewed(status: &str, findings: usize) -> Agent {
        let findings: Vec<Value> = (1..=findings)
            .map(|i| {
                json!({ "id": format!("f{i}"), "severity": "critical", "path": "src/a.rs",
                        "title": format!("Problem {i}"), "body": "why" })
            })
            .collect();
        agent(json!({ "autoReviewState": {
            "status": status, "reviewerProvider": "codex", "summary": "Looked at it.",
            "findings": findings, "checkedAt": 0
        } }))
    }

    #[test]
    fn a_review_is_told_with_numbered_findings() {
        assert_eq!(review_json(&agent(json!({}))), None);
        let a = reviewed("findings", 7);
        let v = review_json(&a).unwrap();
        assert_eq!(v["status"], "findings");
        assert_eq!(v["findingCount"], 7);
        assert_eq!(v["findings"].as_array().unwrap().len(), MAX_FINDINGS);
        assert_eq!(v["findings"][1]["number"], 2);
        assert!(!v.to_string().contains("why"), "titles only");
        assert!(review_result(&reviewed("running", 0)).is_none());
        let told = review_result(&a).unwrap().unwrap();
        assert!(told.contains("2. critical: Problem 2") && told.contains("and 2 more"));
        assert!(review_result(&reviewed("failed", 0)).unwrap().is_err());
    }

    /// "Also send finding 2", after 1 was sent and has left the list.
    #[test]
    fn a_finding_number_keeps_its_meaning() {
        let now = Instant::now();
        let mut state = reviewed("findings", 3).auto_review_state.unwrap();
        for (i, f) in state.findings.iter_mut().enumerate() {
            f.id = format!("finding-{}", i + 1);
        }
        let mut ids = Listing::default();
        ids.set(state.findings.iter().map(|f| f.id.clone()).collect(), now);
        let told = ToldFindings {
            checked_at: state.checked_at,
            ids,
        };
        let pick = |state: &AutoReviewState, which: &[usize]| {
            pick_findings(state, which, Some(&told), now)
                .map(|f| f.into_iter().map(|f| f.id).collect::<Vec<_>>())
        };
        assert_eq!(
            pick(&state, &[3, 1, 3]).unwrap(),
            ["finding-3", "finding-1"]
        );
        assert!(pick(&state, &[0]).is_err());
        assert!(pick(&state, &[4]).unwrap_err().contains("there were 3"));

        state.findings.remove(0);
        assert_eq!(pick(&state, &[2]).unwrap(), ["finding-2"]);
        assert!(pick(&state, &[1, 2])
            .unwrap_err()
            .contains("no longer open"));
        assert_eq!(pick(&state, &[]).unwrap(), ["finding-2", "finding-3"]);
        assert!(
            pick_findings(&state, &[1], None, now).is_err(),
            "never told"
        );
        let none = AutoReviewState {
            findings: Vec::new(),
            ..state.clone()
        };
        assert!(pick(&none, &[]).is_err());
        // A new review calls its findings the same.
        state.checked_at += 1;
        assert!(pick(&state, &[2]).unwrap_err().contains("new review"));
    }

    #[test]
    fn a_helper_gets_the_stricter_access() {
        for (main, ask, default, mode) in [
            (Some("full"), true, "auto", "ask"),
            (Some("full"), false, "auto", "auto"),
            (Some("full"), false, "ask", "ask"),
            (Some("ask"), false, "auto", "ask"),
            (None, false, "auto", "auto"),
            (None, false, "ask", "ask"),
            (None, true, "auto", "ask"),
        ] {
            assert_eq!(
                helper_mode(main, ask, default),
                mode,
                "{main:?} {ask} {default}"
            );
        }
    }

    fn schedule(project: &str, days: &[u8], every: Option<u32>) -> Schedule {
        serde_json::from_value(json!({
            "id": "", "name": "Nightly tidy", "enabled": true, "provider": "grok",
            "accountId": "x", "projectPath": project, "prompt": "tidy up", "worktree": false,
            "time": "08:30", "days": days, "lastRunAt": null, "lastAgentId": null,
            "everyHours": every
        }))
        .expect("a schedule")
    }

    #[test]
    fn times_are_said_as_on_the_automations_screen() {
        let say = |days: &[u8], every| when_words(&schedule("/p", days, every));
        assert_eq!(say(&[], None), "Every day at 08:30");
        assert_eq!(say(&[1, 2, 3, 4, 5], None), "Weekdays at 08:30");
        assert_eq!(say(&[0, 6], None), "Weekends at 08:30");
        assert_eq!(say(&[0, 3], None), "Wednesdays, Sundays at 08:30");
        assert_eq!(say(&[], Some(1)), "Every hour from 08:30");
        assert_eq!(
            say(&[1, 2, 3, 4, 5], Some(4)),
            "Weekdays, every 4 hours from 08:30"
        );
    }

    #[test]
    fn the_backlog_is_told_even_when_github_is_not_there() {
        let cards: Vec<BoardCard> = (0..12)
            .map(|i| BoardCard {
                id: format!("c{i}"),
                project_path: "/w/shop".into(),
                title: format!("Card {i}"),
                notes: "private notes".into(),
                position: i,
                created_at: 0,
                updated_at: 0,
            })
            .collect();
        let v = work_json("/w/shop", Some(&cards), Some(Err("not signed in".into())));
        assert_eq!(v["project"], "shop");
        assert_eq!(v["backlog"].as_array().unwrap().len(), MAX_WORK_ITEMS);
        assert_eq!(v["moreCards"], 2);
        assert_eq!(v["issuesUnavailable"], "not signed in");
        assert!(!v.to_string().contains("private notes"));

        let issues = github_work::parse_issue_list(
            r#"[{"number":7,"title":"Crash","url":"u","author":{"login":"x"},"labels":[{"name":"bug","color":"f"}],"updatedAt":"t"}]"#,
            50,
        )
        .unwrap();
        let v = work_json("/w/shop", None, Some(Ok(issues)));
        assert_eq!(v["issues"][0]["issue"], 7);
        assert_eq!(v["issues"][0]["labels"][0], "bug");
        assert!(v.get("backlog").is_none());
    }

    /// Against a real `Core` in a temp folder, with the python mock as the agent.
    #[cfg(unix)]
    mod live {
        use super::*;
        use crate::voice::assistant::host::HostMemory;
        use crate::voice::assistant::news::Feed;
        use crate::voice::assistant::session::{VaEvent, VaSink};
        use crate::voice::assistant::undo;
        use crate::voice::assistant::ScreenContext;
        use kvistcode_core::auto_review::AutoReviewConfig;
        use kvistcode_core::budget::BudgetAction;
        use kvistcode_core::worktree_hooks::ProjectWorktreeConfig;
        use kvistcode_core::{Core, CustomAgent, EventSink, ItemBody, KeyValue, KvistcodeEvent};
        use parking_lot::Mutex;
        use std::path::{Path, PathBuf};
        use std::sync::Arc;

        struct Quiet;
        impl EventSink for Quiet {
            fn emit(&self, _: KvistcodeEvent) {}
        }
        impl VaSink for Quiet {
            fn emit(&self, _: VaEvent) {}
        }

        struct Rig {
            host: KvistcodeTools,
            project: PathBuf,
            dir: PathBuf,
        }

        impl Drop for Rig {
            fn drop(&mut self) {
                // First, or an agent still ending makes its temp folder again.
                let core = &self.host.core;
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(core.shutdown())
                });
                let _ = std::fs::remove_dir_all(&self.dir);
            }
        }

        fn git(dir: &Path, args: &[&str]) {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        }

        impl Rig {
            fn new() -> Rig {
                std::env::set_var("KVISTCODE_SECRETS", "memory");
                let mock = concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../kvistcode-core/tests/mock_acp.py"
                );
                std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
                let dir =
                    std::env::temp_dir().join(format!("kvistcode-work-{}", uuid::Uuid::new_v4()));
                let project = dir.join("shop");
                std::fs::create_dir_all(&project).unwrap();
                git(&project, &["init", "-q", "-b", "main"]);
                for (k, v) in [
                    ("user.name", "Test"),
                    ("user.email", "test@kvistcode.invalid"),
                    ("commit.gpgsign", "false"),
                    ("core.hooksPath", "/dev/null"),
                ] {
                    git(&project, &["config", k, v]);
                }
                std::fs::write(project.join("a.txt"), "one\ntwo\n").unwrap();
                git(&project, &["add", "."]);
                git(&project, &["commit", "-q", "-m", "first"]);
                let core = Core::open(dir.join("core"), Arc::new(Quiet)).unwrap();
                // The project "on screen".
                let screen = ScreenContext {
                    project: Some(project.to_string_lossy().into_owned()),
                    ..Default::default()
                };
                let host = KvistcodeTools::new(
                    crate::pr_status::PrCache::default(),
                    core,
                    Arc::new(Quiet),
                    Arc::new(Mutex::new(screen)),
                    Arc::new(Mutex::new(Feed::default())),
                    Arc::new(HostMemory::default()),
                );
                Rig { host, project, dir }
            }

            async fn call(&self, name: &str, args: Value) -> ToolOutcome {
                self.host
                    .run_work(super::call(name, &args.to_string()).unwrap())
                    .await
            }

            /// A call that waits for the user, and what happens once they confirm.
            async fn confirmed(&self, name: &str, args: Value) -> (String, ToolOutcome) {
                let o = self.call(name, args).await;
                let p = o.pending.unwrap_or_else(|| panic!("no card: {}", o.output));
                assert_eq!(p.kind, name);
                (p.summary, p.run.await)
            }

            fn request(&self) -> CreateAgentRequest {
                CreateAgentRequest {
                    provider: Provider::Grok,
                    account_id: self.grok(),
                    project_path: self.project.to_string_lossy().into_owned(),
                    prompt: String::new(),
                    title: Some("Fix login".into()),
                    worktree: false,
                    model: None,
                    group_id: None,
                    custom_agent_id: None,
                    permission_mode: None,
                    attachments: vec![],
                    config_choices: Default::default(),
                    base_ref: None,
                }
            }

            async fn create(&self, req: CreateAgentRequest) -> Agent {
                self.host.core.create_agent(req).await.unwrap()
            }

            async fn agent(&self) -> Agent {
                let a = self.create(self.request()).await;
                self.idle(&a.id).await
            }

            /// The mock asks for permission in every turn: a turn is stopped, not awaited.
            async fn idle(&self, id: &str) -> Agent {
                for _ in 0..300 {
                    let a = self.host.core.agent(id).unwrap();
                    if !a.status.is_busy() {
                        return a;
                    }
                    let _ = self.host.core.cancel_turn(id).await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let a = self.host.core.agent(id).unwrap();
                panic!("never idle: {:?}, {:?}", a.status, a.last_message);
            }

            fn grok(&self) -> String {
                self.account(Provider::Grok)
            }

            fn account(&self, provider: Provider) -> String {
                let all = self.host.core.accounts().unwrap();
                all.into_iter().find(|a| a.provider == provider).unwrap().id
            }

            /// An agent of the custom mock `script`, whose turns end by themselves.
            async fn custom(&self, script: &str, role: &str, env: &[(&str, &str)]) -> Agent {
                let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../kvistcode-core/tests");
                self.host
                    .core
                    .update_settings(|s| {
                        s.custom_agents.push(CustomAgent {
                            id: role.into(),
                            name: role.into(),
                            command: "python3".into(),
                            args: vec![format!("{tests}/{script}"), "normal".into()],
                            env: env
                                .iter()
                                .map(|(n, v)| KeyValue {
                                    name: n.to_string(),
                                    value: v.to_string(),
                                })
                                .collect(),
                            color: "#B39DDB".into(),
                            enabled: true,
                        })
                    })
                    .unwrap();
                let a = self
                    .create(CreateAgentRequest {
                        account_id: self.account(Provider::Custom),
                        provider: Provider::Custom,
                        custom_agent_id: Some(role.into()),
                        ..self.request()
                    })
                    .await;
                self.when(&a.id, |a| !a.status.is_busy()).await
            }

            async fn when(&self, id: &str, is: impl Fn(&Agent) -> bool) -> Agent {
                for _ in 0..600 {
                    let a = self.host.core.agent(id).unwrap();
                    if is(&a) {
                        return a;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                panic!("never came: {:?}", self.host.core.agent(id).unwrap());
            }

            /// What the user or the assistant sent to the agent.
            fn sent(&self, id: &str) -> Vec<String> {
                let items = self.host.core.items(id).unwrap();
                items
                    .into_iter()
                    .filter_map(|i| match i.body {
                        ItemBody::UserMessage { text, .. } => Some(text),
                        _ => None,
                    })
                    .collect()
            }
        }

        fn started(o: &ToolOutcome) -> String {
            let a = o.action.as_ref().unwrap_or_else(|| panic!("{}", o.output));
            assert!(a.detail.as_ref().is_some_and(|d| !d.is_empty()));
            a.agent_id.clone().unwrap()
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_card_goes_from_the_backlog_to_an_agent() {
            let rig = Rig::new();
            let o = rig
                .call(
                    "add_to_backlog",
                    json!({ "title": "Tidy  the\ncart", "notes": "remove old code" }),
                )
                .await;
            assert_eq!(
                o.action.unwrap().summary,
                "Added to the backlog of shop: Tidy the cart"
            );
            let key = project_key(rig.project.to_str().unwrap()).to_string();
            let cards = || rig.host.core.board_cards(&key).unwrap();
            assert_eq!(cards()[0].title, "Tidy the cart");

            // A number means nothing before a list was given.
            let args = json!({ "card": "1", "provider": "grok" });
            let early = rig.call("start_from_work", args.clone()).await;
            assert!(early.output.contains("list_work"), "{}", early.output);
            let list = rig.call("list_work", json!({ "source": "backlog" })).await;
            assert!(list.output.contains("Tidy the cart"));

            let card = rig.call("start_from_work", args.clone()).await;
            let run = card.pending.expect("a card to confirm");
            assert_eq!(
                run.summary,
                "Start Grok agent in shop on the card 'Tidy the cart'"
            );
            assert_eq!(cards().len(), 1, "nothing happens before the user confirms");
            let id = started(&run.run.await);
            let a = rig.host.core.agent(&id).unwrap();
            assert_eq!(a.permission_mode.as_deref(), Some("ask"));
            assert_eq!(a.title, "Tidy the cart");
            assert!(cards().is_empty());
            let gone = rig.call("start_from_work", args).await;
            assert!(gone.pending.is_none() && gone.action.is_none());
            // Taken back: the agent stops and the card is on the board again.
            let undone = undo::undo(&rig.host.core, &rig.host.memory.undo, None).await;
            assert!(undone.unwrap().undone);
            assert_eq!(cards()[0].title, "Tidy the cart");
            assert_eq!(cards()[0].notes, "remove old code");
            rig.idle(&id).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn work_is_handed_over_and_helped_once() {
            let rig = Rig::new();
            let src = rig.agent().await;
            let args = json!({ "agent": src.id, "kind": "review" });
            let (summary, o) = rig.confirmed("hand_off", args.clone()).await;
            assert!(
                summary.contains("second opinion on 'Fix login' from Grok"),
                "{summary}"
            );
            assert!(summary.contains("Do not change files"));
            let id = started(&o);
            let a = rig.host.core.agent(&id).unwrap();
            assert_eq!(a.permission_mode.as_deref(), Some("ask"));
            assert_eq!(a.cwd, src.cwd);
            // The same request again (after a timeout, say) starts nothing.
            let again = rig.call("hand_off", args).await;
            assert!(again.pending.is_none());
            assert!(again.output.contains("alreadyStarted"));
            rig.idle(&id).await;

            let args = json!({ "agent": src.id, "prompt": "write the tests" });
            let (summary, o) = rig.confirmed("start_helper", args).await;
            assert_eq!(
                summary,
                "Start a helper for 'Fix login' (asks before acting): write the tests"
            );
            let helper = started(&o);
            let h = rig.idle(&helper).await;
            assert_eq!(h.parent_id.as_deref(), Some(src.id.as_str()));
            // The main agent acts without asking; one started by voice doesn't.
            assert_eq!(h.permission_mode.as_deref(), Some("ask"));
            let nested = rig
                .call("start_helper", json!({ "agent": helper, "prompt": "x" }))
                .await;
            assert!(nested.pending.is_none());

            // Nothing to set up, nothing reviewed: said, not done.
            for (tool, args) in [
                (
                    "worktree_setup",
                    json!({ "agent": src.id, "action": "skip" }),
                ),
                (
                    "follow_up_on",
                    json!({ "agent": src.id, "what": "review_findings" }),
                ),
            ] {
                let o = rig.call(tool, args).await;
                assert!(o.pending.is_none(), "{tool}");
                assert!(o.output.contains("error"), "{tool}: {}", o.output);
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn changes_come_from_git() {
            let rig = Rig::new();
            let a = rig.agent().await;
            std::fs::write(rig.project.join("a.txt"), "one\nthree\n").unwrap();
            std::fs::write(rig.project.join(".env"), "PASSWORD=hunter2hunter2\n").unwrap();
            let all = rig.call("get_changes", json!({ "agent": a.id })).await;
            assert!(all.output.contains("a.txt"), "{}", all.output);
            assert!(all.output.contains("may hold secrets"));
            let one = rig
                .call("get_changes", json!({ "agent": a.id, "file": "a.txt" }))
                .await;
            assert!(one.output.contains("+three"), "{}", one.output);
            let secret = rig
                .call("get_changes", json!({ "agent": a.id, "file": ".env" }))
                .await;
            assert!(secret.output.contains("error"));
            assert!(!secret.output.contains("hunter2"));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn automations_are_listed_paused_and_run() {
            let rig = Rig::new();
            let mut s = schedule(rig.project.to_str().unwrap(), &[1, 2, 3, 4, 5], None);
            s.account_id = rig.grok();
            let id = rig.host.core.save_schedule(s).unwrap().id;
            let on = || rig.host.core.schedules().unwrap()[0].enabled;

            let early = rig.call("run_automation", json!({ "automation": 1 })).await;
            assert!(early.output.contains("list_automations"));
            let list = rig.call("list_automations", json!({})).await;
            assert!(list.output.contains("Weekdays at 08:30"), "{}", list.output);

            let pause = json!({ "automation": "1", "enabled": false });
            let o = rig.call("set_automation", pause).await;
            assert_eq!(
                o.action.unwrap().summary,
                "Paused the automation 'Nightly tidy'"
            );
            assert!(!on());
            // Switching it back on waits for the user.
            let resume = json!({ "automation": "nightly tidy", "enabled": true });
            let o = rig.call("set_automation", resume).await;
            assert!(!on());
            assert!(o.pending.unwrap().run.await.action.is_some());
            assert!(on());

            let (summary, o) = rig
                .confirmed("run_automation", json!({ "automation": 1 }))
                .await;
            assert_eq!(
                summary,
                "Run the automation 'Nightly tidy' now in shop with Grok (your default for new agents)"
            );
            let agent = started(&o);
            assert_eq!(
                rig.host.core.schedules().unwrap()[0]
                    .last_agent_id
                    .as_deref(),
                Some(agent.as_str()),
                "{id}"
            );
            rig.idle(&agent).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn follow_ups_show_all_that_was_sent() {
            let rig = Rig::new();
            let a = rig.agent().await;
            let only_outside = pr_status::PrPrompt {
                text: String::new(),
                omitted: 2,
            };
            let o = rig.host.propose_comments(a.clone(), &only_outside);
            assert!(o.pending.is_none());
            assert!(o.output.contains("outside the project"));

            let p = pr_status::PrPrompt {
                text: "Fix this: hi".into(),
                omitted: 1,
            };
            let o = rig.host.propose_comments(a.clone(), &p).pending.unwrap();
            assert!(o.summary.contains("without 1 from people outside"));
            let sent = o.run.await.action.unwrap();
            assert_eq!(sent.detail.as_deref(), Some("Fix this: hi"));
            rig.idle(&a.id).await;
        }

        /// The model calls again when an answer is late: the agent gets it once.
        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn a_repeated_follow_up_is_sent_once() {
            let rig = Rig::new();
            let a = rig.custom("mock_modes.py", "normal", &[]).await;
            let p = pr_status::PrPrompt {
                text: "Fix the build".into(),
                omitted: 0,
            };
            let card = |a: &Agent| rig.host.propose_comments(a.clone(), &p).pending.unwrap();
            let (first, second) = (card(&a), card(&a));
            assert!(first.run.await.action.unwrap().ok);
            let again = second.run.await;
            assert!(again.output.contains("alreadySent"), "{}", again.output);
            assert!(again.action.is_none());
            rig.when(&a.id, |a| {
                !a.status.is_busy() && a.queue.is_empty() && !rig.sent(&a.id).is_empty()
            })
            .await;
            assert_eq!(rig.sent(&a.id), ["Fix the build"]);

            // What didn't go out may be tried again.
            let b = rig.agent().await;
            let run = card(&b).run;
            rig.host
                .core
                .delete_agent(&b.id, false, true)
                .await
                .unwrap();
            assert!(!run.await.action.unwrap().ok);
            assert!(rig.host.claim_send(&sent_key(&b.id, "Fix the build")));
        }

        /// A turn would lift the hold, and a new agent would spend past it.
        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn an_agent_at_a_spending_limit_is_left_to_the_user() {
            let rig = Rig::new();
            let a = rig.custom("mock_modes.py", "normal", &[]).await;
            let core = &rig.host.core;
            core.update_settings(|s| {
                s.budget_action = BudgetAction::Pause;
                s.agent_budget_usd = Some(0.4);
            })
            .unwrap();
            let p = pr_status::PrPrompt {
                text: "Fix the build".into(),
                omitted: 0,
            };
            let asks = [
                ("run_review", json!({ "agent": a.id })),
                ("hand_off", json!({ "agent": a.id, "kind": "review" })),
                ("start_helper", json!({ "agent": a.id, "prompt": "x" })),
            ];
            // Cards that were up when the agent came to its limit.
            let mut cards = vec![rig.host.propose_comments(a.clone(), &p).pending.unwrap()];
            for (tool, args) in &asks {
                cards.push(rig.call(tool, args.clone()).await.pending.unwrap());
            }
            core.send_prompt(&a.id, "COST", Vec::new()).await.unwrap();
            let held = rig
                .when(&a.id, |a| a.budget_hold.is_some() && !a.status.is_busy())
                .await;
            for card in cards {
                let kind = card.kind;
                let o = card.run.await;
                assert!(o.output.contains("spending limit"), "{kind}: {}", o.output);
                let action = o.action.unwrap();
                assert!(!action.ok && action.kind == kind, "{kind}");
            }
            // And none is offered now.
            let mut now = vec![rig.host.propose_comments(held, &p)];
            for (tool, args) in asks {
                now.push(rig.call(tool, args).await);
            }
            let question = json!({ "agent": a.id, "question": "why?" });
            now.push(rig.call("ask_about_work", question).await);
            for o in now {
                assert!(o.pending.is_none());
                assert!(o.output.contains("spending limit"), "{}", o.output);
            }
            assert!(core.agent(&a.id).unwrap().budget_hold.is_some());
            assert_eq!(core.agents().unwrap().len(), 1);
            assert_eq!(rig.sent(&a.id), ["COST"]);
        }

        #[cfg(unix)]
        #[tokio::test(flavor = "multi_thread")]
        async fn findings_go_by_the_numbers_the_user_heard() {
            let rig = Rig::new();
            let found: Vec<Value> = ["Alpha", "Beta", "Gamma"]
                .iter()
                .map(|t| {
                    json!({ "severity": "warning", "path": "a.txt", "line": 1,
                            "title": t, "body": format!("{t} is wrong") })
                })
                .collect();
            let found = json!({ "summary": "Three.", "findings": found }).to_string();
            let env = [("MOCK_ROLE", "reviewer"), ("MOCK_REVIEW_RESPONSE", &found)];
            rig.custom("mock_reviewer.py", "reviewer", &env).await;
            let a = rig.custom("mock_modes.py", "normal", &[]).await;
            std::fs::write(rig.project.join("a.txt"), "one\nthree\n").unwrap();
            let core = &rig.host.core;
            core.set_agent_auto_review(
                &a.id,
                Some(AutoReviewConfig {
                    provider: Some(Provider::Custom),
                    custom_agent_id: Some("reviewer".into()),
                    ..Default::default()
                }),
            )
            .unwrap();
            let review = || async {
                core.run_auto_review(&a.id).await.unwrap();
                rig.when(&a.id, |a| {
                    let s = a.auto_review_state.as_ref().unwrap();
                    s.status == AutoReviewStatus::Findings && s.findings.len() == 3
                })
                .await
            };
            let send = |which: Value| {
                let args = json!({ "agent": a.id, "what": "review_findings", "which": which });
                rig.call("follow_up_on", args)
            };

            let reviewed = review().await;
            assert!(send(json!([1])).await.output.contains("get_agent"));
            rig.host.review_told(&reviewed).unwrap();
            for (n, title) in [(1, "Alpha"), (2, "Beta")] {
                let card = send(json!([n])).await.pending.unwrap();
                assert!(card.summary.ends_with(title), "{}", card.summary);
                let detail = card.run.await.action.unwrap().detail.unwrap();
                assert!(detail.contains(&format!("{title} is wrong")));
                // Exactly what the agent gets (by way of the queue while its turn ends).
                rig.when(&a.id, |a| {
                    rig.sent(&a.id).last() == Some(&detail) && !a.status.is_busy()
                })
                .await;
            }
            let gone = send(json!([2])).await;
            assert!(gone.pending.is_none());
            assert!(gone.output.contains("no longer open"), "{}", gone.output);

            // One finding is dismissed on screen while its card is up.
            let card = send(json!([3])).await.pending.unwrap();
            let id = &core
                .agent(&a.id)
                .unwrap()
                .auto_review_state
                .unwrap()
                .findings[0]
                .id;
            core.dismiss_auto_review_finding(&a.id, id).unwrap();
            assert!(card.run.await.output.contains("changed in the meantime"));

            // A new review has a finding-1 of its own.
            review().await;
            assert!(send(json!([1])).await.output.contains("new review"));
            assert_eq!(rig.sent(&a.id).len(), 2);
        }

        /// Skipping a script that waits for approval would be answering for the user.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_setup_that_waits_for_approval_is_answered_on_screen() {
            let rig = Rig::new();
            let core = &rig.host.core;
            let config = rig.project.join(".kvistcode.json");
            let script = json!({ "worktree": { "setupCommand": "true" } });
            std::fs::write(&config, script.to_string()).unwrap();
            let status = |a: &Agent| a.worktree_setup.as_ref().map(|s| s.status);
            let own_copy = || CreateAgentRequest {
                worktree: true,
                ..rig.request()
            };
            let a = rig.create(own_copy()).await;
            rig.when(&a.id, |a| {
                status(a) == Some(WorktreeSetupStatus::NeedsTrust)
            })
            .await;
            for action in ["skip", "retry"] {
                let args = json!({ "agent": a.id, "action": action });
                let o = rig.call("worktree_setup", args).await;
                assert!(o.pending.is_none(), "{action}");
                assert!(o.output.contains("request_approval_review"), "{}", o.output);
            }
            let now = core.agent(&a.id).unwrap();
            assert_eq!(status(&now), Some(WorktreeSetupStatus::NeedsTrust));

            // One that failed can be skipped.
            std::fs::remove_file(&config).unwrap();
            let project = rig.project.to_string_lossy().into_owned();
            core.update_settings(|s| {
                s.project_worktrees.insert(
                    project,
                    ProjectWorktreeConfig {
                        setup_command: Some("exit 7".into()),
                        ..Default::default()
                    },
                );
            })
            .unwrap();
            let b = rig.create(own_copy()).await;
            rig.when(&b.id, |a| status(a) == Some(WorktreeSetupStatus::Failed))
                .await;
            let args = json!({ "agent": b.id, "action": "skip" });
            let (_, o) = rig.confirmed("worktree_setup", args).await;
            assert!(o.action.unwrap().ok);
            assert!(status(&core.agent(&b.id).unwrap()).is_none());
            rig.idle(&b.id).await;
        }
    }
}
