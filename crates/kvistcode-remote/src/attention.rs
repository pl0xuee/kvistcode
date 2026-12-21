//! The attention engine, shared by the desktop app and kvistcode-server: turns
//! `KvistcodeEvent::Attention` into Slack, Discord and webhook alerts and phone pushes (ntfy)
//! and, on the desktop, sounds, OS notifications and taskbar flashing, according to settings,
//! quiet hours and smart mute. It also re-pings approvals left waiting.
//!
//! What only a desktop has comes through [`Surface`]; kvistcode-server uses [`NoSurface`], so
//! it sends webhooks and pushes only. Settings and agents come through [`Source`] (the core),
//! time through [`Clock`], so tests can drive it.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{NaiveTime, Timelike};
use kvistcode_core::{
    Agent, AgentStatus, AttentionReason, Core, ItemBody, KvistcodeEvent, NotificationSettings,
    Settings, SoundSettings,
};
use parking_lot::Mutex;
use tracing::{debug, info, warn};

use crate::alerts::quiet_hours_active;
// Sending one push (and the topic redaction) is shared with the push test.
use crate::commands::platform::{send_ntfy, test_push};
use crate::webhooks;

/// How often waiting approvals are checked for escalation.
pub const ESCALATION_TICK: Duration = Duration::from_secs(30);

/// How many answered request ids are remembered (alerts are only ever a moment late).
const ANSWERED_KEPT: usize = 64;

/// An OS notification.
#[derive(Debug, Clone)]
pub struct Toast {
    /// The agent the notification is about (enables the actions).
    pub agent_id: Option<String>,
    pub reason: Option<AttentionReason>,
    /// The permission request this notification is about; Approve/Deny answer only it.
    pub request_id: Option<String>,
    pub title: String,
    pub body: String,
}

/// What only the desktop app can do. Every method does nothing by default.
pub trait Surface: Send + Sync {
    /// Plays the alert sound for `reason` at `volume` times the configured level.
    fn play(&self, _reason: AttentionReason, _sounds: &SoundSettings, _volume: f32) {}
    /// Shows an OS notification.
    fn notify(&self, _toast: Toast) {}
    /// Takes the notification about `request_id` off the screen (it was answered).
    fn close_for_request(&self, _request_id: &str) {}
    /// Taskbar flash (Windows) / dock bounce (macOS) / urgency hint (Linux).
    fn request_attention(&self) {}
}

/// kvistcode-server: no sounds, notifications or taskbar.
pub struct NoSurface;
impl Surface for NoSurface {}

/// Where the engine reads settings and agents (the core).
pub trait Source: Send + Sync {
    fn settings(&self) -> Settings;
    fn agent(&self, agent_id: &str) -> Option<Agent>;
    fn agents(&self) -> anyhow::Result<Vec<Agent>>;
    /// The agent's newest unanswered permission request.
    fn latest_pending_request(&self, agent_id: &str) -> Option<String>;
}

impl Source for Core {
    fn settings(&self) -> Settings {
        Core::settings(self).unwrap_or_else(|e| {
            warn!("could not read settings: {e:#}");
            Settings::default()
        })
    }

    fn agent(&self, agent_id: &str) -> Option<Agent> {
        Core::agent(self, agent_id).ok()
    }

    fn agents(&self) -> anyhow::Result<Vec<Agent>> {
        Core::agents(self)
    }

    fn latest_pending_request(&self, agent_id: &str) -> Option<String> {
        self.items(agent_id)
            .ok()?
            .iter()
            .rev()
            .find_map(|item| match &item.body {
                ItemBody::Permission {
                    request_id,
                    resolution: None,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
    }
}

/// Time for escalation (monotonic) and quiet hours (local time of day).
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn local_time(&self) -> NaiveTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn local_time(&self) -> NaiveTime {
        let now = chrono::Local::now();
        NaiveTime::from_hms_opt(now.hour(), now.minute(), 0).unwrap_or_default()
    }
}

pub struct Engine {
    source: Arc<dyn Source>,
    surface: Arc<dyn Surface>,
    clock: Arc<dyn Clock>,
    /// Agent the UI is showing (from `set_focus`).
    focused_agent: Mutex<Option<String>>,
    /// Whether the main window has OS focus (the desktop tracks it from window events; a
    /// server has no window).
    window_focused: AtomicBool,
    /// needs_permission bookkeeping for escalation, keyed by agent id.
    pending: Mutex<HashMap<String, PendingApproval>>,
    /// Requests answered lately, newest last. The alert for a request runs on a blocking
    /// thread and can come after its answer: it is dropped then, not shown with live buttons.
    answered: Mutex<VecDeque<String>>,
    /// Slack, Discord and webhook targets.
    webhooks: webhooks::Hub,
    /// The address a phone opens this Kvistcode at, while it can (see [`Engine::set_link_base`]).
    link_base: Mutex<Option<LinkBase>>,
}

type LinkBase = Arc<dyn Fn() -> Option<String> + Send + Sync>;

struct PendingApproval {
    request_id: Option<String>,
    first_seen: Instant,
    escalated: bool,
}

impl Engine {
    pub fn new(
        source: Arc<dyn Source>,
        surface: Arc<dyn Surface>,
        clock: Arc<dyn Clock>,
        window_focused: bool,
    ) -> Self {
        // A held alert looks its target up again when it leaves.
        let targets = source.clone();
        let webhooks = webhooks::Hub::reading(Arc::new(move |id: &str| {
            targets
                .settings()
                .alert_targets
                .into_iter()
                .find(|t| t.id == id)
        }));
        Engine {
            source,
            surface,
            clock,
            focused_agent: Mutex::new(None),
            window_focused: AtomicBool::new(window_focused),
            pending: Mutex::new(HashMap::new()),
            answered: Mutex::new(VecDeque::new()),
            webhooks,
            link_base: Mutex::new(None),
        }
    }

    /// Where phone pushes link to: `base` gives the phone server's address while it is on
    /// (`None` otherwise). Tapping a push then opens the agent it is about.
    pub fn set_link_base(&self, base: impl Fn() -> Option<String> + Send + Sync + 'static) {
        *self.link_base.lock() = Some(Arc::new(base));
    }

    /// The page a push opens (`route`: the phone app's, e.g. `agent/<id>`). Only with "full"
    /// push detail: the link tells the ntfy server this Kvistcode's address.
    fn push_link(&self, settings: &Settings, route: &str) -> Option<String> {
        if settings.ntfy_detail != "full" {
            return None;
        }
        let base = self.link_base.lock().clone()?;
        let base = base()?;
        Some(format!("{}/#/{route}", base.trim_end_matches('/')))
    }

    /// kvistcode-server's engine: no window (so never "looking at it"), webhooks and pushes only.
    pub fn headless(core: Core) -> Self {
        Engine::new(
            Arc::new(core),
            Arc::new(NoSurface),
            Arc::new(SystemClock),
            false,
        )
    }

    pub fn settings(&self) -> Settings {
        self.source.settings()
    }

    pub fn source(&self) -> &dyn Source {
        self.source.as_ref()
    }

    /// Whether quiet hours are on right now.
    pub fn quiet_now(&self, settings: &Settings) -> bool {
        quiet_hours_active(&settings.quiet_hours, self.clock.local_time())
    }

    pub fn set_focus(&self, agent_id: Option<String>) {
        *self.focused_agent.lock() = agent_id;
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.window_focused.store(focused, Ordering::Relaxed);
    }

    pub fn window_focused(&self) -> bool {
        self.window_focused.load(Ordering::Relaxed)
    }

    /// Feeds one core event to the engine (kvistcode-server's event pump; the desktop calls
    /// the two handlers itself). Needs a tokio runtime: the alert runs on a blocking thread.
    pub fn on_event(self: &Arc<Self>, event: &KvistcodeEvent) {
        match event {
            // Answered (in a browser, on the phone or elsewhere): stop its escalation.
            KvistcodeEvent::ItemUpserted { item } => {
                if let ItemBody::Permission {
                    request_id,
                    resolution: Some(_),
                    ..
                }
                | ItemBody::Question {
                    request_id,
                    resolution: Some(_),
                    ..
                } = &item.body
                {
                    self.on_permission_resolved(&item.agent_id, request_id);
                }
            }
            KvistcodeEvent::Attention {
                agent_id,
                reason,
                title,
                body,
                request_id,
            } => {
                let this = self.clone();
                let (agent_id, reason, title, body, request_id) = (
                    agent_id.clone(),
                    *reason,
                    title.clone(),
                    body.clone(),
                    request_id.clone(),
                );
                // Counted from here, so `finish_sending` waits for it too.
                let sending = self.webhooks.sending();
                // Settings reads and HTTP calls: keep them off the event pump.
                tokio::task::spawn_blocking(move || {
                    let _sending = sending;
                    this.on_attention(&agent_id, reason, &title, &body, request_id.as_deref())
                });
            }
            KvistcodeEvent::DiskLow {
                free_bytes,
                total_bytes,
                temp_dir,
            } => {
                let this = self.clone();
                let (free, total, temp) = (*free_bytes, *total_bytes, temp_dir.clone());
                let sending = self.webhooks.sending();
                tokio::task::spawn_blocking(move || {
                    let _sending = sending;
                    this.on_disk_low(free, total, temp.as_deref())
                });
            }
            _ => {}
        }
    }

    /// Called (on a blocking thread) for `KvistcodeEvent::DiskLow`: the disk Kvistcode keeps
    /// its data and worktrees on is nearly full, or with `temp_dir`, the one holding the
    /// system's temp folder. Not about any one agent; quiet hours apply.
    pub fn on_disk_low(&self, free_bytes: u64, total_bytes: u64, temp_dir: Option<&str>) -> bool {
        let settings = self.settings();
        if self.quiet_now(&settings) {
            debug!("disk warning suppressed: quiet hours");
            return false;
        }
        let (title, body) = disk_low_text(free_bytes, total_bytes, temp_dir);
        if settings.alert_targets.iter().any(|t| t.enabled) {
            let event = webhooks::AlertEvent::new(webhooks::Event::Failed, &title, "", &body);
            self.webhooks.dispatch(&settings.alert_targets, &event);
        }
        if !settings.notifications.enabled {
            return true;
        }
        self.surface.request_attention();
        self.surface.notify(Toast {
            agent_id: None,
            reason: None,
            request_id: None,
            title: title.clone(),
            body: body.clone(),
        });
        if !self.window_focused() {
            if let Some(url) = settings.ntfy_url.as_deref().map(str::trim) {
                if !url.is_empty() {
                    // Sizes only: nothing private, so minimal and full pushes say the same.
                    push_ntfy(
                        url.to_string(),
                        AttentionReason::Error,
                        title,
                        body,
                        self.push_link(&settings, ""),
                        self.webhooks.sending(),
                    );
                }
            }
        }
        true
    }

    /// A note about the server itself rather than any one agent ("Restarted for an update",
    /// "Update failed to start"): alert targets and a phone push, as for a full disk. Quiet
    /// hours apply. `failed`: something went wrong (a failure alert rather than a finished one).
    pub fn server_notice(&self, title: &str, body: &str, failed: bool) -> bool {
        let settings = self.settings();
        if self.quiet_now(&settings) {
            debug!("server notice suppressed: quiet hours");
            return false;
        }
        let (event, reason) = if failed {
            (webhooks::Event::Failed, AttentionReason::Error)
        } else {
            (webhooks::Event::Finished, AttentionReason::Done)
        };
        if settings.alert_targets.iter().any(|t| t.enabled) {
            let alert = webhooks::AlertEvent::new(event, title, "", body);
            self.webhooks.dispatch(&settings.alert_targets, &alert);
        }
        if !settings.notifications.enabled || self.window_focused() {
            return true;
        }
        if let Some(url) = settings.ntfy_url.as_deref().map(str::trim) {
            if !url.is_empty() {
                // Versions and counts only: minimal and full pushes say the same.
                push_ntfy(
                    url.to_string(),
                    reason,
                    title.to_string(),
                    body.to_string(),
                    self.push_link(&settings, ""),
                    self.webhooks.sending(),
                );
            }
        }
        true
    }

    /// Called (on a blocking thread) for every `KvistcodeEvent::Attention`.
    pub fn on_attention(
        &self,
        agent_id: &str,
        reason: AttentionReason,
        title: &str,
        body: &str,
        request_id: Option<&str>,
    ) {
        if request_id.is_some_and(|id| self.was_answered(id)) {
            debug!(%agent_id, ?reason, "attention dropped: already answered");
            return;
        }
        if reason == AttentionReason::Permission {
            // Start the escalation clock now rather than at the next poll; a new
            // request for the same agent restarts it.
            let mut pending = self.pending.lock();
            let entry = pending.entry(agent_id.to_string());
            let fresh = PendingApproval {
                request_id: request_id.map(str::to_string),
                first_seen: self.clock.now(),
                escalated: false,
            };
            match entry {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(fresh);
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    if request_id.is_some() && o.get().request_id.as_deref() != request_id {
                        o.insert(fresh);
                    }
                }
            }
        }
        // "Resumed 3 agents after your rate limit reset": one soft heads-up per wave.
        if reason == AttentionReason::Done && kvistcode_core::limit_resume::is_resumed_body(body) {
            self.alert_scaled(agent_id, reason, title, body, request_id, 0.45);
            return;
        }
        self.alert(agent_id, reason, title, body, request_id);
        // Answered while the alert went out: its cleanup may have run before there was a
        // notification to close.
        if let Some(id) = request_id.filter(|id| self.was_answered(id)) {
            self.surface.close_for_request(id);
        }
    }

    fn was_answered(&self, request_id: &str) -> bool {
        self.answered.lock().iter().any(|a| a == request_id)
    }

    /// A permission request was answered (in the app, from the phone, from a
    /// notification, or by the agent giving up): stops its escalation and takes its
    /// notification (with now-pointless Approve/Deny buttons) off the screen.
    ///
    /// Called for every `ItemUpserted` whose body is
    /// `ItemBody::Permission { resolution: Some(_), .. }`. As a fallback, the
    /// escalation tick also closes notifications of approvals no longer pending.
    pub fn on_permission_resolved(&self, agent_id: &str, request_id: &str) {
        {
            let mut answered = self.answered.lock();
            if !answered.iter().any(|a| a == request_id) {
                if answered.len() >= ANSWERED_KEPT {
                    answered.pop_front();
                }
                answered.push_back(request_id.to_string());
            }
        }
        {
            let mut pending = self.pending.lock();
            if pending
                .get(agent_id)
                .is_some_and(|p| p.request_id.as_deref() == Some(request_id))
            {
                pending.remove(agent_id);
            }
        }
        self.surface.close_for_request(request_id);
    }

    /// The last work an agent launched (a workflow) ended after its turn did: a second, quiet
    /// "everything finished" alert (the turn-end one said work was still running). The UI only
    /// asks when the user isn't looking at that agent; the usual switches, quiet hours and smart
    /// mute still apply, and the sound is softer.
    pub fn background_finished(&self, agent_id: &str, agents: Option<u32>, detail: Option<&str>) {
        // An agent that is gone (deleted meanwhile): an alert could only say "something finished".
        let Some(agent) = self.source.agent(agent_id) else {
            debug!(%agent_id, "finished alert skipped: the agent is gone");
            return;
        };
        // No summary from the interface: say what the agent last said rather than a bare "done".
        let body = kvistcode_core::workflow::finished_alert_body(
            agents,
            detail,
            agent.last_message.as_deref(),
        );
        self.alert_scaled(
            agent_id,
            AttentionReason::Done,
            &agent.title,
            &body,
            None,
            0.45,
        );
    }

    /// Plays/shows/pushes the alert. Returns false if it was suppressed (quiet hours,
    /// or smart mute because the user is looking at that agent).
    fn alert(
        &self,
        agent_id: &str,
        reason: AttentionReason,
        title: &str,
        body: &str,
        request_id: Option<&str>,
    ) -> bool {
        self.alert_scaled(agent_id, reason, title, body, request_id, 1.0)
    }

    /// [`alert`](Self::alert) with the sound at `volume` times the configured level.
    fn alert_scaled(
        &self,
        agent_id: &str,
        reason: AttentionReason,
        title: &str,
        body: &str,
        request_id: Option<&str>,
        volume: f32,
    ) -> bool {
        let settings = self.settings();
        let window_focused = self.window_focused();

        // Quiet hours silence everything, including the taskbar flash / dock bounce.
        if self.quiet_now(&settings) {
            debug!(%agent_id, ?reason, "attention suppressed: quiet hours");
            return false;
        }

        let agent = self.source.agent(agent_id);
        let project = agent
            .as_ref()
            .map(|a| project_name(&a.project_path))
            .unwrap_or_default();
        // Chat and webhook targets choose their own events, so they ignore the desktop's
        // per-reason switches and window focus; quiet hours (above) still silence them.
        self.alert_webhooks(&settings, agent.as_ref(), &project, reason, title, body);
        // Which agent in which project: titles alone repeat across projects ("Fix tests").
        let shown_title = title_with_project(title, &project);

        if flashes_taskbar(&settings.notifications, reason, window_focused) {
            self.surface.request_attention();
        }
        let looking_at_it =
            window_focused && self.focused_agent.lock().as_deref() == Some(agent_id);
        if settings.notifications.smart_mute && looking_at_it {
            debug!(%agent_id, ?reason, "attention suppressed: smart mute");
            return false;
        }

        let sound_on = settings.sounds.enabled
            && match reason {
                AttentionReason::Permission => settings.sounds.on_permission,
                AttentionReason::Done => settings.sounds.on_done,
                AttentionReason::Error => settings.sounds.on_error,
            };
        let notify_reason_on = reason_notifies(&settings.notifications, reason);

        if sound_on {
            self.surface.play(reason, &settings.sounds, volume);
        }
        if settings.notifications.enabled && notify_reason_on {
            self.surface.notify(Toast {
                agent_id: Some(agent_id.to_string()),
                reason: Some(reason),
                request_id: request_id.map(str::to_string),
                title: shown_title.clone(),
                body: body.to_string(),
            });
        }
        // Phone push only makes sense when the user isn't at the window, and follows
        // the notifications master switch.
        if settings.notifications.enabled && notify_reason_on && !window_focused {
            if let Some(url) = settings.ntfy_url.as_deref().map(str::trim) {
                if !url.is_empty() {
                    // "Minimal" pushes keep to the agent's title: the ntfy server is third-party.
                    let push_title = if settings.ntfy_detail == "full" {
                        &shown_title
                    } else {
                        title
                    };
                    let (ptitle, pbody) =
                        push_text(&settings.ntfy_detail, reason, push_title, body);
                    let link = self.push_link(&settings, &push_route(agent_id, reason, body));
                    push_ntfy(
                        url.to_string(),
                        reason,
                        ptitle,
                        pbody,
                        link,
                        self.webhooks.sending(),
                    );
                }
            }
        }
        true
    }

    /// Posts the alert to the Slack, Discord and webhook targets that want it.
    fn alert_webhooks(
        &self,
        settings: &Settings,
        agent: Option<&Agent>,
        project: &str,
        reason: AttentionReason,
        title: &str,
        body: &str,
    ) {
        if settings.alert_targets.iter().all(|t| !t.enabled) {
            return;
        }
        let held = agent.is_some_and(|a| a.budget_hold.is_some());
        let event = webhooks::AlertEvent::new(
            webhooks::Event::from_attention(reason, held),
            title,
            project,
            body,
        );
        self.webhooks.dispatch(&settings.alert_targets, &event);
    }

    /// Stopping: sends the alerts the rate limit is holding back and waits up to `timeout`
    /// for every alert and push still on its way (blocking). False when some didn't finish;
    /// they are cut off when the process exits.
    pub fn finish_sending(&self, timeout: Duration) -> bool {
        self.webhooks
            .finish(&self.settings().alert_targets, timeout)
    }

    /// Settings → "Send test": pushes a test message to `url`, or to the saved ntfy URL.
    /// Blocking (HTTP). Ok(false) when no URL is configured (nothing to test).
    pub fn test_push(&self, url: Option<&str>) -> Result<bool, String> {
        test_push(self.settings().ntfy_url.as_deref(), url)
    }

    /// Every [`ESCALATION_TICK`]: re-ping once per approval that has waited longer than
    /// `settings.escalateAfterMins`. Runs until the task is aborted.
    pub fn spawn_escalation(
        self: &Arc<Self>,
        handle: &tokio::runtime::Handle,
    ) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        handle.spawn(async move {
            let mut tick = tokio::time::interval(ESCALATION_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await; // first tick is immediate
            loop {
                tick.tick().await;
                let this = this.clone();
                let _ = tokio::task::spawn_blocking(move || this.escalation_tick()).await;
            }
        })
    }

    pub fn escalation_tick(&self) {
        let settings = self.settings();
        let agents = match self.source.agents() {
            Ok(a) => a,
            Err(e) => {
                warn!("escalation: could not list agents: {e:#}");
                return;
            }
        };
        let waiting: Vec<_> = agents
            .into_iter()
            .filter(|a| a.status == AgentStatus::NeedsPermission && !a.archived)
            .collect();

        // Agents we haven't tracked yet (e.g. waiting since before a restart): find
        // their request once, outside the lock. Tracked agents learn about new
        // requests from `on_attention`, so their transcripts aren't reloaded.
        let untracked: Vec<(String, Option<String>)> = {
            let pending = self.pending.lock();
            waiting
                .iter()
                .filter(|a| !pending.contains_key(&a.id))
                .map(|a| a.id.clone())
                .collect::<Vec<_>>()
        }
        .into_iter()
        .map(|id| {
            let request = self.source.latest_pending_request(&id);
            (id, request)
        })
        .collect();

        // While quiet hours suppress alerts, don't use up the one-time re-ping: it
        // fires on the first tick after they end.
        let quiet = self.quiet_now(&settings);
        let now = self.clock.now();
        let mut due = Vec::new();
        let mut answered = Vec::new();
        {
            let mut pending = self.pending.lock();
            pending.retain(|id, p| {
                let still_waiting = waiting.iter().any(|a| &a.id == id);
                if !still_waiting {
                    answered.extend(p.request_id.clone());
                }
                still_waiting
            });
            for (id, request_id) in untracked {
                pending.entry(id).or_insert_with(|| PendingApproval {
                    request_id,
                    first_seen: now,
                    escalated: false,
                });
            }
            let threshold = Duration::from_secs(u64::from(settings.escalate_after_mins) * 60);
            for agent in &waiting {
                let Some(entry) = pending.get_mut(&agent.id) else {
                    continue;
                };
                if settings.escalate_after_mins > 0
                    && !quiet
                    && !entry.escalated
                    && now.saturating_duration_since(entry.first_seen) >= threshold
                {
                    due.push((agent.clone(), entry.request_id.clone()));
                }
            }
        }
        // Answered since: their notifications' buttons would do nothing now.
        for request_id in answered {
            self.surface.close_for_request(&request_id);
        }

        for (agent, request_id) in due {
            let mins = settings.escalate_after_mins;
            info!(agent = %agent.id, "escalating pending approval");
            let delivered = self.alert(
                &agent.id,
                AttentionReason::Permission,
                &format!("Still waiting: {}", agent.title),
                &format!(
                    "Something has been waiting on you for over {mins} minute{}.",
                    if mins == 1 { "" } else { "s" }
                ),
                request_id.as_deref(),
            );
            // Only a re-ping that actually went out uses up the one-time escalation; a
            // suppressed one (smart mute) is retried on a later tick.
            if delivered {
                if let Some(entry) = self.pending.lock().get_mut(&agent.id) {
                    if entry.request_id == request_id {
                        entry.escalated = true;
                    }
                }
            }
        }
    }
}

/// The project's folder name ("" when there is none).
fn project_name(project_path: &str) -> String {
    std::path::Path::new(project_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// "Fix tests · shop-app": the agent's title with its project, unless the title already names it.
fn title_with_project(title: &str, project: &str) -> String {
    let project = project.trim();
    if project.is_empty() || title.to_lowercase().contains(&project.to_lowercase()) {
        return title.to_string();
    }
    format!("{title} · {project}")
}

/// Whether the "Desktop notifications" switches let `reason` through.
fn reason_notifies(n: &NotificationSettings, reason: AttentionReason) -> bool {
    match reason {
        AttentionReason::Permission => n.on_permission,
        AttentionReason::Done => n.on_done,
        AttentionReason::Error => n.on_error,
    }
}

/// The taskbar flash / dock bounce is a notification too: it needs the window to be out of
/// focus and the same switches as the popup (turned off, it must not flash anyway).
fn flashes_taskbar(
    n: &NotificationSettings,
    reason: AttentionReason,
    window_focused: bool,
) -> bool {
    !window_focused && n.enabled && reason_notifies(n, reason)
}

/// What a phone push says. The ntfy server is third-party, so by default ("minimal")
/// only generic text goes out; "full" sends the agent's text with secrets scrubbed.
/// Title and text of the low-disk alert (`temp_dir`: about the system's temp folder).
fn disk_low_text(free_bytes: u64, total_bytes: u64, temp_dir: Option<&str>) -> (String, String) {
    const GB: f64 = 1_000_000_000.0;
    let gb = |bytes: u64| {
        let n = bytes as f64 / GB;
        if n < 10.0 {
            format!("{n:.1} GB")
        } else {
            format!("{n:.0} GB")
        }
    };
    let free = gb(free_bytes);
    if let Some(temp) = temp_dir {
        return (
            "Temp folder almost full".to_string(),
            format!(
                "{free} left of {} in {temp}. Programs that write temp files there may start to fail.",
                gb(total_bytes)
            ),
        );
    }
    (
        "Disk almost full".to_string(),
        format!(
            "{free} left of {:.0} GB on the disk Kvistcode uses. Settings → Storage can free space.",
            total_bytes as f64 / GB
        ),
    )
}

fn push_text(detail: &str, reason: AttentionReason, title: &str, body: &str) -> (String, String) {
    use kvistcode_core::redact::redact_secrets;
    if detail == "full" {
        return (
            redact_secrets(title).into_owned(),
            redact_secrets(body).into_owned(),
        );
    }
    let generic = match reason {
        AttentionReason::Permission => "Needs you",
        // Not "Finished" when the turn ended with launched work still going.
        AttentionReason::Done if body.starts_with(kvistcode_core::workflow::TURN_ONLY_PREFIX) => {
            "Finished its turn; work is still running"
        }
        AttentionReason::Done if kvistcode_core::limit_resume::is_resumed_body(body) => {
            "Resumed after the rate limit reset"
        }
        AttentionReason::Done => "Finished",
        AttentionReason::Error => "Stopped with an error",
    };
    (redact_secrets(title).into_owned(), generic.to_string())
}

/// The phone app's page for a push about `agent_id`: the agent, or the inbox for an alert
/// about several agents at once ("Resumed 3 agents").
fn push_route(agent_id: &str, reason: AttentionReason, body: &str) -> String {
    let plain = !agent_id.is_empty()
        && agent_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let grouped =
        reason == AttentionReason::Done && kvistcode_core::limit_resume::is_resumed_body(body);
    if plain && !grouped {
        format!("agent/{agent_id}")
    } else {
        "inbox".into()
    }
}

fn push_ntfy(
    url: String,
    reason: AttentionReason,
    title: String,
    body: String,
    click: Option<String>,
    sending: webhooks::Sending,
) {
    let spawned = std::thread::Builder::new()
        .name("kvistcode-ntfy".into())
        .spawn(move || {
            let _sending = sending;
            if let Err(e) = send_ntfy(&url, reason, &title, &body, click.as_deref()) {
                warn!("{e}");
            }
        });
    if let Err(e) = spawned {
        warn!("could not spawn ntfy thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alerts::{parse_hhmm, validate_hhmm, validate_quiet_hours};
    use kvistcode_core::QuietHours;

    fn q(start: &str, end: &str) -> QuietHours {
        QuietHours {
            enabled: true,
            start: start.into(),
            end: end.into(),
        }
    }

    #[test]
    fn minimal_push_is_generic_and_full_is_scrubbed() {
        let body = "run: curl -H 'Authorization: Bearer abcdefghijklmnop1234' x";
        let (t, b) = push_text("minimal", AttentionReason::Permission, "Fix login", body);
        assert_eq!((t.as_str(), b.as_str()), ("Fix login", "Needs you"));
        let (_, b) = push_text("minimal", AttentionReason::Error, "x", body);
        assert_eq!(b, "Stopped with an error");
        let (_, b) = push_text("full", AttentionReason::Done, "x", body);
        assert!(
            b.starts_with("run: curl") && !b.contains("abcdefghijklmnop1234"),
            "{b}"
        );
    }

    #[test]
    fn taskbar_flash_follows_the_notification_switches() {
        let on = NotificationSettings::default();
        assert!(flashes_taskbar(&on, AttentionReason::Done, false));
        // The window is in front: nothing to flash.
        assert!(!flashes_taskbar(&on, AttentionReason::Done, true));
        // Notifications off, or this kind of alert off: no flash either.
        let off = NotificationSettings {
            enabled: false,
            ..on.clone()
        };
        assert!(!flashes_taskbar(&off, AttentionReason::Permission, false));
        let no_done = NotificationSettings {
            on_done: false,
            ..on.clone()
        };
        assert!(!flashes_taskbar(&no_done, AttentionReason::Done, false));
        assert!(flashes_taskbar(&no_done, AttentionReason::Error, false));
    }

    #[test]
    fn minimal_push_does_not_say_finished_while_work_still_runs() {
        let running = "Finished its turn. A workflow is still running (5 agents).";
        let (_, b) = push_text("minimal", AttentionReason::Done, "x", running);
        assert_eq!(b, "Finished its turn; work is still running");
        let (_, b) = push_text("minimal", AttentionReason::Done, "x", "All 6 tests pass");
        assert_eq!(b, "Finished");
    }

    #[test]
    fn alert_titles_name_the_project_once() {
        assert_eq!(project_name("/home/me/Projects/shop-app"), "shop-app");
        assert_eq!(project_name(""), "");
        assert_eq!(
            title_with_project("Fix tests", "shop-app"),
            "Fix tests · shop-app"
        );
        // Already named (any case), or no project: the title as it is.
        assert_eq!(title_with_project("KvistCode", "Kvistcode"), "KvistCode");
        assert_eq!(
            title_with_project("Review shop-app login", "Shop-App"),
            "Review shop-app login"
        );
        assert_eq!(title_with_project("Fix tests", "  "), "Fix tests");
    }

    fn t(s: &str) -> NaiveTime {
        parse_hhmm(s).unwrap()
    }

    #[test]
    fn quiet_hours_same_day() {
        let qh = q("12:00", "14:00");
        assert!(!quiet_hours_active(&qh, t("11:59")));
        assert!(quiet_hours_active(&qh, t("12:00")));
        assert!(quiet_hours_active(&qh, t("13:30")));
        assert!(!quiet_hours_active(&qh, t("14:00")));
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let qh = q("22:00", "08:00");
        assert!(quiet_hours_active(&qh, t("23:15")));
        assert!(quiet_hours_active(&qh, t("00:00")));
        assert!(quiet_hours_active(&qh, t("07:59")));
        assert!(!quiet_hours_active(&qh, t("08:00")));
        assert!(!quiet_hours_active(&qh, t("21:59")));
    }

    #[test]
    fn quiet_hours_disabled_or_invalid() {
        let mut qh = q("22:00", "08:00");
        qh.enabled = false;
        assert!(!quiet_hours_active(&qh, t("23:00")));
        assert!(!quiet_hours_active(&q("nope", "08:00"), t("23:00")));
    }

    #[test]
    fn quiet_hours_strings_are_validated() {
        for ok in ["00:00", "08:30", "23:59"] {
            assert!(validate_hhmm(ok).is_ok(), "{ok}");
        }
        for bad in [
            "24:00", "12:60", "7:30", "07:3", " 07:30", "0730", "ab:cd", "", "07:30:00",
        ] {
            assert!(validate_hhmm(bad).is_err(), "{bad}");
        }
        let mut qh = q("22:00", "nope");
        assert!(validate_quiet_hours(&qh).is_err());
        qh.enabled = false;
        assert!(validate_quiet_hours(&qh).is_ok());
    }

    #[test]
    fn the_temp_folder_alert_names_the_folder() {
        let (title, body) = disk_low_text(400_000_000, 7_800_000_000, Some("/tmp"));
        assert_eq!(title, "Temp folder almost full");
        assert_eq!(
            body,
            "0.4 GB left of 7.8 GB in /tmp. Programs that write temp files there may start to fail."
        );
        let (title, _) = disk_low_text(400_000_000, 7_800_000_000, None);
        assert_eq!(title, "Disk almost full");
    }
}

/// The engine itself, driven with a fake clock, fake agents and a receiver on this computer
/// (never a real ntfy, Slack or webhook host).
#[cfg(test)]
mod engine_tests {
    use super::*;
    use crate::commands::MASKED;
    use std::io::{Read, Write};
    use std::sync::mpsc;

    /// One HTTP request the receiver got.
    #[derive(Debug)]
    struct Request {
        path: String,
        /// Lower-cased.
        head: String,
        body: String,
    }

    /// An HTTP receiver on 127.0.0.1 (random port) that answers every request with `status`
    /// and hands each over. Stops by itself after a minute.
    fn receiver(status: u16) -> (String, Inbox) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(60);
            while Instant::now() < until {
                let Ok((mut conn, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let _ = conn.set_nonblocking(false);
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let n = conn.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break buf.len();
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while buf.len() < header_end + len {
                    let n = conn.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let request = Request {
                    path: head.split_whitespace().nth(1).unwrap_or_default().into(),
                    body: String::from_utf8_lossy(&buf[header_end..]).into_owned(),
                    head,
                };
                if tx.send(request).is_err() {
                    return;
                }
            }
        });
        (
            base,
            Inbox {
                rx,
                held: Mutex::new(Vec::new()),
            },
        )
    }

    /// What the receiver got, by path.
    struct Inbox {
        rx: mpsc::Receiver<Request>,
        /// Requests to other paths, kept for later.
        held: Mutex<Vec<Request>>,
    }

    impl Inbox {
        /// The oldest request to `path` not taken yet, or None after a few seconds.
        fn next_to(&self, path: &str) -> Option<Request> {
            {
                let mut held = self.held.lock();
                if let Some(i) = held.iter().position(|r| r.path == path) {
                    return Some(held.remove(i));
                }
            }
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                let left = until.checked_duration_since(Instant::now())?;
                match self.rx.recv_timeout(left) {
                    Ok(r) if r.path == path => return Some(r),
                    Ok(r) => self.held.lock().push(r),
                    Err(_) => return None,
                }
            }
        }
    }

    struct FakeClock {
        start: Instant,
        offset: Mutex<Duration>,
        time: Mutex<NaiveTime>,
    }

    impl FakeClock {
        fn at(time: &str) -> Arc<FakeClock> {
            Arc::new(FakeClock {
                start: Instant::now(),
                offset: Mutex::new(Duration::ZERO),
                time: Mutex::new(crate::alerts::parse_hhmm(time).unwrap()),
            })
        }
        fn advance(&self, by: Duration) {
            *self.offset.lock() += by;
        }
        fn set_time(&self, time: &str) {
            *self.time.lock() = crate::alerts::parse_hhmm(time).unwrap();
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.start + *self.offset.lock()
        }
        fn local_time(&self) -> NaiveTime {
            *self.time.lock()
        }
    }

    #[derive(Default)]
    struct FakeSource {
        settings: Mutex<Settings>,
        agents: Mutex<Vec<Agent>>,
    }

    impl Source for FakeSource {
        fn settings(&self) -> Settings {
            self.settings.lock().clone()
        }
        fn agent(&self, agent_id: &str) -> Option<Agent> {
            self.agents
                .lock()
                .iter()
                .find(|a| a.id == agent_id)
                .cloned()
        }
        fn agents(&self) -> anyhow::Result<Vec<Agent>> {
            Ok(self.agents.lock().clone())
        }
        fn latest_pending_request(&self, _: &str) -> Option<String> {
            Some("r1".into())
        }
    }

    #[derive(Default)]
    struct Recorded {
        toasts: Mutex<Vec<Toast>>,
        flashes: Mutex<usize>,
    }

    impl Surface for Recorded {
        fn notify(&self, toast: Toast) {
            self.toasts.lock().push(toast);
        }
        fn request_attention(&self) {
            *self.flashes.lock() += 1;
        }
    }

    fn agent(id: &str, title: &str, status: &str) -> Agent {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "provider": "claude", "accountId": "x",
            "projectPath": "/home/me/shop-app", "cwd": "/home/me/shop-app",
            "worktree": false, "status": status, "running": true,
            "branch": null, "baseBranch": null, "baseCommit": null,
            "sessionId": null, "groupId": null, "createdAt": 0,
            "updatedAt": 0, "lastActivityAt": 0, "costUsd": 0.0,
            "tokensUsed": 0, "contextUsed": null, "contextSize": null,
            "unread": false, "archived": false, "lastMessage": null,
            "pendingPermissions": 1
        }))
        .unwrap()
    }

    /// Settings with a webhook target (`events`) and an ntfy URL on the receiver at `base`.
    fn settings(base: &str, events: serde_json::Value) -> Settings {
        let mut s = Settings::default();
        s.notifications.enabled = true;
        s.ntfy_url = Some(format!("{base}/secret-topic"));
        s.alert_targets = serde_json::from_value(serde_json::json!([{
            "id": "t1", "name": "Hook", "kind": "webhook",
            "url": format!("{base}/hook"), "events": events,
        }]))
        .unwrap();
        s
    }

    struct Rig {
        engine: Arc<Engine>,
        source: Arc<FakeSource>,
        clock: Arc<FakeClock>,
        surface: Arc<Recorded>,
        rx: Inbox,
    }

    /// An engine with no window (as on kvistcode-server), one waiting agent and the receiver.
    fn rig(events: serde_json::Value) -> Rig {
        let (base, rx) = receiver(200);
        let source = Arc::new(FakeSource::default());
        *source.settings.lock() = settings(&base, events);
        source
            .agents
            .lock()
            .push(agent("a1", "Fix login", "needs_permission"));
        let clock = FakeClock::at("12:00");
        let surface = Arc::new(Recorded::default());
        let engine = Arc::new(Engine::new(
            source.clone(),
            surface.clone(),
            clock.clone(),
            false,
        ));
        Rig {
            engine,
            source,
            clock,
            surface,
            rx,
        }
    }

    fn events(needs_you: bool, finished: bool, failed: bool) -> serde_json::Value {
        serde_json::json!({
            "needsYou": needs_you, "finished": finished, "failed": failed, "budget": false
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_low_disk_event_alerts_everywhere_but_not_in_quiet_hours() {
        let r = rig(events(false, false, true));
        r.engine.on_event(&KvistcodeEvent::DiskLow {
            free_bytes: 4_200_000_000,
            total_bytes: 230_000_000_000,
            temp_dir: None,
        });
        let rx = r.rx;
        let (hook, push, rx) = tokio::task::spawn_blocking(move || {
            let hook = rx.next_to("/hook").expect("a webhook");
            let push = rx.next_to("/secret-topic").expect("a push");
            (hook, push, rx)
        })
        .await
        .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&hook.body).unwrap();
        assert_eq!(sent["event"], "failed", "{sent}");
        assert!(push.body.contains("4.2 GB left of 230 GB"), "{}", push.body);
        let toasts = r.surface.toasts.lock().clone();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].title, "Disk almost full");
        assert!(toasts[0].agent_id.is_none());

        // Quiet hours: nothing at all.
        let mut s = r.source.settings.lock().clone();
        s.quiet_hours.enabled = true;
        s.quiet_hours.start = "11:00".into();
        s.quiet_hours.end = "13:00".into();
        *r.source.settings.lock() = s;
        assert!(!r.engine.on_disk_low(1, 2, None));
        assert_eq!(r.surface.toasts.lock().len(), 1);
        drop(rx);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_attention_event_sends_a_webhook_and_a_push() {
        let r = rig(events(true, true, true));
        // Fed as kvistcode-server's event pump does.
        r.engine.on_event(&KvistcodeEvent::Attention {
            agent_id: "a1".into(),
            reason: AttentionReason::Permission,
            title: "Fix login".into(),
            body: "Run `ls`?".into(),
            request_id: Some("r1".into()),
        });
        let rx = r.rx;
        let (hook, push) = tokio::task::spawn_blocking(move || {
            let hook = rx.next_to("/hook").expect("a webhook");
            let push = rx.next_to("/secret-topic").expect("a push");
            (hook, push)
        })
        .await
        .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&hook.body).unwrap();
        assert_eq!(sent["event"], "needs_you", "{sent}");
        assert_eq!(sent["agent"], "Fix login");
        assert_eq!(sent["project"], "shop-app");
        // A minimal push: the title, generic text, high priority.
        assert_eq!(push.body, "Needs you");
        assert!(push.head.contains("title: fix login"), "{}", push.head);
        assert!(push.head.contains("priority: high"), "{}", push.head);
        // No window: the taskbar flash is asked of the surface (a no-op on the server).
        assert_eq!(r.surface.toasts.lock().len(), 1);
        assert_eq!(*r.surface.flashes.lock(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_push_opens_the_agent_and_a_minimal_one_names_no_address() {
        let r = rig(events(false, false, false));
        let push = |engine: &Arc<Engine>, agent_id: &str, body: &str| {
            engine.on_attention(agent_id, AttentionReason::Done, "Fix login", body, None);
        };
        // Minimal: no link (it would tell the ntfy server where this Kvistcode is).
        r.engine
            .set_link_base(|| Some("https://box.tailnet.ts.net/".into()));
        push(&r.engine, "a1", "Done");
        let rx = r.rx;
        let (minimal, rx) =
            tokio::task::spawn_blocking(move || (rx.next_to("/secret-topic").expect("a push"), rx))
                .await
                .unwrap();
        assert!(!minimal.head.contains("click:"), "{}", minimal.head);

        r.source.settings.lock().ntfy_detail = "full".into();
        push(&r.engine, "a1", "Done");
        push(
            &r.engine,
            "a1",
            "Resumed 3 agents after your rate limit reset",
        );
        // Each push is sent on its own, so the two may arrive in either order.
        let (agent, grouped, rx) = tokio::task::spawn_blocking(move || {
            let first = rx.next_to("/secret-topic").expect("a push");
            let second = rx.next_to("/secret-topic").expect("a push");
            if first.head.contains("#/inbox") {
                (second, first, rx)
            } else {
                (first, second, rx)
            }
        })
        .await
        .unwrap();
        assert!(
            agent
                .head
                .contains("click: https://box.tailnet.ts.net/#/agent/a1\r\n"),
            "{}",
            agent.head
        );
        assert!(
            grouped
                .head
                .contains("click: https://box.tailnet.ts.net/#/inbox\r\n"),
            "{}",
            grouped.head
        );

        // The phone server is off: no link.
        r.engine.set_link_base(|| None);
        push(&r.engine, "a1", "Done");
        let off = tokio::task::spawn_blocking(move || rx.next_to("/secret-topic").expect("a push"))
            .await
            .unwrap();
        assert!(!off.head.contains("click:"), "{}", off.head);
    }

    #[test]
    fn push_links_go_to_the_agent_or_the_inbox() {
        let done = AttentionReason::Done;
        assert_eq!(push_route("a1", done, "Done"), "agent/a1");
        assert_eq!(
            push_route("a1", done, "Resumed 2 agents after your rate limit reset"),
            "inbox"
        );
        assert_eq!(push_route("", done, "Done"), "inbox");
        assert_eq!(push_route("../x?y", done, "Done"), "inbox");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_notice_goes_to_alert_targets_and_the_phone() {
        let r = rig(events(false, true, true));
        assert!(r.engine.server_notice(
            "Kvistcode restarted for an update",
            "2 agents resumed.",
            false
        ));
        assert!(r
            .engine
            .server_notice("Update failed to start", "Went back to 1.1.5.", true));
        let rx = r.rx;
        let (first, second, push) = tokio::task::spawn_blocking(move || {
            let first = rx.next_to("/hook").expect("a webhook");
            let second = rx.next_to("/hook");
            let push = rx.next_to("/secret-topic").expect("a push");
            (first, second, push)
        })
        .await
        .unwrap();
        // The second may be held back and sent with the first (the rate limit).
        let sent = format!(
            "{}{}",
            first.body,
            second.map(|r| r.body).unwrap_or_default()
        );
        assert!(sent.contains("restarted for an update"), "{sent}");
        assert!(push.body.contains("agents resumed") || push.body.contains("Went back"));
        assert!(
            r.surface.toasts.lock().is_empty(),
            "no toast for the server"
        );
    }

    #[test]
    fn quiet_hours_hold_back_webhooks_and_pushes() {
        let r = rig(events(true, true, true));
        r.source.settings.lock().quiet_hours = kvistcode_core::QuietHours {
            enabled: true,
            start: "22:00".into(),
            end: "08:00".into(),
        };
        r.clock.set_time("23:30");
        r.engine
            .on_attention("a1", AttentionReason::Error, "At night", "boom", None);
        assert!(r.surface.toasts.lock().is_empty());
        assert_eq!(*r.surface.flashes.lock(), 0);
        // After quiet hours the next alert goes, and it is the first thing either target got.
        r.clock.set_time("08:00");
        r.engine
            .on_attention("a1", AttentionReason::Error, "Morning", "boom", None);
        let push = r.rx.next_to("/secret-topic").expect("a push");
        assert!(push.head.contains("title: morning"), "{}", push.head);
        let hook = r.rx.next_to("/hook").expect("a webhook");
        assert!(hook.body.contains("Morning"), "{}", hook.body);
        assert!(!hook.body.contains("At night"), "{}", hook.body);
    }

    #[test]
    fn the_per_reason_switches_choose_what_goes_out() {
        // The target wants failures only; notifications (and so pushes) are off for "finished".
        let r = rig(events(false, false, true));
        r.source.settings.lock().notifications.on_done = false;
        r.engine
            .on_attention("a1", AttentionReason::Done, "All done", "ok", None);
        assert!(r.surface.toasts.lock().is_empty());
        assert_eq!(*r.surface.flashes.lock(), 0);
        r.engine
            .on_attention("a1", AttentionReason::Error, "It broke", "boom", None);
        let push = r.rx.next_to("/secret-topic").expect("a push");
        assert!(push.head.contains("title: it broke"), "{}", push.head);
        assert_eq!(push.body, "Stopped with an error");
        let hook = r.rx.next_to("/hook").expect("a webhook");
        let sent: serde_json::Value = serde_json::from_str(&hook.body).unwrap();
        assert_eq!(sent["event"], "failed", "{sent}");

        // The notifications master switch off: no push at all (webhooks choose their own).
        r.source.settings.lock().notifications.enabled = false;
        r.engine
            .on_attention("a1", AttentionReason::Error, "Again", "boom", None);
        r.source.settings.lock().notifications.enabled = true;
        r.engine
            .on_attention("a1", AttentionReason::Error, "Sentinel", "boom", None);
        let push = r.rx.next_to("/secret-topic").expect("a push");
        assert!(push.head.contains("title: sentinel"), "{}", push.head);
    }

    #[test]
    fn a_waiting_approval_is_escalated_once() {
        let r = rig(events(false, false, false));
        r.source.settings.lock().escalate_after_mins = 1;
        r.engine.on_attention(
            "a1",
            AttentionReason::Permission,
            "Fix login",
            "Run `ls`?",
            Some("r1"),
        );
        let push = r.rx.next_to("/secret-topic").expect("the first push");
        assert_eq!(push.body, "Needs you");
        let toasts = || r.surface.toasts.lock().len();
        assert_eq!(toasts(), 1);

        // Not yet.
        r.clock.advance(Duration::from_secs(30));
        r.engine.escalation_tick();
        assert_eq!(toasts(), 1);
        // Due, but during quiet hours: kept for later rather than used up.
        r.source.settings.lock().quiet_hours = kvistcode_core::QuietHours {
            enabled: true,
            start: "12:00".into(),
            end: "13:00".into(),
        };
        r.clock.advance(Duration::from_secs(31));
        r.engine.escalation_tick();
        assert_eq!(toasts(), 1);
        // Quiet hours over: the one re-ping.
        r.clock.set_time("13:00");
        r.engine.escalation_tick();
        assert_eq!(toasts(), 2);
        let push = r.rx.next_to("/secret-topic").expect("the escalation push");
        assert!(
            push.head.contains("title: still waiting: fix login"),
            "{}",
            push.head
        );
        assert_eq!(r.surface.toasts.lock()[1].request_id.as_deref(), Some("r1"));
        // Only once.
        r.clock.advance(Duration::from_secs(600));
        r.engine.escalation_tick();
        r.engine.escalation_tick();
        assert_eq!(toasts(), 2);

        // A new request for the same agent starts its own clock.
        r.engine.on_attention(
            "a1",
            AttentionReason::Permission,
            "Fix login",
            "Again?",
            Some("r2"),
        );
        assert_eq!(toasts(), 3);
        r.clock.advance(Duration::from_secs(61));
        r.engine.escalation_tick();
        assert_eq!(toasts(), 4);

        // Answered: nothing more, and its bookkeeping is gone.
        r.engine.on_permission_resolved("a1", "r2");
        r.source.agents.lock()[0].status = AgentStatus::Idle;
        r.clock.advance(Duration::from_secs(600));
        r.engine.escalation_tick();
        assert_eq!(toasts(), 4);
        assert!(r.engine.pending.lock().is_empty());
    }

    #[test]
    fn push_errors_never_carry_the_topic_or_token() {
        // Nothing listens on this port.
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!(
                "http://{}/secret-topic-xyz?auth=tk_secret_123",
                l.local_addr().unwrap()
            )
        };
        let err = test_push(None, Some(&dead)).unwrap_err();
        assert!(
            !err.contains("secret-topic-xyz") && !err.contains("tk_secret_123"),
            "{err}"
        );
        assert!(err.contains("127.0.0.1"), "{err}");
        // A server that says no.
        let (base, _rx) = receiver(500);
        let url = format!("{base}/secret-topic-xyz?auth=tk_secret_123");
        let err = test_push(None, Some(&url)).unwrap_err();
        assert!(err.contains("500"), "{err}");
        assert!(
            !err.contains("secret-topic-xyz") && !err.contains("tk_secret_123"),
            "{err}"
        );
        // Refused before any request, without quoting the URL.
        let err = test_push(None, Some("http://8.8.8.8/secret-topic-xyz")).unwrap_err();
        assert!(!err.contains("secret-topic-xyz"), "{err}");
    }

    #[test]
    fn a_masked_push_url_means_the_saved_one() {
        let (base, rx) = receiver(200);
        let saved = format!("{base}/saved-topic");
        // What a browser was shown comes back: the saved URL is tested, not the placeholder.
        assert_eq!(test_push(Some(&saved), Some(MASKED)), Ok(true));
        let push = rx.next_to("/saved-topic").expect("a push to the saved URL");
        assert!(
            push.body.contains("Phone pushes are working"),
            "{}",
            push.body
        );
        // Nothing saved: nothing to test (and never a request to the placeholder).
        assert_eq!(test_push(None, Some(MASKED)), Ok(false));
        assert_eq!(test_push(Some("  "), None), Ok(false));
        // A typed URL wins over the saved one.
        let typed = format!("{base}/typed-topic");
        assert_eq!(test_push(Some(&saved), Some(&typed)), Ok(true));
        assert!(rx.next_to("/typed-topic").is_some());
    }

    #[test]
    fn an_alert_late_for_an_answered_request_is_dropped() {
        let r = rig(events(false, false, false));
        // Answered before the alert's blocking thread got to it.
        r.engine.on_permission_resolved("a1", "r1");
        r.engine.on_attention(
            "a1",
            AttentionReason::Permission,
            "Fix login",
            "Run `ls`?",
            Some("r1"),
        );
        assert!(r.surface.toasts.lock().is_empty());
        // Nothing left to escalate either.
        r.source.settings.lock().escalate_after_mins = 1;
        r.clock.advance(Duration::from_secs(120));
        r.engine.escalation_tick();
        assert!(r.surface.toasts.lock().is_empty());
        // Another request still alerts.
        r.engine.on_attention(
            "a1",
            AttentionReason::Permission,
            "Fix login",
            "Run `pwd`?",
            Some("r2"),
        );
        assert_eq!(r.surface.toasts.lock().len(), 1);
    }
}
