//! The headless server's status at a glance: what `kvistcode-server --status` prints, the
//! block its diagnostics start with, and what the web app's About card shows.

use std::fmt::Write;

use kvistcode_core::{now_ms, AgentStatus};
use serde::{Deserialize, Serialize};

use crate::{DeviceLevel, Remote, TailscaleState};

/// This run of the server, as the host saw it start (set once, at startup).
#[derive(Clone, Debug)]
pub struct ServerRun {
    /// Unix ms.
    pub started_at: i64,
    /// Why the server started this time, in words ("Update from 1.1.4").
    pub last_restart: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub version: String,
    /// How browsers reach it, in words ("Tailscale", "LAN", "This computer only").
    pub mode: String,
    pub address: Option<String>,
    /// Unix ms.
    pub started_at: Option<i64>,
    pub uptime_secs: Option<u64>,
    pub last_restart: Option<String>,
    /// `None`: updates are off (--no-tool-updates).
    pub auto_update: Option<bool>,
    /// The last update check (unix ms).
    pub last_check: Option<i64>,
    /// A newer version out but not installed yet.
    pub update_available: Option<String>,
    /// A version installed and waiting for a restart.
    pub update_waiting: Option<String>,
    /// Tailscale's state in words, while the server is reached over Tailscale.
    pub tailscale: Option<String>,
    pub full_devices: usize,
    pub phone_devices: usize,
    pub agents_working: usize,
    pub agents_waiting: usize,
}

impl Remote {
    /// This run's start and why it started (the headless server sets it).
    pub fn set_server_run(&self, run: ServerRun) {
        *self.server_run.lock() = Some(run);
    }

    /// The server's status (see [`ServerStatus`]). Reads only: no pairing code is made.
    pub fn server_status(&self) -> ServerStatus {
        let core = self.core();
        let settings = core.settings().map(|s| s.remote).unwrap_or_default();
        let mode = if settings.tailscale {
            "Tailscale"
        } else if settings.lan && settings.https {
            "LAN over HTTPS"
        } else if settings.lan {
            "LAN"
        } else {
            "This computer only"
        };
        let tailscale = settings.tailscale.then(|| {
            let ts = self.tailscale.lock();
            match ts.status.as_ref() {
                None => "checking".to_string(),
                Some(s) => {
                    let word = tailscale_word(s.state);
                    match s.message.as_deref().filter(|m| !m.is_empty()) {
                        Some(m) if s.state != TailscaleState::On => format!("{word}: {m}"),
                        _ => word.to_string(),
                    }
                }
            }
        });
        let (full_devices, phone_devices) = {
            let tokens = self.tokens.lock();
            let full = tokens
                .devices
                .iter()
                .filter(|d| d.level == DeviceLevel::Full)
                .count();
            (full, tokens.devices.len() - full)
        };
        let agents = core.agents().unwrap_or_default();
        let agents_working = agents
            .iter()
            .filter(|a| matches!(a.status, AgentStatus::Starting | AgentStatus::Working))
            .count();
        let agents_waiting = agents
            .iter()
            .filter(|a| a.status == AgentStatus::NeedsPermission)
            .count();
        let update = self.updater.lock().clone().map(|u| u.status());
        let run = self.server_run.lock().clone();
        let now = now_ms();
        ServerStatus {
            version: self.version.clone(),
            mode: mode.into(),
            address: self.base_url(),
            started_at: run.as_ref().map(|r| r.started_at),
            uptime_secs: run
                .as_ref()
                .map(|r| (now.saturating_sub(r.started_at).max(0) / 1000) as u64),
            last_restart: run.map(|r| r.last_restart),
            auto_update: update
                .as_ref()
                .map(|u| u["auto"].as_bool().unwrap_or(false)),
            last_check: update.as_ref().and_then(|u| u["checkedAt"].as_i64()),
            update_available: update
                .as_ref()
                .filter(|u| u["installed"].is_null())
                .and_then(|u| u["latest"]["version"].as_str().map(str::to_string)),
            update_waiting: update
                .as_ref()
                .and_then(|u| u["installed"].as_str().map(str::to_string)),
            tailscale,
            full_devices,
            phone_devices,
            agents_working,
            agents_waiting,
        }
    }
}

fn tailscale_word(state: TailscaleState) -> &'static str {
    match state {
        TailscaleState::Checking => "checking",
        TailscaleState::NotInstalled => "not installed",
        TailscaleState::NotConnected => "not connected",
        TailscaleState::NeedsOperator => "needs operator rights",
        TailscaleState::NeedsHttps => "needs HTTPS certificates turned on",
        TailscaleState::On => "on",
        TailscaleState::Error => "error",
    }
}

/// "3d 4h", "2h 5m", "40s".
fn span(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl ServerStatus {
    /// Aligned text lines. `address`: show where the server is reached (left out of
    /// diagnostics, which people paste into public bug reports). `now`: unix ms.
    pub fn render(&self, address: bool, now: i64) -> String {
        let mut s = String::new();
        let mut line = |k: &str, v: &str| {
            let _ = writeln!(s, "{:<14}{v}", format!("{k}:"));
        };
        line("Version", &self.version);
        line("Mode", &self.mode);
        if address {
            line(
                "Address",
                self.address.as_deref().unwrap_or("not listening"),
            );
        }
        if let Some(ts) = &self.tailscale {
            line("Tailscale", ts);
        }
        if let Some(up) = self.uptime_secs {
            line("Up", &span(up));
        }
        if let Some(why) = &self.last_restart {
            line("Last start", why);
        }
        let checked = self
            .last_check
            .map(|t| {
                format!(
                    ", last checked {} ago",
                    span((now - t).max(0) as u64 / 1000)
                )
            })
            .unwrap_or_else(|| ", not checked yet".into());
        match self.auto_update {
            None => line("Updates", "off (--no-tool-updates)"),
            Some(true) => line("Updates", &format!("automatic{checked}")),
            Some(false) => line("Updates", &format!("by hand{checked}")),
        }
        if let Some(v) = &self.update_waiting {
            line(
                "Update",
                &format!("{v} installed; restarts once no agent is working"),
            );
        } else if let Some(v) = &self.update_available {
            line("Update", &format!("{v} is out"));
        }
        line(
            "Devices",
            &format!(
                "{} with full access, {}",
                self.full_devices,
                plural(self.phone_devices, "phone", "phones")
            ),
        );
        line(
            "Agents",
            &format!(
                "{} working, {} waiting for approval",
                self.agents_working, self.agents_waiting
            ),
        );
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_reads_as_aligned_lines() {
        let status = ServerStatus {
            version: "1.2.0".into(),
            mode: "Tailscale".into(),
            address: Some("https://box.tail1.ts.net:8443".into()),
            started_at: Some(0),
            uptime_secs: Some(3 * 3600 + 5 * 60),
            last_restart: Some("Update from 1.1.9".into()),
            auto_update: Some(true),
            last_check: Some(1_000_000 - 7_200_000),
            update_available: None,
            update_waiting: Some("1.2.1".into()),
            tailscale: Some("on".into()),
            full_devices: 1,
            phone_devices: 2,
            agents_working: 3,
            agents_waiting: 1,
        };
        let text = status.render(true, 1_000_000);
        assert_eq!(
            text,
            "Version:      1.2.0\n\
             Mode:         Tailscale\n\
             Address:      https://box.tail1.ts.net:8443\n\
             Tailscale:    on\n\
             Up:           3h 5m\n\
             Last start:   Update from 1.1.9\n\
             Updates:      automatic, last checked 2h 0m ago\n\
             Update:       1.2.1 installed; restarts once no agent is working\n\
             Devices:      1 with full access, 2 phones\n\
             Agents:       3 working, 1 waiting for approval\n"
        );
        // Diagnostics leave the address out.
        assert!(!status.render(false, 1_000_000).contains("ts.net"));
        let off = ServerStatus {
            auto_update: None,
            ..status
        };
        assert!(off
            .render(true, 0)
            .contains("Updates:      off (--no-tool-updates)"));
        assert_eq!(span(40), "40s");
        assert_eq!(span(2 * 86_400 + 5 * 3600), "2d 5h");
    }
}
