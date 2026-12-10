//! The attention engine: turns `KvistcodeEvent::Attention` into sounds, OS
//! notifications, taskbar flashing and phone pushes, according to settings.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::AppHandle;
use chrono::{NaiveTime, Timelike};
use kvistcode_core::{
    AgentStatus, AttentionReason, Core, ItemBody, NotificationSettings, QuietHours, Settings,
};
use parking_lot::Mutex;
use tauri::{Manager, UserAttentionType};
use tracing::{debug, info, warn};

use crate::notify::{self, Toast};
use crate::sound::AudioPlayer;
use crate::webhooks;
use crate::window;
pub(crate) use kvistcode_remote::commands::platform::validate_ntfy_url;
use kvistcode_remote::commands::platform::{self as shared_platform, send_ntfy};

const ESCALATION_TICK: Duration = Duration::from_secs(30);

pub struct Attention {
    app: AppHandle,
    audio: AudioPlayer,
    icon: Option<PathBuf>,
    /// Agent the UI is showing (from `set_focus`).
    focused_agent: Mutex<Option<String>>,
    /// Whether the main window has OS focus (tracked from window events).
    window_focused: AtomicBool,
    /// needs_permission bookkeeping for escalation, keyed by agent id.
    pending: Mutex<HashMap<String, PendingApproval>>,
    /// Slack, Discord and webhook targets.
    webhooks: webhooks::Hub,
}

struct PendingApproval {
    request_id: Option<String>,
    first_seen: Instant,
    escalated: bool,
}

impl Attention {
    pub fn new(app: AppHandle, icon: Option<PathBuf>) -> Self {
        Attention {
            app,
            audio: AudioPlayer::new(),
            icon,
            focused_agent: Mutex::new(None),
            // A login launch builds the window hidden and never focuses it: no focus event
            // would ever correct a `true` here, and the hidden app would hold back phone
            // pushes, the taskbar flash and (with smart mute) sounds for the agent the UI
            // had selected.
            window_focused: AtomicBool::new(!crate::autostart_launch()),
            pending: Mutex::new(HashMap::new()),
            webhooks: webhooks::Hub::default(),
        }
    }

    fn core(&self) -> Core {
        self.app.state::<Core>().inner().clone()
    }

    fn settings(&self) -> Settings {
        self.core().settings().unwrap_or_else(|e| {
            warn!("could not read settings: {e:#}");
            Settings::default()
        })
    }

    pub fn set_focus(&self, agent_id: Option<String>) {
        *self.focused_agent.lock() = agent_id;
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.window_focused.store(focused, Ordering::Relaxed);
        if focused {
            // The user is back: drop the taskbar flash / urgency hint.
            if let Some(w) = window::main_window(&self.app) {
                let _ = w.request_user_attention(None);
            }
        }
    }

    /// A soft chime for a long task that finished in front of the user (the UI decides
    /// that and calls this). Honors the sound master switch, the setting and quiet hours.
    pub fn chime_watched(&self) {
        let settings = self.settings();
        if !settings.sounds.enabled
            || !settings.sounds.chime_when_watching
            || quiet_hours_active(&settings.quiet_hours, local_now())
            || !self.window_focused.load(Ordering::Relaxed)
        {
            return;
        }
        self.audio
            .play_scaled(AttentionReason::Done, &settings.sounds, 0.45);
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
        if reason == AttentionReason::Permission {
            // Start the escalation clock now rather than at the next poll; a new
            // request for the same agent restarts it.
            let mut pending = self.pending.lock();
            let entry = pending.entry(agent_id.to_string());
            let fresh = PendingApproval {
                request_id: request_id.map(str::to_string),
                first_seen: Instant::now(),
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
    }

    /// A permission request was answered (in the app, from the phone, from a
    /// notification, or by the agent giving up): stops its escalation and takes its
    /// notification (with now-pointless Approve/Deny buttons) off the screen.
    ///
    /// Called by events.rs for every `ItemUpserted` whose body is
    /// `ItemBody::Permission { resolution: Some(_), .. }`. As a fallback, the
    /// escalation tick also closes notifications of approvals no longer pending.
    pub fn on_permission_resolved(&self, agent_id: &str, request_id: &str) {
        {
            let mut pending = self.pending.lock();
            if pending
                .get(agent_id)
                .is_some_and(|p| p.request_id.as_deref() == Some(request_id))
            {
                pending.remove(agent_id);
            }
        }
        notify::close_for_request(request_id);
    }

    /// The last work an agent launched (a workflow) ended after its turn did: a second, quiet
    /// "everything finished" alert (the turn-end one said work was still running). The UI only
    /// asks when the user isn't looking at that agent; the usual switches, quiet hours and smart
    /// mute still apply, and the sound is softer.
    pub fn background_finished(&self, agent_id: &str, agents: Option<u32>, detail: Option<&str>) {
        // An agent that is gone (deleted meanwhile): an alert could only say "something finished".
        let Ok(agent) = self.core().agent(agent_id) else {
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
        let window_focused = self.window_focused.load(Ordering::Relaxed);

        // Quiet hours silence everything, including the taskbar flash / dock bounce.
        if quiet_hours_active(&settings.quiet_hours, local_now()) {
            debug!(%agent_id, ?reason, "attention suppressed: quiet hours");
            return false;
        }

        let agent = self.core().agent(agent_id).ok();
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
            // Taskbar flash (Windows) / dock bounce (macOS) / urgency hint (Linux).
            if let Some(w) = window::main_window(&self.app) {
                let _ = w.request_user_attention(Some(UserAttentionType::Informational));
            }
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
            self.audio.play_scaled(reason, &settings.sounds, volume);
        }
        if settings.notifications.enabled && notify_reason_on {
            notify::show(
                self.app.clone(),
                self.icon.clone(),
                Toast {
                    agent_id: Some(agent_id.to_string()),
                    reason: Some(reason),
                    request_id: request_id.map(str::to_string),
                    title: shown_title.clone(),
                    body: body.to_string(),
                },
            );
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
                    push_ntfy(url.to_string(), reason, ptitle, pbody);
                }
            }
        }
        true
    }

    /// Posts the alert to the Slack, Discord and webhook targets that want it.
    fn alert_webhooks(
        &self,
        settings: &Settings,
        agent: Option<&kvistcode_core::Agent>,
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

    /// Settings → "Preview" button. Ignores quiet hours / mute on purpose.
    pub fn preview(&self, reason: AttentionReason) {
        self.audio.play(reason, &self.settings().sounds);
    }

    pub fn test_notification(&self) {
        notify::show(
            self.app.clone(),
            self.icon.clone(),
            Toast {
                agent_id: None,
                reason: None,
                request_id: None,
                title: "Kvistcode".into(),
                body: "Notifications are working. You'll hear from your fleet here.".into(),
            },
        );
    }

    /// Settings → "Send test": pushes a test message to `url`, or to the saved ntfy URL.
    /// Blocking (HTTP). Ok(false) when no URL is configured (nothing to test).
    pub fn test_push(&self, url: Option<&str>) -> Result<bool, String> {
        shared_platform::test_push(self.settings().ntfy_url.as_deref(), url)
    }

    /// Every 30 s: re-ping once per approval that has waited longer than
    /// `settings.escalateAfterMins`.
    pub fn spawn_escalation(self: &Arc<Self>) {
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(ESCALATION_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await; // first tick is immediate
            loop {
                tick.tick().await;
                let this = this.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || this.escalation_tick()).await;
            }
        });
    }

    fn escalation_tick(&self) {
        let core = self.core();
        let settings = self.settings();
        let agents = match core.agents() {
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
            let request = latest_pending_request(&core, &id);
            (id, request)
        })
        .collect();

        // While quiet hours suppress alerts, don't use up the one-time re-ping: it
        // fires on the first tick after they end.
        let quiet = quiet_hours_active(&settings.quiet_hours, local_now());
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
                    first_seen: Instant::now(),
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
                    && entry.first_seen.elapsed() >= threshold
                {
                    due.push((agent.clone(), entry.request_id.clone()));
                }
            }
        }
        // Answered since: their notifications' buttons would do nothing now.
        for request_id in answered {
            notify::close_for_request(&request_id);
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

fn latest_pending_request(core: &Core, agent_id: &str) -> Option<String> {
    core.items(agent_id)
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

fn local_now() -> NaiveTime {
    let now = chrono::Local::now();
    NaiveTime::from_hms_opt(now.hour(), now.minute(), 0).unwrap_or_default()
}

fn parse_hhmm(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.trim().split_once(':')?;
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

/// Validates one quiet-hours bound for the settings save path: exactly "HH:MM",
/// 00:00–23:59.
pub(crate) fn validate_hhmm(s: &str) -> Result<(), String> {
    let bytes = s.as_bytes();
    let well_formed = bytes.len() == 5
        && bytes[2] == b':'
        && [0, 1, 3, 4].iter().all(|&i| bytes[i].is_ascii_digit());
    let in_range = well_formed && {
        let h = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
        let m = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
        h < 24 && m < 60
    };
    if in_range {
        Ok(())
    } else {
        Err(format!(
            "Quiet hours must be times like 22:00 (00:00 to 23:59), not {s:?}"
        ))
    }
}

/// Validates quiet hours for the settings save path. Disabled quiet hours may hold
/// anything (they're never read).
pub(crate) fn validate_quiet_hours(q: &QuietHours) -> Result<(), String> {
    if !q.enabled {
        return Ok(());
    }
    validate_hhmm(&q.start)?;
    validate_hhmm(&q.end)
}

/// `start..end` in local time; ranges may wrap midnight ("22:00".."08:00").
/// start == end means "all day".
pub fn quiet_hours_active(q: &QuietHours, now: NaiveTime) -> bool {
    if !q.enabled {
        return false;
    }
    let (Some(start), Some(end)) = (parse_hhmm(&q.start), parse_hhmm(&q.end)) else {
        return false;
    };
    if start == end {
        true
    } else if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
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

fn push_ntfy(url: String, reason: AttentionReason, title: String, body: String) {
    let spawned = std::thread::Builder::new()
        .name("kvistcode-ntfy".into())
        .spawn(move || {
            if let Err(e) = send_ntfy(&url, reason, &title, &body) {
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
}
