//! Phone-only endpoints that wrap what the desktop app already does: answering a
//! spending-limit hold, the PR/CI chip, searching conversations and the "How agents
//! report" setting. All of them are owner-only (a share link is a read-only view of
//! one conversation and gets none of this), and each calls the same core function as
//! the desktop command it mirrors.

use std::sync::OnceLock;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use kvistcode_core::background::BackgroundTasks;
use kvistcode_core::budget::BudgetChoice;
use kvistcode_core::redact::redact_secrets;
use kvistcode_core::workflow::{WorkflowAgentStatus, WorkflowProgress, WorkflowState};
use kvistcode_core::{
    now_ms, Account, Agent, AgentStatus, Core, ItemBody, ResponseStyle, SearchResults, SubAgent,
    TimelineItem, UsageWindow,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{owner, ApiError, Ctx, Peer};
use crate::pr_status::{PrCache, PrStatus};

/// Conversations returned for one search (the phone shows a short list).
const MAX_SEARCH_GROUPS: usize = 30;
/// Longest search text looked at.
const MAX_QUERY_CHARS: usize = 200;
/// Longest PR title sent to the phone.
const MAX_TITLE_CHARS: usize = 200;

/// "Raise limit / Continue once / Stop" for an agent held at a spending limit. The body
/// is the same `BudgetChoice` the desktop sends. Answering one already handled (from the
/// desktop) is a quiet success, as in the core.
pub(super) async fn budget_resolve(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(choice): Json<BudgetChoice>,
) -> Result<StatusCode, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let core = c.remote.core();
    // A raised project or daily limit lives in the settings; the core sends the desktop
    // window the new copy, so it doesn't keep (and later save) the old one.
    core.budget_resolve(&id, choice).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The PR/CI numbers the phone's chip shows. Kept apart from the agent list because
/// asking GitHub (through `gh`) can take seconds.
pub(super) async fn pr(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let agent = c.remote.core().agent(&id)?;
    Ok(Json(pr_view(&pr_cache().status(&agent, false).await)))
}

/// One cache for the phone and the desktop web app (`commands::github`). (The desktop
/// window has its own; both honour the same per-agent TTLs, so a phone and a window looking
/// at one agent cost two `gh` calls per TTL at most.)
pub(crate) fn pr_cache() -> &'static PrCache {
    static CACHE: OnceLock<PrCache> = OnceLock::new();
    CACHE.get_or_init(PrCache::default)
}

/// What the phone needs of a PR status: no check names or log links, and only a web
/// link it can open.
fn pr_view(status: &PrStatus) -> Value {
    let pr = status.pr.as_ref().map(|pr| {
        json!({
            "number": pr.number,
            "url": Some(&pr.url).filter(|u| u.starts_with("https://") || u.starts_with("http://")),
            "title": pr.title.chars().take(MAX_TITLE_CHARS).collect::<String>(),
            "state": pr.state,
            "review": pr.review,
            "mergeState": pr.merge_state,
            "summary": {
                "passing": pr.summary.passing,
                "failing": pr.summary.failing,
                "pending": pr.summary.pending,
                "overall": pr.summary.overall,
            },
        })
    });
    json!({
        "state": status.state,
        "reason": status.reason,
        "pr": pr,
        "fetchedAt": status.fetched_at,
    })
}

/// An account as the phone gets it: its name, plan and sign-in state, and the usage windows
/// the provider last reported (5-hour, weekly, ...). Never the config folder, the e-mail
/// address or a local server's address, and no key or token (the core doesn't hold them
/// on an account either).
pub(super) fn account_view(a: &Account) -> Value {
    let status = a.status.as_ref();
    let window = |w: &Option<UsageWindow>| {
        w.as_ref().map(|w| {
            json!({
                "usedPercent": w.used_percent,
                "windowMins": w.window_mins,
                "resetsAt": w.resets_at,
            })
        })
    };
    let usage = a.usage.as_ref().map(|u| {
        json!({
            "primary": window(&u.primary),
            "secondary": window(&u.secondary),
            "fable": window(&u.fable),
            "plan": u.plan,
            "updatedAt": u.updated_at,
        })
    });
    json!({
        "id": a.id,
        "name": a.name,
        "provider": a.provider,
        "color": a.color,
        // Lets the phone say a subscription's cost is API-equivalent, not a bill.
        "authKind": a.auth_kind,
        "label": status.and_then(|s| s.label.clone()),
        "plan": status.and_then(|s| s.plan.clone()),
        "loggedIn": status.map(|s| s.logged_in),
        // The tool isn't on the server at all (nothing to sign in to yet).
        "notSetUp": status.is_some_and(|s| s.not_set_up),
        "error": status
            .and_then(|s| s.error.as_deref())
            .map(|e| redact_secrets(e).into_owned()),
        "usage": usage,
    })
}

/// The live `account_updated` event as the phone gets it: `account_view`, plus the sign-in
/// state again under `status`, the shape phones from before 0.5 read from this event.
pub(super) fn account_event(a: &Account) -> Value {
    let mut v = account_view(a);
    let status = a.status.as_ref().map(|_| {
        json!({
            "label": v["label"],
            "plan": v["plan"],
            "loggedIn": v["loggedIn"],
            "notSetUp": v["notSetUp"],
            "error": v["error"],
        })
    });
    v["status"] = status.unwrap_or(Value::Null);
    json!({ "type": "account_updated", "account": v })
}

/// How many days of the usage ledger `/api/usage` sends when the phone doesn't say.
const USAGE_DAYS: u32 = 30;

#[derive(Deserialize)]
pub(super) struct UsageQuery {
    /// Days of history (today is 1); 0 for all of it. Absent: `USAGE_DAYS`.
    #[serde(default)]
    days: Option<u32>,
}

/// The phone's Usage screen: every account with its usage windows, today against the
/// daily limits, and spend per day from the usage ledger (`history`, see
/// `kvistcode_core::UsageRow`). All of it is what the core already holds (providers report
/// their windows while agents run), so asking again costs no provider call.
pub(super) async fn usage(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Query(q): Query<UsageQuery>,
) -> Result<Json<Value>, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let core = c.remote.core();
    let accounts: Vec<Value> = core.accounts()?.iter().map(account_view).collect();
    let days = Some(q.days.unwrap_or(USAGE_DAYS));
    let history = {
        let core = core.clone();
        tokio::task::spawn_blocking(move || core.usage_history(days))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))??
    };
    Ok(Json(json!({
        "accounts": accounts,
        "budget": core.budget_status(),
        "history": history,
        "at": now_ms(),
    })))
}

/// Workflow runs older than this are not looked at (their run is long over): the desktop's
/// `WORKFLOW_WATCH_MAX_AGE_MS`.
const WORKFLOW_MAX_AGE_MS: i64 = 12 * 3_600_000;
/// The newest this many runs of an agent are counted (the desktop's `WORKFLOW_WATCH_MAX`).
const WORKFLOW_MAX_RUNS: usize = 3;
/// How many of an agent's newest timeline items are searched for workflow launches.
const WORKFLOW_TAIL_ITEMS: usize = 80;

/// Background work still running for agents whose own turn has ended: Workflow runs they
/// launched, and commands, helpers and monitors they started in the background.
/// Counts only (no agent names, steps, commands or paths), so owners and share-link viewers
/// (for the one agent they can see) both get it. Keyed by agent id; agents with nothing
/// running are left out.
pub(super) async fn background(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let scope = c.auth(&peer, &headers)?;
    let core = c.remote.core();
    let agents = tokio::task::spawn_blocking(move || {
        let now = now_ms();
        let mut out = serde_json::Map::new();
        for agent in core.agents()? {
            // Only a finished turn can be "done, but": a working agent is simply working.
            if !scope.can_see(&agent.id)
                || agent.archived
                || agent.status != AgentStatus::Idle
                || now - agent.last_activity_at > WORKFLOW_MAX_AGE_MS
            {
                continue;
            }
            let tail = core.items_page(&agent.id, None, WORKFLOW_TAIL_ITEMS)?;
            let calls = recent_workflow_calls(&tail, now);
            let runs: Vec<WorkflowProgress> = calls
                .iter()
                .filter_map(|id| core.workflow_progress(&agent.id, id).ok())
                .collect();
            let tasks = core.background_tasks(&agent.id).unwrap_or_default();
            if let Some(b) = with_tasks(background_summary(&runs), &tasks) {
                out.insert(agent.id, b);
            }
        }
        anyhow::Ok(out)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(json!({ "agents": agents })))
}

/// Whether an agent whose turn is over still has work running that ends with its process:
/// commands, helpers and workflow runs. Not monitors, which only watch. Blocking.
pub fn background_work(core: &Core, agent: &Agent) -> bool {
    let now = now_ms();
    if agent.archived
        || !agent.running
        || agent.status != AgentStatus::Idle
        || now - agent.last_activity_at > WORKFLOW_MAX_AGE_MS
    {
        return false;
    }
    let tasks = core.background_tasks(&agent.id).unwrap_or_default();
    if tasks.commands + tasks.helpers > 0 {
        return true;
    }
    let Ok(tail) = core.items_page(&agent.id, None, WORKFLOW_TAIL_ITEMS) else {
        return false;
    };
    recent_workflow_calls(&tail, now)
        .iter()
        .filter_map(|id| core.workflow_progress(&agent.id, id).ok())
        .any(|p| p.state == WorkflowState::Running)
}

/// Tool-call ids of the agent's newest workflow launches (newest first) among `items`.
fn recent_workflow_calls(items: &[TimelineItem], now: i64) -> Vec<String> {
    items
        .iter()
        .rev()
        .filter(|it| now - it.ts < WORKFLOW_MAX_AGE_MS)
        .filter_map(|it| match &it.body {
            ItemBody::ToolCall {
                tool_call_id,
                subagent:
                    Some(SubAgent {
                        workflow: Some(_), ..
                    }),
                ..
            } => Some(tool_call_id.clone()),
            _ => None,
        })
        .take(WORKFLOW_MAX_RUNS)
        .collect()
}

/// `{ workflows, working, total }` over the runs that are still going; None when none is.
/// Same rule as the desktop's `computeBackground`: only a report that says "running" counts
/// (quiet or unreadable runs are not claimed).
fn background_summary(runs: &[WorkflowProgress]) -> Option<Value> {
    let running: Vec<&WorkflowProgress> = runs
        .iter()
        .filter(|p| p.state == WorkflowState::Running)
        .collect();
    if running.is_empty() {
        return None;
    }
    let total: usize = running.iter().map(|p| p.agents.len()).sum();
    let working: usize = running
        .iter()
        .flat_map(|p| &p.agents)
        .filter(|a| a.status == WorkflowAgentStatus::Working)
        .count();
    Some(json!({ "workflows": running.len(), "working": working, "total": total }))
}

/// The workflow summary with the agent's running background tasks added (`commands`,
/// `helpers`, `monitors`, counts only); None when neither has anything running.
fn with_tasks(summary: Option<Value>, tasks: &BackgroundTasks) -> Option<Value> {
    if tasks.total() == 0 {
        return summary;
    }
    let mut v = summary.unwrap_or_else(|| json!({ "workflows": 0, "working": 0, "total": 0 }));
    v["commands"] = json!(tasks.commands);
    v["helpers"] = json!(tasks.helpers);
    v["monitors"] = json!(tasks.monitors);
    Some(v)
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// Full-text search over every conversation, grouped by agent (best match first). Hits
/// carry `\u{1}` / `\u{2}` around each matched word, as on the desktop.
pub(super) async fn search(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> Result<Json<SearchResults>, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let core = c.remote.core();
    let text: String = q.q.trim().chars().take(MAX_QUERY_CHARS).collect();
    let mut results = tokio::task::spawn_blocking(move || {
        let known: std::collections::HashSet<String> =
            core.agents()?.into_iter().map(|a| a.id).collect();
        let mut results = core.search_conversations(&text)?;
        // Hits of agents the phone can't open (just deleted) are noise.
        results.groups.retain(|g| known.contains(&g.agent_id));
        anyhow::Ok(results)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    if results.groups.len() > MAX_SEARCH_GROUPS {
        results.groups.truncate(MAX_SEARCH_GROUPS);
        results.truncated = true;
    }
    Ok(Json(results))
}

#[derive(Deserialize)]
pub(super) struct StyleBody {
    style: ResponseStyle,
}

/// "How agents report": concise, balanced or detailed. Applies to new agents and to
/// existing ones the next time their session resumes, like the desktop setting.
pub(super) async fn set_response_style(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Json(body): Json<StyleBody>,
) -> Result<StatusCode, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let core = c.remote.core();
    // The core sends the desktop window the new settings.
    core.update_settings(|s| s.response_style = body.style)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DailyBudgetBody {
    /// Dollars per day; `null` removes the limit. Required, so a body without it (or with a
    /// misspelled key) is refused instead of silently removing the limit.
    #[serde(deserialize_with = "Option::deserialize")]
    usd: Option<f64>,
}

/// The daily spending limit (the desktop's Settings → Budgets "Daily" field). The headless
/// server has no other place to set it. Validation is the settings' own.
pub(super) async fn set_daily_budget(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Json(body): Json<DailyBudgetBody>,
) -> Result<StatusCode, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let core = c.remote.core();
    // The core sends the desktop window the new settings.
    core.update_settings(|s| s.daily_budget_usd = body.usd)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr_status::{ChecksSummary, PrInfo};
    #[cfg(unix)]
    use kvistcode_core::KvistcodeEvent;

    fn info(url: &str) -> PrInfo {
        PrInfo {
            number: 42,
            url: url.into(),
            title: "t".repeat(500),
            state: "open",
            review: Some("approved"),
            mergeable: Some("MERGEABLE"),
            merge_state: Some("clean"),
            base: Some("main".into()),
            head_sha: None,
            unresolved_threads: Some(3),
            checks: vec![crate::pr_status::Check {
                name: "build".into(),
                workflow: Some("CI".into()),
                status: "failing",
                url: Some("https://example.com/run/1".into()),
                run_id: Some("1".into()),
                duration_secs: Some(9),
            }],
            summary: ChecksSummary {
                passing: 4,
                failing: 1,
                pending: 2,
                overall: "failing",
            },
        }
    }

    fn status(pr: Option<PrInfo>) -> PrStatus {
        PrStatus {
            state: if pr.is_some() { "ok" } else { "none" },
            reason: None,
            pr,
            fetched_at: 7,
        }
    }

    #[test]
    fn the_phone_gets_counts_not_check_details() {
        let v = pr_view(&status(Some(info("https://github.com/o/r/pull/42"))));
        assert_eq!(v["state"], "ok");
        assert_eq!(v["pr"]["number"], 42);
        assert_eq!(v["pr"]["url"], "https://github.com/o/r/pull/42");
        assert_eq!(v["pr"]["state"], "open");
        assert_eq!(v["pr"]["review"], "approved");
        assert_eq!(v["pr"]["mergeState"], "clean");
        assert_eq!(v["pr"]["summary"]["passing"], 4);
        assert_eq!(v["pr"]["summary"]["failing"], 1);
        assert_eq!(v["pr"]["summary"]["pending"], 2);
        assert_eq!(v["pr"]["summary"]["overall"], "failing");
        assert_eq!(v["pr"]["title"].as_str().unwrap().len(), MAX_TITLE_CHARS);
        let text = v.to_string();
        assert!(!text.contains("example.com/run"), "no log links: {text}");
        assert!(!text.contains("build"), "no check names: {text}");
    }

    #[test]
    fn only_web_links_reach_the_phone() {
        for bad in ["javascript:alert(1)", "file:///etc/passwd", ""] {
            let v = pr_view(&status(Some(info(bad))));
            assert!(v["pr"]["url"].is_null(), "{bad}");
        }
        let none = pr_view(&status(None));
        assert_eq!(none["state"], "none");
        assert!(none["pr"].is_null());
    }

    // ---- the endpoints, over a real server --------------------------------------

    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::time::Duration;

    #[cfg(unix)]
    use kvistcode_core::budget::BudgetAction;
    #[cfg(unix)]
    use kvistcode_core::{
        AgentStatus, Core, CreateAgentRequest, CustomAgent, EventSink, Provider, RemoteSettings,
    };
    #[cfg(unix)]
    use parking_lot::Mutex;

    #[cfg(unix)]
    use crate::Remote;

    #[cfg(unix)]
    const TESTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../kvistcode-core/tests");
    #[cfg(unix)]
    #[derive(Default)]
    struct Recorder(Mutex<Vec<KvistcodeEvent>>);
    #[cfg(unix)]
    impl EventSink for Recorder {
        fn emit(&self, event: KvistcodeEvent) {
            self.0.lock().push(event);
        }
    }

    #[cfg(unix)]
    struct Rig {
        core: Core,
        remote: Arc<Remote>,
        events: Arc<Recorder>,
        base: String,
        owner: String,
        dir: std::path::PathBuf,
    }

    /// A core with a mock agent (each "COST" turn reports $0.50) that pauses at a limit,
    /// behind a real remote server, with one paired phone.
    #[cfg(unix)]
    async fn rig() -> Rig {
        let dir = std::env::temp_dir().join(format!("kvistcode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let events = Arc::new(Recorder::default());
        let core = Core::open(dir.join("data"), events.clone()).unwrap();
        let mut settings = core.settings().unwrap();
        settings.custom_agents = vec![CustomAgent {
            id: "mock".into(),
            name: "Mock".into(),
            command: "python3".into(),
            args: vec![format!("{TESTS}/mock_modes.py"), "normal".into()],
            env: vec![],
            color: "#B39DDB".into(),
            enabled: true,
        }];
        settings.budget_action = BudgetAction::Pause;
        settings.agent_budget_usd = Some(0.4);
        core.save_settings(settings).unwrap();
        let remote = Remote::new(
            core.clone(),
            "0.0.0".into(),
            dir.join("data"),
            tokio::runtime::Handle::current(),
        );
        let mut port = 0;
        for _ in 0..5 {
            port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            remote
                .apply(&RemoteSettings {
                    enabled: true,
                    lan: false,
                    port,
                    ..Default::default()
                })
                .await;
            if remote.status().running {
                break;
            }
        }
        assert!(remote.status().running, "{:?}", remote.status().error);
        let owner = remote.add_device("Pixel").unwrap();
        Rig {
            core,
            remote,
            events,
            base: format!("http://127.0.0.1:{port}"),
            owner,
            dir,
        }
    }

    #[cfg(unix)]
    impl Rig {
        async fn call(
            &self,
            method: &'static str,
            path: &str,
            token: Option<&str>,
            body: Option<Value>,
        ) -> (u16, String) {
            let url = format!("{}{path}", self.base);
            let auth = token.map(|t| format!("Bearer {t}"));
            tokio::task::spawn_blocking(move || {
                let agent = ureq::Agent::new_with_config(
                    ureq::Agent::config_builder()
                        .http_status_as_error(false)
                        .timeout_global(Some(Duration::from_secs(20)))
                        .build(),
                );
                let mut res = if method == "GET" {
                    let mut req = agent.get(&url);
                    if let Some(a) = &auth {
                        req = req.header("Authorization", a);
                    }
                    req.call().unwrap()
                } else {
                    let mut req = agent.post(&url);
                    if let Some(a) = &auth {
                        req = req.header("Authorization", a);
                    }
                    let body = serde_json::to_vec(&body.unwrap_or(json!({}))).unwrap();
                    req.header("Content-Type", "application/json")
                        .send(&body[..])
                        .unwrap()
                };
                (
                    res.status().as_u16(),
                    res.body_mut().read_to_string().unwrap_or_default(),
                )
            })
            .await
            .unwrap()
        }

        /// The token of a read-only link to `agent_id`.
        fn viewer(&self, agent_id: &str) -> String {
            let share = self.remote.create_share(agent_id, Some(1)).unwrap();
            share
                .url
                .unwrap()
                .rsplit("#token=")
                .next()
                .unwrap()
                .to_string()
        }

        /// Starts a mock agent whose first turn goes over the limit, and waits for the hold.
        async fn held_agent(&self, prompt: &str) -> kvistcode_core::Agent {
            let account = self
                .core
                .accounts()
                .unwrap()
                .into_iter()
                .find(|a| a.provider == Provider::Custom)
                .unwrap();
            let project = self.dir.join("project");
            std::fs::create_dir_all(&project).unwrap();
            let agent = self
                .core
                .create_agent(CreateAgentRequest {
                    provider: Provider::Custom,
                    account_id: account.id,
                    project_path: project.to_string_lossy().into_owned(),
                    prompt: prompt.into(),
                    title: None,
                    worktree: false,
                    model: None,
                    group_id: None,
                    custom_agent_id: Some("mock".into()),
                    permission_mode: None,
                    attachments: vec![],
                    config_choices: Default::default(),
                    base_ref: None,
                })
                .await
                .unwrap();
            for _ in 0..200 {
                let a = self.core.agent(&agent.id).unwrap();
                if a.budget_hold.is_some() && a.status == AgentStatus::Idle {
                    return a;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("the agent was never held");
        }

        async fn finish(self) {
            self.core.shutdown().await;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_hold_is_answered_from_the_phone() {
        let rig = rig().await;
        let held = rig.held_agent("COST one").await;
        let other = rig.held_agent("COST two").await;
        let path = format!("/api/agents/{}/budget", held.id);
        let owner = rig.owner.clone();

        // The phone sees the hold in the agent list, with the fields to render it.
        let (code, body) = rig.call("GET", "/api/state", Some(&owner), None).await;
        assert_eq!(code, 200);
        let state: Value = serde_json::from_str(&body).unwrap();
        let listed = state["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == held.id.as_str())
            .unwrap();
        assert_eq!(listed["budgetHold"]["scope"], "agent");
        assert_eq!(listed["budgetHold"]["metric"], "cost");
        assert_eq!(listed["budgetHold"]["cap"], 0.4);

        // No token, and a read-only link, are refused before anything changes.
        let raise = json!({ "action": "raise", "by": 1.0 });
        assert_eq!(
            rig.call("POST", &path, None, Some(raise.clone())).await.0,
            401
        );
        let viewer = rig.viewer(&held.id);
        let (code, _) = rig
            .call("POST", &path, Some(&viewer), Some(raise.clone()))
            .await;
        assert_eq!(code, 403);
        assert!(rig.core.agent(&held.id).unwrap().budget_hold.is_some());
        // ...and a viewer is not shown the hold at all.
        let (_, body) = rig.call("GET", "/api/state", Some(&viewer), None).await;
        assert!(!body.contains("budgetHold"), "{body}");

        // Nonsense is refused: an unknown action, a raise that stays under the spend.
        let (code, _) = rig
            .call(
                "POST",
                &path,
                Some(&owner),
                Some(json!({ "action": "nope" })),
            )
            .await;
        assert!((400..500).contains(&code), "{code}");
        let (code, body) = rig
            .call(
                "POST",
                &path,
                Some(&owner),
                Some(json!({ "action": "raise", "by": 0.05 })),
            )
            .await;
        assert_eq!(code, 400, "{body}");
        assert!(body.contains("still under"), "{body}");
        let (code, _) = rig
            .call(
                "POST",
                "/api/agents/nope/budget",
                Some(&owner),
                Some(raise.clone()),
            )
            .await;
        assert_eq!(code, 404);
        assert!(rig.core.agent(&held.id).unwrap().budget_hold.is_some());

        // Raise it: the hold is gone, the agent has its own higher limit.
        let (code, body) = rig.call("POST", &path, Some(&owner), Some(raise)).await;
        assert_eq!(code, 204, "{body}");
        let a = rig.core.agent(&held.id).unwrap();
        assert!(a.budget_hold.is_none());
        assert_eq!(a.budget.and_then(|b| b.usd), Some(1.4));
        // The desktop window is told, so it doesn't keep an older copy of the settings.
        assert!(rig
            .events
            .0
            .lock()
            .iter()
            .any(|e| matches!(e, KvistcodeEvent::SettingsChanged { .. })));
        // The other agent is untouched. Answering twice is harmless.
        assert!(rig.core.agent(&other.id).unwrap().budget_hold.is_some());
        let (code, _) = rig
            .call(
                "POST",
                &path,
                Some(&owner),
                Some(json!({ "action": "continue_once" })),
            )
            .await;
        assert_eq!(code, 204);

        // Stop dismisses the other one without raising anything.
        let (code, _) = rig
            .call(
                "POST",
                &format!("/api/agents/{}/budget", other.id),
                Some(&owner),
                Some(json!({ "action": "stop" })),
            )
            .await;
        assert_eq!(code, 204);
        let b = rig.core.agent(&other.id).unwrap();
        assert!(b.budget_hold.is_none());
        assert!(b.acknowledged_at.is_some());
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn continuing_once_clears_the_hold() {
        let rig = rig().await;
        let held = rig.held_agent("COST one").await;
        let owner = rig.owner.clone();
        let (code, _) = rig
            .call(
                "POST",
                &format!("/api/agents/{}/budget", held.id),
                Some(&owner),
                Some(json!({ "action": "continue_once" })),
            )
            .await;
        assert_eq!(code, 204);
        assert!(rig.core.agent(&held.id).unwrap().budget_hold.is_none());
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_pr_chip_is_owner_only_and_quiet_without_a_branch() {
        let rig = rig().await;
        let held = rig.held_agent("COST one").await;
        let path = format!("/api/agents/{}/pr", held.id);
        let owner = rig.owner.clone();
        assert_eq!(rig.call("GET", &path, None, None).await.0, 401);
        let viewer = rig.viewer(&held.id);
        assert_eq!(rig.call("GET", &path, Some(&viewer), None).await.0, 403);
        // A folder that isn't a branch has no PR (and `gh` is never asked).
        let (code, body) = rig.call("GET", &path, Some(&owner), None).await;
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["state"], "none");
        assert!(v["pr"].is_null());
        assert_eq!(
            rig.call("GET", "/api/agents/nope/pr", Some(&owner), None)
                .await
                .0,
            404
        );
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn search_finds_conversations_for_the_owner_only() {
        let rig = rig().await;
        let held = rig.held_agent("COST one").await;
        let owner = rig.owner.clone();
        assert_eq!(
            rig.call("GET", "/api/search?q=reply", None, None).await.0,
            401
        );
        let viewer = rig.viewer(&held.id);
        assert_eq!(
            rig.call("GET", "/api/search?q=reply", Some(&viewer), None)
                .await
                .0,
            403,
            "a share link can't search other conversations"
        );

        let (code, body) = rig
            .call("GET", "/api/search?q=reply", Some(&owner), None)
            .await;
        assert_eq!(code, 200, "{body}");
        let found: Value = serde_json::from_str(&body).unwrap();
        let groups = found["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1, "{body}");
        assert_eq!(groups[0]["agentId"], held.id.as_str());
        let hit = &groups[0]["hits"][0];
        assert!(
            hit["snippet"].as_str().unwrap().contains('\u{1}'),
            "matched words are marked"
        );
        assert!(hit["itemId"].is_string());

        // Nothing typed, or nothing matching, is an empty list rather than an error.
        for path in ["/api/search", "/api/search?q=", "/api/search?q=zzzzqqqq"] {
            let (code, body) = rig.call("GET", path, Some(&owner), None).await;
            assert_eq!(code, 200, "{path}");
            let v: Value = serde_json::from_str(&body).unwrap();
            assert!(v["groups"].as_array().unwrap().is_empty(), "{path}: {body}");
        }
        // A huge query is cut, not refused or slow.
        let long = "reply%20".repeat(2_000);
        let (code, _) = rig
            .call("GET", &format!("/api/search?q={long}"), Some(&owner), None)
            .await;
        assert_eq!(code, 200);
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_response_style_can_be_set_from_the_phone() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        let (_, body) = rig.call("GET", "/api/state", Some(&owner), None).await;
        let state: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(state["responseStyle"], "concise");

        let set = json!({ "style": "detailed" });
        assert_eq!(
            rig.call("POST", "/api/response-style", None, Some(set.clone()))
                .await
                .0,
            401
        );
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        assert_eq!(
            rig.call(
                "POST",
                "/api/response-style",
                Some(&viewer),
                Some(set.clone())
            )
            .await
            .0,
            403
        );
        assert_eq!(
            rig.core.settings().unwrap().response_style,
            ResponseStyle::Concise
        );
        let (_, body) = rig.call("GET", "/api/state", Some(&viewer), None).await;
        let seen: Value = serde_json::from_str(&body).unwrap();
        assert!(seen["responseStyle"].is_null(), "{body}");

        let (code, _) = rig
            .call(
                "POST",
                "/api/response-style",
                Some(&owner),
                Some(json!({ "style": "loud" })),
            )
            .await;
        assert!(
            (400..500).contains(&code),
            "an unknown style is refused: {code}"
        );
        assert_eq!(
            rig.core.settings().unwrap().response_style,
            ResponseStyle::Concise
        );

        let (code, body) = rig
            .call("POST", "/api/response-style", Some(&owner), Some(set))
            .await;
        assert_eq!(code, 204, "{body}");
        let settings = rig.core.settings().unwrap();
        assert_eq!(settings.response_style, ResponseStyle::Detailed);
        // Nothing else in the settings moved.
        assert_eq!(settings.agent_budget_usd, Some(0.4));
        assert!(rig.events.0.lock().iter().any(|e| matches!(
            e,
            KvistcodeEvent::SettingsChanged { settings, .. } if settings.response_style == ResponseStyle::Detailed
        )));
        let (_, body) = rig.call("GET", "/api/state", Some(&owner), None).await;
        let state: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(state["responseStyle"], "detailed");
        rig.finish().await;
    }

    /// Stands in for the headless server's updater.
    #[cfg(unix)]
    struct FakeUpdater(Mutex<Vec<String>>);

    #[cfg(unix)]
    impl crate::ServerUpdate for FakeUpdater {
        fn status(&self) -> Value {
            json!({ "current": "1.0.0", "calls": *self.0.lock() })
        }
        fn check(&self) {
            self.0.lock().push("check".into());
        }
        fn install(&self, now: bool) -> Result<(), String> {
            self.0.lock().push(format!("install now={now}"));
            if now {
                Err("busy".into())
            } else {
                Ok(())
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn server_updates_are_for_owners_of_the_headless_server_only() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        // The desktop app has no updater here: it updates itself.
        let (code, _) = rig
            .call("GET", "/api/server-update", Some(&owner), None)
            .await;
        assert_eq!(code, 404);

        let fake = Arc::new(FakeUpdater(Mutex::new(Vec::new())));
        rig.remote.set_updater(fake.clone());
        assert_eq!(
            rig.call("GET", "/api/server-update", None, None).await.0,
            401
        );
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        for (method, path) in [
            ("GET", "/api/server-update"),
            ("POST", "/api/server-update"),
            ("POST", "/api/server-update/check"),
        ] {
            let (code, _) = rig.call(method, path, Some(&viewer), None).await;
            assert_eq!(code, 403, "{method} {path}");
        }
        assert!(fake.0.lock().is_empty());

        let (code, body) = rig
            .call("GET", "/api/server-update", Some(&owner), None)
            .await;
        assert_eq!(code, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["current"],
            "1.0.0"
        );
        let (code, _) = rig
            .call("POST", "/api/server-update/check", Some(&owner), None)
            .await;
        assert_eq!(code, 200);
        let (code, _) = rig
            .call("POST", "/api/server-update", Some(&owner), None)
            .await;
        assert_eq!(code, 200);
        let (code, body) = rig
            .call(
                "POST",
                "/api/server-update",
                Some(&owner),
                Some(json!({ "now": true })),
            )
            .await;
        assert_eq!(code, 409);
        assert!(body.contains("busy"), "{body}");
        let (code, _) = rig
            .call(
                "POST",
                "/api/server-update",
                Some(&owner),
                Some(json!({ "nwo": true })),
            )
            .await;
        assert!((400..500).contains(&code));
        assert_eq!(
            *fake.0.lock(),
            ["check", "install now=false", "install now=true"]
        );
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_daily_limit_can_be_set_from_the_browser() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        let set = json!({ "usd": 12.5 });
        assert_eq!(
            rig.call("POST", "/api/daily-budget", None, Some(set.clone()))
                .await
                .0,
            401
        );
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        assert_eq!(
            rig.call(
                "POST",
                "/api/daily-budget",
                Some(&viewer),
                Some(set.clone())
            )
            .await
            .0,
            403
        );
        for bad in [
            json!({ "usd": 0 }),
            json!({ "usd": -3 }),
            json!({ "usd": "a" }),
            json!({}),
            json!({ "usdd": 5 }),
        ] {
            let (code, _) = rig
                .call("POST", "/api/daily-budget", Some(&owner), Some(bad.clone()))
                .await;
            assert!((400..500).contains(&code), "{bad} is refused: {code}");
        }
        let before = rig.core.settings().unwrap().daily_budget_usd;

        let (code, body) = rig
            .call("POST", "/api/daily-budget", Some(&owner), Some(set))
            .await;
        assert_eq!(code, 204, "{body}");
        assert_ne!(before, Some(12.5));
        let settings = rig.core.settings().unwrap();
        assert_eq!(settings.daily_budget_usd, Some(12.5));
        assert_eq!(settings.agent_budget_usd, Some(0.4));
        let (_, body) = rig.call("GET", "/api/usage", Some(&owner), None).await;
        let usage: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(usage["budget"]["dailyBudgetUsd"], 12.5);

        let (code, _) = rig
            .call(
                "POST",
                "/api/daily-budget",
                Some(&owner),
                Some(json!({ "usd": null })),
            )
            .await;
        assert_eq!(code, 204);
        assert_eq!(rig.core.settings().unwrap().daily_budget_usd, None);
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn background_work_needs_a_token_and_is_empty_without_workflows() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        assert_eq!(rig.call("GET", "/api/background", None, None).await.0, 401);
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        for token in [&owner, &viewer] {
            let (code, body) = rig.call("GET", "/api/background", Some(token), None).await;
            assert_eq!(code, 200, "{body}");
            let v: Value = serde_json::from_str(&body).unwrap();
            assert!(v["agents"].as_object().unwrap().is_empty(), "{body}");
        }
        rig.finish().await;
    }

    fn launch(id: &str, ts: i64, workflow: bool) -> TimelineItem {
        TimelineItem {
            id: format!("i-{id}"),
            agent_id: "a".into(),
            seq: ts,
            ts,
            body: ItemBody::ToolCall {
                tool_call_id: id.into(),
                title: "Workflow".into(),
                tool_kind: kvistcode_core::ToolKind::Other,
                status: kvistcode_core::ToolStatus::Completed,
                locations: vec![],
                diffs: vec![],
                output: String::new(),
                command: None,
                images: vec![],
                subagent: Some(SubAgent {
                    workflow: workflow.then(Default::default),
                    ..SubAgent::default()
                }),
                parent_tool_call_id: None,
            },
        }
    }

    fn run(state: WorkflowState, working: usize, finished: usize) -> WorkflowProgress {
        let agent = |status| kvistcode_core::workflow::WorkflowAgent {
            id: "w".into(),
            label: "w".into(),
            phase: None,
            status,
            tool_calls: 0,
            latest: None,
            idle_secs: None,
        };
        let mut agents = vec![agent(WorkflowAgentStatus::Working); working];
        agents.extend(vec![agent(WorkflowAgentStatus::Finished); finished]);
        WorkflowProgress {
            run_id: None,
            state,
            agents,
        }
    }

    #[test]
    fn only_recent_workflow_launches_are_looked_at() {
        let now = 100 * 3_600_000;
        let items = [
            launch("old", now - WORKFLOW_MAX_AGE_MS - 1, true),
            launch("plain", now - 5, false),
            launch("a", now - 4_000, true),
            launch("b", now - 3_000, true),
            launch("c", now - 2_000, true),
            launch("d", now - 1_000, true),
        ];
        // Newest first, capped, and a sub-agent that is not a workflow is skipped.
        assert_eq!(recent_workflow_calls(&items, now), ["d", "c", "b"]);
        assert!(recent_workflow_calls(&items[..2], now).is_empty());
    }

    #[test]
    fn the_background_summary_counts_only_runs_that_are_running() {
        assert!(background_summary(&[]).is_none());
        assert!(
            background_summary(&[
                run(WorkflowState::Finished, 0, 5),
                run(WorkflowState::Unknown, 0, 2)
            ])
            .is_none(),
            "finished and quiet runs are not claimed"
        );
        let v = background_summary(&[
            run(WorkflowState::Running, 3, 2),
            run(WorkflowState::Finished, 0, 4),
            run(WorkflowState::Running, 0, 0),
        ])
        .unwrap();
        assert_eq!(v, json!({ "workflows": 2, "working": 3, "total": 5 }));
    }

    #[test]
    fn background_tasks_are_added_as_counts() {
        let none = BackgroundTasks::default();
        assert!(with_tasks(None, &none).is_none());
        let wf = json!({ "workflows": 1, "working": 2, "total": 3 });
        assert_eq!(with_tasks(Some(wf.clone()), &none), Some(wf.clone()));
        let tasks = BackgroundTasks {
            commands: 1,
            helpers: 2,
            monitors: 0,
        };
        assert_eq!(
            with_tasks(None, &tasks),
            Some(json!({ "workflows": 0, "working": 0, "total": 0,
                "commands": 1, "helpers": 2, "monitors": 0 }))
        );
        assert_eq!(
            with_tasks(Some(wf), &tasks),
            Some(json!({ "workflows": 1, "working": 2, "total": 3,
                "commands": 1, "helpers": 2, "monitors": 0 }))
        );
    }

    /// An account with everything set, including what must never reach a phone.
    fn full_account() -> kvistcode_core::Account {
        let window = |used: f64, mins: i64| {
            Some(UsageWindow {
                used_percent: used,
                window_mins: Some(mins),
                resets_at: Some(1_800_000_000_000),
            })
        };
        kvistcode_core::Account {
            id: "acc-1".into(),
            provider: kvistcode_core::Provider::Claude,
            name: "Work".into(),
            color: "#4FC3F7".into(),
            auth_kind: kvistcode_core::AuthKind::Oauth,
            is_system: false,
            config_dir: Some("/home/someone/.kvistcode/profiles/work".into()),
            created_at: 1,
            status: Some(kvistcode_core::AccountStatus {
                logged_in: true,
                label: Some("Claude Max".into()),
                email: Some("someone@example.com".into()),
                plan: Some("max".into()),
                checked_at: 2,
                error: Some("Sign-in failed: Authorization: Bearer abcdef0123456789abcdef".into()),
                not_set_up: false,
            }),
            usage: Some(kvistcode_core::AccountUsage {
                primary: window(42.5, 300),
                secondary: window(71.0, 10_080),
                fable: None,
                plan: Some("max".into()),
                updated_at: 3,
            }),
            local: Some(kvistcode_core::LocalServer {
                kind: kvistcode_core::LocalKind::Custom,
                base_url: "http://gpu-box.internal:8000/v1".into(),
            }),
        }
    }

    #[test]
    fn an_account_goes_to_the_phone_with_its_usage_and_nothing_private() {
        let v = account_view(&full_account());
        assert_eq!(v["id"], "acc-1");
        assert_eq!(v["name"], "Work");
        assert_eq!(v["provider"], "claude");
        assert_eq!(v["authKind"], "oauth");
        assert_eq!(v["label"], "Claude Max");
        assert_eq!(v["plan"], "max");
        assert_eq!(v["loggedIn"], true);
        assert_eq!(v["notSetUp"], false);
        assert_eq!(
            v["usage"],
            json!({
                "primary": { "usedPercent": 42.5, "windowMins": 300, "resetsAt": 1_800_000_000_000_i64 },
                "secondary": { "usedPercent": 71.0, "windowMins": 10_080, "resetsAt": 1_800_000_000_000_i64 },
                "fable": null,
                "plan": "max",
                "updatedAt": 3,
            })
        );
        // Exactly these fields: a field added to `Account` later is not sent by accident.
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "authKind", "color", "error", "id", "label", "loggedIn", "name", "notSetUp",
                "plan", "provider", "usage"
            ]
        );
        let text = v.to_string();
        for private in [
            "someone@example.com",
            "/home/someone",
            "gpu-box",
            "abcdef0123456789abcdef",
        ] {
            assert!(!text.contains(private), "{private} leaked: {text}");
        }
        assert!(v["error"].as_str().unwrap().starts_with("Sign-in failed"));

        // Not checked yet, nothing reported: unknown sign-in, no usage.
        let mut bare = full_account();
        bare.status = None;
        bare.usage = None;
        let v = account_view(&bare);
        assert!(v["loggedIn"].is_null());
        assert!(v["usage"].is_null());
        assert!(v["plan"].is_null());
    }

    #[test]
    fn the_live_account_event_carries_nothing_private_either() {
        let v = account_event(&full_account());
        assert_eq!(v["type"], "account_updated");
        // Same shape as the core's event, so older phones still read the sign-in state.
        assert_eq!(v["account"]["status"]["label"], "Claude Max");
        assert_eq!(v["account"]["status"]["loggedIn"], true);
        assert_eq!(v["account"]["usage"]["primary"]["usedPercent"], 42.5);
        let text = v.to_string();
        for private in [
            "someone@example.com",
            "/home/someone",
            "gpu-box",
            "abcdef0123456789abcdef",
        ] {
            assert!(!text.contains(private), "{private} leaked: {text}");
        }
        assert_eq!(
            serde_json::to_value(kvistcode_core::KvistcodeEvent::AccountUpdated {
                account: full_account()
            })
            .unwrap()["type"],
            v["type"]
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn usage_is_owner_only_and_reads_what_the_desktop_holds() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        assert_eq!(rig.call("GET", "/api/usage", None, None).await.0, 401);
        assert_eq!(
            rig.call("GET", "/api/usage", Some("not-a-token"), None)
                .await
                .0,
            401
        );
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        assert_eq!(
            rig.call("GET", "/api/usage", Some(&viewer), None).await.0,
            403
        );

        let mut settings = rig.core.settings().unwrap();
        settings.daily_budget_usd = Some(20.0);
        rig.core.save_settings(settings).unwrap();
        let (code, body) = rig.call("GET", "/api/usage", Some(&owner), None).await;
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let known = rig.core.accounts().unwrap();
        let accounts = v["accounts"].as_array().unwrap();
        assert_eq!(accounts.len(), known.len());
        for (sent, account) in accounts.iter().zip(&known) {
            assert_eq!(sent["id"], account.id.as_str());
            assert_eq!(sent["name"], account.name.as_str());
            let sent = sent.as_object().unwrap();
            assert!(sent.contains_key("usage") && sent.contains_key("loggedIn"));
            for private in ["configDir", "status", "email", "local", "isSystem"] {
                assert!(!sent.contains_key(private), "{private} was sent");
            }
        }
        // The held agent's turn cost $0.50, counted toward today.
        assert_eq!(v["budget"]["dailyBudgetUsd"], 20.0);
        assert!(v["budget"]["todayUsd"].as_f64().unwrap() >= 0.5, "{body}");
        assert!(v["budget"]["day"].is_string() && v["budget"]["level"].is_string());
        assert!(v["at"].as_i64().unwrap() > 0);
        // The same $0.50 is in today's row of the usage ledger.
        let today = v["budget"]["day"].as_str().unwrap();
        let history = v["history"].as_array().unwrap();
        let spent: f64 = history
            .iter()
            .filter(|r| r["day"] == today && r["deleted"] == false)
            .map(|r| r["usd"].as_f64().unwrap())
            .sum();
        assert!(spent >= 0.5, "{body}");
        let (code, body) = rig
            .call("GET", "/api/usage?days=0", Some(&owner), None)
            .await;
        assert_eq!(code, 200, "{body}");
        let all: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(all["history"].as_array().unwrap().len(), history.len());
        for account in &known {
            if let Some(dir) = account.config_dir.as_deref().filter(|d| !d.is_empty()) {
                assert!(!body.contains(dir), "a config folder was sent");
            }
        }
        // The token that asked is not echoed back either.
        assert!(!body.contains(&owner));
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_state_carries_the_layout_and_usage_for_the_owner_only() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        assert_eq!(rig.call("GET", "/api/state", None, None).await.0, 401);
        // Settings that never had a layout: no sections, automatic order.
        let (code, body) = rig.call("GET", "/api/state", Some(&owner), None).await;
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            v["projectLayout"],
            json!({ "customOrder": false, "order": [], "sections": [] })
        );
        assert!(v["budget"]["todayUsd"].is_number());
        assert!(v["accounts"][0].as_object().unwrap().contains_key("usage"));

        rig.core
            .update_settings(|s| {
                s.project_layout = kvistcode_core::ProjectLayout {
                    custom_order: true,
                    order: vec!["/code/loose".into()],
                    sections: vec![kvistcode_core::ProjectSection {
                        id: "s1".into(),
                        name: "Client work".into(),
                        projects: vec!["/code/a".into(), "/code/b".into()],
                    }],
                };
            })
            .unwrap();
        let (_, body) = rig.call("GET", "/api/state", Some(&owner), None).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            v["projectLayout"],
            json!({
                "customOrder": true,
                "order": ["/code/loose"],
                "sections": [{ "id": "s1", "name": "Client work", "projects": ["/code/a", "/code/b"] }],
            })
        );

        // A share link learns no folders, accounts or spend.
        let held = rig.held_agent("COST one").await;
        let viewer = rig.viewer(&held.id);
        let (code, body) = rig.call("GET", "/api/state", Some(&viewer), None).await;
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["projectLayout"].is_null(), "{body}");
        assert!(v["budget"].is_null(), "{body}");
        assert!(v["accounts"].as_array().unwrap().is_empty());
        assert!(!body.contains("Client work") && !body.contains("/code/a"));
        rig.finish().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_changed_layout_is_pushed_to_paired_phones_once() {
        let rig = rig().await;
        let port: u16 = rig.base.rsplit(':').next().unwrap().parse().unwrap();
        let running = RemoteSettings {
            enabled: true,
            lan: false,
            port,
            ..Default::default()
        };
        let mut stream = rig.remote.events.subscribe();
        // A settings save that leaves the layout alone says nothing.
        rig.remote.apply(&running).await;
        assert!(stream.try_recv().is_err());

        rig.core
            .update_settings(|s| {
                s.project_layout.sections = vec![kvistcode_core::ProjectSection {
                    id: "s1".into(),
                    name: "Client work".into(),
                    projects: vec!["/code/a".into()],
                }];
            })
            .unwrap();
        rig.remote.apply(&running).await;
        let event = stream.try_recv().expect("the layout change is published");
        // Owner-only: it is about no agent, so a share link's stream skips it.
        assert!(event.agent_id.is_none());
        let v: Value = serde_json::from_str(&event.json).unwrap();
        assert_eq!(v["type"], "project_layout");
        assert_eq!(v["projectLayout"]["sections"][0]["name"], "Client work");
        assert_eq!(v["projectLayout"]["customOrder"], false);
        // Saving again without a change is quiet, and the server kept running throughout.
        rig.remote.apply(&running).await;
        assert!(stream.try_recv().is_err());
        assert!(rig.remote.status().running);
        rig.finish().await;
    }
}
