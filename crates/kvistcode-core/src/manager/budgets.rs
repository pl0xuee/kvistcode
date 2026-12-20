//! Spending limits, applied: `crate::budget` decides what crossed a threshold; this
//! tells the user (a timeline notice, and the "Needs you" alert) and, with the Pause
//! action, holds an agent when its turn ends.
//!
//! * Reaching 80% is a notice and nothing else.
//! * Reaching 100% never interrupts a running turn (and so never a tool call): the
//!   agent finishes it, and at that turn boundary it is *held*: queued messages stay
//!   queued, `Agent::budget_hold` says why, and a "Needs you" item offers to raise the
//!   limit, continue once, or stop.
//! * A turn limit counts completed turns (`Agent::turns`, kept in the database, so a
//!   restart doesn't reset it). The turn that reaches the limit is the one the agent
//!   is held after, like any other limit.
//! * Continuing starts the next turn; at its boundary the limit is checked again.
//! * Every spend delta also goes to the usage ledger (`db/ledger.rs`), batched and written
//!   with the tracker's throttle. A project's spend is its agents' totals plus what its
//!   deleted agents spent, from the ledger.

use super::*;
use crate::budget::{
    self, Alert, BudgetAction, BudgetCap, BudgetChoice, BudgetHold, BudgetLevel, BudgetMetric,
    BudgetScope, BudgetStatus, Caps, Reading, Spend,
};
use crate::db::{LedgerDelta, LedgerKey, UsageRow};

/// How often the tracker is written to disk while spend keeps changing.
const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
const FILE: &str = "budget.json";

pub(super) struct BudgetState {
    tracker: budget::Tracker,
    saved: Option<std::time::Instant>,
    /// Ledger deltas not written yet, and when the ledger was last written.
    ledger: std::collections::BTreeMap<LedgerKey, LedgerDelta>,
    ledger_saved: Option<std::time::Instant>,
    /// Project path → what its deleted agents spent (read from the ledger once; cleared
    /// when an agent is deleted or a project moves).
    gone: HashMap<String, Spend>,
}

impl BudgetState {
    pub(super) fn load(data_dir: &Path) -> Self {
        let tracker = std::fs::read_to_string(data_dir.join(FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        BudgetState {
            tracker,
            saved: None,
            ledger: Default::default(),
            ledger_saved: None,
            gone: HashMap::new(),
        }
    }

    /// A project folder moved: what already fired for it moves along (see `Tracker::move_project`).
    pub(super) fn move_project(&mut self, old: &str, new: &str, data_dir: &Path) {
        self.tracker.move_project(old, new);
        self.save(data_dir, true);
    }

    fn save(&mut self, data_dir: &Path, force: bool) {
        if !force && self.saved.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
            return;
        }
        self.saved = Some(std::time::Instant::now());
        if let Ok(json) = serde_json::to_string(&self.tracker) {
            // Through a temp file, so a crash never leaves a truncated tracker (which
            // would reset the day's spend and fire the alerts again).
            if let Err(e) = crate::project_config::write_atomic(&data_dir.join(FILE), &json) {
                tracing::warn!("couldn't save the budget tracker: {e}");
            }
        }
    }
}

/// The limits that apply to `agent`: the day's, its project's, and its own (an override
/// from "Raise limit" wins over the default for every agent).
fn caps_of(s: &Settings, agent: &Agent) -> Caps {
    let own = agent.budget.unwrap_or_default();
    Caps {
        daily: BudgetCap {
            usd: s.daily_budget_usd,
            tokens: s.daily_budget_tokens,
            turns: s.daily_budget_turns,
        },
        project: s
            .project_budgets
            .get(&agent.project_path)
            .copied()
            .unwrap_or_default(),
        agent: BudgetCap {
            usd: own.usd.or(s.agent_budget_usd),
            tokens: own.tokens.or(s.agent_budget_tokens),
            turns: own.turns.or(s.agent_budget_turns),
        },
    }
}

fn spend_of(agents: &[&Agent]) -> Spend {
    Spend {
        usd: agents.iter().map(|a| a.cost_usd).sum(),
        tokens: agents.iter().map(|a| a.tokens_used as f64).sum(),
        turns: agents.iter().map(|a| a.turns.unwrap_or(0) as f64).sum(),
    }
}

impl Core {
    /// Where `agent_id` stands against each limit (None if it no longer exists).
    /// `pending_turn`: also count the turn that is just ending for it.
    fn budget_readings(
        &self,
        agent_id: &str,
        pending_turn: bool,
    ) -> Option<(Agent, BudgetAction, Vec<Reading>)> {
        let agent = self.agent(agent_id).ok()?;
        let (caps, action) = {
            let s = self.inner.settings.lock();
            (caps_of(&s, &agent), s.budget_action)
        };
        let project = {
            let agents = self.inner.agents.lock();
            let same: Vec<&Agent> = agents
                .values()
                .map(|r| &r.agent)
                .filter(|a| a.project_path == agent.project_path)
                .collect();
            spend_of(&same)
        };
        let gone = self.gone_spend(&agent.project_path);
        let project = Spend {
            usd: project.usd + gone.usd,
            tokens: project.tokens + gone.tokens,
            turns: project.turns + gone.turns,
        };
        let mut daily = self
            .inner
            .budget
            .lock()
            .tracker
            .today(Local::now().date_naive());
        let (mut own, mut project) = (spend_of(&[&agent]), project);
        if pending_turn {
            own.turns += 1.0;
            project.turns += 1.0;
            // Local models never count toward the day (see `budget_turn_done`).
            if agent.provider != Provider::Local {
                daily.turns += 1.0;
            }
        }
        let readings = budget::readings(&caps, own, project, daily);
        Some((agent, action, readings))
    }

    /// Cost shown for this agent is an API-equivalent figure, not a bill.
    fn is_local_agent(&self, agent_id: &str) -> bool {
        self.inner
            .agents
            .lock()
            .get(agent_id)
            .is_some_and(|r| r.agent.provider == Provider::Local)
    }

    fn budget_equivalent(&self, agent: &Agent) -> bool {
        self.inner
            .accounts
            .lock()
            .get(&agent.account_id)
            .is_none_or(|a| a.auth_kind != AuthKind::ApiKey)
    }

    /// An agent's spend went up by `usd` and `tokens` (already stored on the agent):
    /// counts it toward the day, and raises the notices for limits that crossed.
    pub(crate) fn budget_observe(&self, agent_id: &str, usd: f64, tokens: f64) {
        self.ledger_record(
            agent_id,
            LedgerDelta {
                usd: if usd.is_finite() { usd.max(0.0) } else { 0.0 },
                tokens: if tokens.is_finite() {
                    tokens.max(0.0)
                } else {
                    0.0
                },
                turns: 0,
            },
        );
        // Local models cost nothing and use no subscription: they never count against
        // the daily limits.
        if self.is_local_agent(agent_id) {
            return;
        }
        let today = Local::now().date_naive();
        self.inner
            .budget
            .lock()
            .tracker
            .add_spend(today, usd, tokens);
        self.budget_check(agent_id, true);
    }

    /// An agent finished a turn (called once the turn is known to be live, after
    /// `budget_gate` decided the hold): counts it for the agent, its project and the
    /// day, and raises the notices for limits that crossed. The hold itself was placed
    /// by the gate.
    pub(crate) fn budget_turn_done(&self, agent_id: &str) {
        let Ok(_) = self.update_agent(agent_id, |a| a.turns = Some(a.turns.unwrap_or(0) + 1))
        else {
            return;
        };
        self.ledger_record(
            agent_id,
            LedgerDelta {
                turns: 1,
                ..Default::default()
            },
        );
        if !self.is_local_agent(agent_id) {
            self.inner
                .budget
                .lock()
                .tracker
                .add_turns(Local::now().date_naive(), 1);
        }
        self.budget_check(agent_id, false);
    }

    /// Writes the tracker now (the throttled saves may be up to `SAVE_EVERY` behind).
    pub(super) fn budget_flush(&self) {
        self.inner.budget.lock().save(&self.inner.data_dir, true);
        self.ledger_flush(true);
    }

    /// Adds `delta` to the usage ledger for the agent as it is now (its account and model).
    fn ledger_record(&self, agent_id: &str, delta: LedgerDelta) {
        if delta == LedgerDelta::default() {
            return;
        }
        let key = {
            let agents = self.inner.agents.lock();
            let Some(a) = agents.get(agent_id).map(|r| &r.agent) else {
                return;
            };
            LedgerKey {
                day: Local::now().date_naive().to_string(),
                agent_id: a.id.clone(),
                account_id: a.account_id.clone(),
                model: super::limit_wait::model_name(a).unwrap_or_default(),
                provider: a.provider.as_str().to_string(),
                custom_agent_id: a.custom_agent_id.clone().unwrap_or_default(),
                project_path: a.project_path.clone(),
            }
        };
        self.inner
            .budget
            .lock()
            .ledger
            .entry(key)
            .or_default()
            .add(delta);
        self.ledger_flush(false);
    }

    /// Writes the pending ledger deltas (at most every `SAVE_EVERY` unless `force`).
    pub(super) fn ledger_flush(&self, force: bool) {
        let rows: Vec<(LedgerKey, LedgerDelta)> = {
            let mut state = self.inner.budget.lock();
            if state.ledger.is_empty()
                || (!force && state.ledger_saved.is_some_and(|t| t.elapsed() < SAVE_EVERY))
            {
                return;
            }
            state.ledger_saved = Some(std::time::Instant::now());
            std::mem::take(&mut state.ledger).into_iter().collect()
        };
        if let Err(e) = self.inner.db.ledger_add(&rows) {
            tracing::warn!("couldn't write the usage ledger: {e:#}");
        }
    }

    /// What the deleted agents of `project` spent (cached; see `BudgetState::gone`).
    fn gone_spend(&self, project: &str) -> Spend {
        if let Some(s) = self.inner.budget.lock().gone.get(project) {
            return *s;
        }
        let spend = match self.inner.db.gone_spend(project) {
            Ok(g) => Spend {
                usd: g.usd,
                tokens: g.tokens,
                turns: g.turns,
            },
            Err(e) => {
                tracing::warn!("reading the usage ledger: {e:#}");
                return Spend::default();
            }
        };
        self.inner
            .budget
            .lock()
            .gone
            .insert(project.to_string(), spend);
        spend
    }

    /// An agent is about to be deleted: its spend goes to the ledger first, so it keeps
    /// counting toward its project once the agent is gone.
    pub(super) fn budget_before_delete(&self) {
        self.ledger_flush(true);
    }

    /// An agent was deleted: its project's spend is read again.
    pub(super) fn budget_after_delete(&self) {
        self.inner.budget.lock().gone.clear();
    }

    /// A project folder moved: what fired for it and its usage history move along.
    pub(super) fn budget_move_project(&self, old: &str, new: &str) {
        self.ledger_flush(true);
        if let Err(e) = self.inner.db.ledger_move_project(old, new) {
            tracing::warn!("moving the usage ledger: {e:#}");
        }
        let mut state = self.inner.budget.lock();
        state.gone.clear();
        state.move_project(old, new, &self.inner.data_dir);
    }

    /// Spend per day for the Usage view, from `days` ago (1: today only; None or 0:
    /// everything in the ledger). Agents' totals from before the ledger existed are not in it.
    pub fn usage_history(&self, days: Option<u32>) -> Result<Vec<UsageRow>> {
        self.ledger_flush(true);
        let since = days
            .filter(|d| *d > 0)
            .map(|d| (Local::now().date_naive() - chrono::Days::new(u64::from(d - 1))).to_string());
        self.inner.db.usage_rows(since.as_deref())
    }

    /// Raises the notices for limits `agent_id` newly crossed. With `hold_idle`, a hit
    /// under the Pause action holds an agent that is not running.
    fn budget_check(&self, agent_id: &str, hold_idle: bool) {
        let today = Local::now().date_naive();
        let Some((agent, action, readings)) = self.budget_readings(agent_id, false) else {
            return;
        };
        let alerts = {
            let mut state = self.inner.budget.lock();
            let alerts = state
                .tracker
                .alerts(today, agent_id, &agent.project_path, &readings);
            state.save(&self.inner.data_dir, !alerts.is_empty());
            alerts
        };
        let equivalent = self.budget_equivalent(&agent);
        let mut hit = false;
        for alert in alerts {
            hit |= alert.level == BudgetLevel::Hit;
            self.raise_budget_alert(&agent, alert, action, equivalent);
        }
        // A limit crossed while nothing is running (a late usage report) holds the
        // agent now; while a turn runs, the hold waits for the turn to end.
        if hold_idle && hit && action == BudgetAction::Pause && !agent.status.is_busy() {
            if let Some(hold) = BudgetHold::worst(&readings, now_ms()) {
                self.budget_hold_agent(agent_id, hold);
            }
        }
    }

    fn raise_budget_alert(
        &self,
        agent: &Agent,
        alert: Alert,
        action: BudgetAction,
        equivalent: bool,
    ) {
        let project = basename(&agent.project_path);
        let (head, body) = alert.text(action, &agent.title, &project, equivalent);
        let hit = alert.level == BudgetLevel::Hit;
        let pause = hit && action == BudgetAction::Pause;
        let level = if hit && !pause {
            NoticeLevel::Error
        } else {
            NoticeLevel::Warn
        };
        self.ctx(&agent.id).notice(level, format!("{head}. {body}"));
        // The 80% warning is a notice; hitting a limit under the Pause action alerts
        // when the agent is held, and with Alert-only it alerts now.
        if hit && !pause {
            self.emit(KvistcodeEvent::Attention {
                agent_id: agent.id.clone(),
                reason: AttentionReason::Error,
                title: head,
                body,
                request_id: None,
            });
        }
    }

    /// Whether `agent_id` must be held now (Pause action, some limit hit). Checked when
    /// a turn ends, before the queue would carry on.
    /// `completed_turn`: the turn that is ending counts toward turn limits.
    pub(crate) fn budget_gate(&self, agent_id: &str, completed_turn: bool) -> Option<BudgetHold> {
        let (_, action, readings) = self.budget_readings(agent_id, completed_turn)?;
        if action != BudgetAction::Pause {
            return None;
        }
        BudgetHold::worst(&readings, now_ms())
    }

    /// Holds the agent at a limit and asks the user what to do.
    pub(crate) fn budget_hold_agent(&self, agent_id: &str, hold: BudgetHold) {
        self.budget_hold_agent_if(agent_id, hold, || true);
    }

    /// `budget_hold_agent`, only if `still` (checked atomically with placing the hold) says
    /// nothing has started since: a message sent meanwhile is the answer to the hold. Returns
    /// whether the agent was held.
    pub(crate) fn budget_hold_agent_if(
        &self,
        agent_id: &str,
        hold: BudgetHold,
        still: impl FnOnce() -> bool,
    ) -> bool {
        let mut held = false;
        let Ok(agent) = self.update_agent(agent_id, |a| {
            if still() {
                a.budget_hold = Some(hold);
                held = true;
            }
        }) else {
            return false;
        };
        if !held {
            return false;
        }
        let equivalent = self.budget_equivalent(&agent);
        let (head, body) = hold.text(&agent.title, &basename(&agent.project_path), equivalent);
        self.ctx(agent_id)
            .notice(NoticeLevel::Warn, format!("{head}. {body}"));
        // "Needs you" sound and notification; no request id, so no Approve/Deny buttons.
        self.emit(KvistcodeEvent::Attention {
            agent_id: agent_id.to_string(),
            reason: AttentionReason::Permission,
            title: head,
            body,
            request_id: None,
        });
        true
    }

    /// Today's spend against the daily limits (for the Usage view).
    pub fn budget_status(&self) -> BudgetStatus {
        let daily = {
            let s = self.inner.settings.lock();
            BudgetCap {
                usd: s.daily_budget_usd,
                tokens: s.daily_budget_tokens,
                turns: s.daily_budget_turns,
            }
        };
        self.inner
            .budget
            .lock()
            .tracker
            .status(Local::now().date_naive(), &daily)
    }

    /// Whether `agent_id` has reached any configured budget/turn cap (regardless of action).
    /// Used by automatic loops (like auto-review critical auto-fix) to avoid spending past caps.
    pub(crate) fn budget_has_hit(&self, agent_id: &str) -> bool {
        self.budget_readings(agent_id, false)
            .is_some_and(|(_, _, readings)| readings.iter().any(|r| r.level() == BudgetLevel::Hit))
    }

    /// Startup: an interrupted agent over a limit (with the Pause action) stays
    /// stopped instead of auto-resuming into more spend.
    pub(super) fn budget_blocks_resume(&self, agent_id: &str) -> bool {
        self.budget_readings(agent_id, false)
            .is_some_and(|(_, action, readings)| budget::blocks_resume(action, &readings))
    }

    /// Answers a "Needs you" budget item. Returns the settings (a raised project or
    /// daily limit lives there).
    pub async fn budget_resolve(&self, agent_id: &str, choice: BudgetChoice) -> Result<Settings> {
        let agent = self.agent(agent_id)?;
        let Some(hold) = agent.budget_hold else {
            // Already handled (from the phone, another window).
            return self.settings();
        };
        match choice {
            BudgetChoice::Raise { by } => {
                if !by.is_finite() || by <= 0.0 {
                    bail!("Enter an amount above zero");
                }
                // The limit and the spend can both have moved since the hold began (a limit
                // edited in Settings, other agents spending against the same day), so go by
                // what they are now, not by what the hold recorded.
                let now = self
                    .budget_readings(agent_id, false)
                    .and_then(|(_, _, readings)| {
                        readings
                            .into_iter()
                            .find(|r| r.scope == hold.scope && r.metric == hold.metric)
                    });
                let (cap, spent) = match &now {
                    Some(r) => (r.cap, r.spent),
                    None => (Some(hold.cap), hold.spent),
                };
                // A limit that was removed meanwhile is not brought back.
                if let Some(cap) = cap {
                    let new_cap = cap + by;
                    if new_cap <= spent {
                        bail!("That is still under what was spent. Raise it by more.");
                    }
                    self.budget_raise(&agent, hold, new_cap)?;
                }
                self.budget_release_holds().await;
            }
            BudgetChoice::ContinueOnce => {
                self.update_agent(agent_id, |a| a.budget_hold = None)?;
                self.resume_queue(agent_id).await?;
            }
            BudgetChoice::Stop => {
                self.clear_queue(agent_id)?;
                self.update_agent(agent_id, |a| {
                    a.budget_hold = None;
                    a.acknowledged_at = Some(now_ms());
                })?;
            }
        }
        self.settings()
    }

    /// Makes the hit limit `new_cap`: this agent's own, its project's, or the day's.
    fn budget_raise(&self, agent: &Agent, hold: BudgetHold, new_cap: f64) -> Result<()> {
        let whole = new_cap.ceil() as i64;
        let set = |cap: &mut BudgetCap| match hold.metric {
            BudgetMetric::Cost => cap.usd = Some((new_cap * 100.0).ceil() / 100.0),
            BudgetMetric::Tokens => cap.tokens = Some(whole),
            BudgetMetric::Turns => cap.turns = Some(whole),
        };
        match hold.scope {
            BudgetScope::Agent => {
                self.update_agent(&agent.id, |a| {
                    let mut own = a.budget.unwrap_or_default();
                    set(&mut own);
                    a.budget = Some(own);
                })?;
            }
            BudgetScope::Project => {
                self.update_settings(|s| {
                    set(s
                        .project_budgets
                        .entry(agent.project_path.clone())
                        .or_default())
                })?;
            }
            BudgetScope::Daily => {
                self.update_settings(|s| {
                    let mut cap = BudgetCap {
                        usd: s.daily_budget_usd,
                        tokens: s.daily_budget_tokens,
                        turns: s.daily_budget_turns,
                    };
                    set(&mut cap);
                    s.daily_budget_usd = cap.usd;
                    s.daily_budget_tokens = cap.tokens;
                    s.daily_budget_turns = cap.turns;
                })?;
            }
        }
        Ok(())
    }

    /// After a limit was raised: every held agent that is now under its limits carries on.
    async fn budget_release_holds(&self) {
        let held: Vec<String> = self
            .inner
            .agents
            .lock()
            .values()
            .filter(|r| r.agent.budget_hold.is_some())
            .map(|r| r.agent.id.clone())
            .collect();
        for id in held {
            if let Some(next) = self.budget_gate(&id, false) {
                // Still over a limit (maybe another one): the hold names that one now.
                let _ = self.update_agent(&id, |a| {
                    if let Some(h) = a.budget_hold.as_mut() {
                        *h = BudgetHold {
                            since: h.since,
                            ..next
                        };
                    }
                });
                continue;
            }
            if self.update_agent(&id, |a| a.budget_hold = None).is_err() {
                continue;
            }
            if let Err(e) = self.resume_queue(&id).await {
                tracing::warn!("resuming {id} after a raised limit: {e:#}");
            }
        }
    }
}

pub(super) fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn save_replaces_the_file_whole_and_leaves_no_temp_file() {
        let dir =
            std::env::temp_dir().join(format!("kvistcode-budget-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), "old").unwrap();
        let mut state = BudgetState::load(&dir);
        state.tracker.add_turns(Local::now().date_naive(), 3);
        state.save(&dir, true);
        // Throttled: a second, unforced save inside SAVE_EVERY writes nothing.
        std::fs::remove_file(dir.join(FILE)).unwrap();
        state.save(&dir, false);
        assert!(!dir.join(FILE).exists());
        state.save(&dir, true);
        let reloaded = BudgetState::load(&dir);
        assert_eq!(
            serde_json::to_string(&reloaded.tracker).unwrap(),
            serde_json::to_string(&state.tracker).unwrap()
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec![FILE.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    struct NullSink;
    impl crate::EventSink for NullSink {
        fn emit(&self, _: KvistcodeEvent) {}
    }

    fn agent(id: &str, provider: &str) -> Agent {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "provider": provider, "accountId": "x",
            "projectPath": "/p", "cwd": "/p", "worktree": false, "status": "idle",
            "running": false, "branch": null, "baseBranch": null, "baseCommit": null,
            "sessionId": null, "groupId": null, "createdAt": 0, "updatedAt": 0,
            "lastActivityAt": 0, "costUsd": 0.0, "tokensUsed": 0, "contextUsed": null,
            "contextSize": null, "unread": false, "archived": false, "lastMessage": null,
            "pendingPermissions": 0
        }))
        .unwrap()
    }

    fn core() -> Core {
        let core = Core::open(crate::testutil::scratch("budget-gate"), Arc::new(NullSink)).unwrap();
        core.update_settings(|s| {
            s.daily_budget_turns = Some(2);
            s.budget_action = BudgetAction::Pause;
        })
        .unwrap();
        // One turn of the day's two is used.
        core.inner
            .budget
            .lock()
            .tracker
            .add_turns(Local::now().date_naive(), 1);
        for (id, provider) in [("local", "local"), ("cloud", "claude")] {
            core.inner.agents.lock().insert(
                id.into(),
                AgentRow {
                    agent: agent(id, provider),
                    title_custom: false,
                },
            );
        }
        core
    }

    /// A local model's turn never counts toward the day, so it isn't held at the daily limit.
    #[test]
    fn a_local_turn_is_not_counted_toward_the_day() {
        let core = core();
        assert!(core.budget_gate("local", true).is_none());
        assert!(core.budget_gate("cloud", true).is_some());
    }

    /// A hold that comes too late (a message was sent since the turn ended) is not placed.
    #[test]
    fn a_hold_is_only_placed_while_nothing_started_since() {
        let core = core();
        let hold = core.budget_gate("cloud", true).unwrap();
        assert!(!core.budget_hold_agent_if("cloud", hold, || false));
        assert!(core.agent("cloud").unwrap().budget_hold.is_none());
        assert!(core.budget_hold_agent_if("cloud", hold, || true));
        assert!(core.agent("cloud").unwrap().budget_hold.is_some());
    }
}
