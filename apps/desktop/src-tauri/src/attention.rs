//! The attention engine: turns `KvistcodeEvent::Attention` into sounds, OS
//! notifications, taskbar flashing and phone pushes, according to settings.
//!
//! The rules (quiet hours, smart mute, per-reason switches, escalation, webhooks and ntfy)
//! live in `kvistcode_remote::attention`, shared with kvistcode-server; this supplies what
//! only the desktop has: the window, sounds and OS notifications.

use std::path::PathBuf;
use std::sync::Arc;

use crate::AppHandle;
use kvistcode_core::{AttentionReason, Core, SoundSettings};
use kvistcode_remote::attention::{Engine, Surface, SystemClock, Toast};
use tauri::{Manager, UserAttentionType};

use crate::notify;
use crate::sound::AudioPlayer;
use crate::window;

pub struct Attention {
    engine: Arc<Engine>,
    desktop: Arc<Desktop>,
}

/// The desktop's side of an alert: sounds, OS notifications and the taskbar.
struct Desktop {
    app: AppHandle,
    audio: AudioPlayer,
    icon: Option<PathBuf>,
}

impl Surface for Desktop {
    fn play(&self, reason: AttentionReason, sounds: &SoundSettings, volume: f32) {
        self.audio.play_scaled(reason, sounds, volume);
    }

    fn notify(&self, toast: Toast) {
        notify::show(
            self.app.clone(),
            self.icon.clone(),
            notify::Toast {
                agent_id: toast.agent_id,
                reason: toast.reason,
                request_id: toast.request_id,
                title: toast.title,
                body: toast.body,
            },
        );
    }

    fn close_for_request(&self, request_id: &str) {
        notify::close_for_request(request_id);
    }

    fn request_attention(&self) {
        // Taskbar flash (Windows) / dock bounce (macOS) / urgency hint (Linux).
        if let Some(w) = window::main_window(&self.app) {
            let _ = w.request_user_attention(Some(UserAttentionType::Informational));
        }
    }
}

impl Attention {
    /// Needs the `Core` managed already (`manage_state` does that first).
    pub fn new(app: AppHandle, icon: Option<PathBuf>) -> Self {
        let core = app.state::<Core>().inner().clone();
        let desktop = Arc::new(Desktop {
            app,
            audio: AudioPlayer::new(),
            icon,
        });
        let engine = Arc::new(Engine::new(
            Arc::new(core),
            desktop.clone(),
            Arc::new(SystemClock),
            // A login launch builds the window hidden and never focuses it: no focus event
            // would ever correct a `true` here, and the hidden app would hold back phone
            // pushes, the taskbar flash and (with smart mute) sounds for the agent the UI
            // had selected.
            !crate::autostart_launch(),
        ));
        // Phone pushes open the agent when tapped, while the phone server is on.
        if let Some(remote) = desktop.app.try_state::<Arc<kvistcode_remote::Remote>>() {
            let remote = remote.inner().clone();
            engine.set_link_base(move || remote.public_url());
        }
        Attention { engine, desktop }
    }

    pub fn set_focus(&self, agent_id: Option<String>) {
        self.engine.set_focus(agent_id);
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.engine.set_window_focused(focused);
        if focused {
            // The user is back: drop the taskbar flash / urgency hint.
            if let Some(w) = window::main_window(&self.desktop.app) {
                let _ = w.request_user_attention(None);
            }
        }
    }

    /// A soft chime for a long task that finished in front of the user (the UI decides
    /// that and calls this). Honors the sound master switch, the setting and quiet hours.
    pub fn chime_watched(&self) {
        let settings = self.engine.settings();
        if !settings.sounds.enabled
            || !settings.sounds.chime_when_watching
            || self.engine.quiet_now(&settings)
            || !self.engine.window_focused()
        {
            return;
        }
        self.desktop
            .audio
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
        self.engine
            .on_attention(agent_id, reason, title, body, request_id);
    }

    /// Called (on a blocking thread) when the disk (or the temp folder's, `temp_dir`) is nearly
    /// full.
    pub fn on_disk_low(&self, free_bytes: u64, total_bytes: u64, temp_dir: Option<&str>) {
        self.engine.on_disk_low(free_bytes, total_bytes, temp_dir);
    }

    /// A permission request was answered: stops its escalation and takes its notification
    /// off the screen. Called by events.rs for every resolved permission or question.
    pub fn on_permission_resolved(&self, agent_id: &str, request_id: &str) {
        self.engine.on_permission_resolved(agent_id, request_id);
    }

    /// The last work an agent launched ended after its turn did: a quiet "everything
    /// finished" alert (see the engine).
    pub fn background_finished(&self, agent_id: &str, agents: Option<u32>, detail: Option<&str>) {
        self.engine.background_finished(agent_id, agents, detail);
    }

    /// Settings → "Preview" button. Ignores quiet hours / mute on purpose.
    pub fn preview(&self, reason: AttentionReason) {
        self.desktop
            .audio
            .play(reason, &self.engine.settings().sounds);
    }

    pub fn test_notification(&self) {
        self.desktop.notify(Toast {
            agent_id: None,
            reason: None,
            request_id: None,
            title: "Kvistcode".into(),
            body: "Notifications are working. You'll hear from your fleet here.".into(),
        });
    }

    /// Settings → "Send test": pushes a test message to `url`, or to the saved ntfy URL.
    /// Blocking (HTTP). Ok(false) when no URL is configured (nothing to test).
    pub fn test_push(&self, url: Option<&str>) -> Result<bool, String> {
        self.engine.test_push(url)
    }

    /// Every 30 s: re-ping once per approval that has waited longer than
    /// `settings.escalateAfterMins`.
    pub fn spawn_escalation(&self) {
        self.engine
            .spawn_escalation(tauri::async_runtime::handle().inner());
    }
}
