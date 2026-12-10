//! Chunk A: settings and onboarding (what the window loads at start, settings writes, the
//! token saver, sandbox detection, alert tests, the phone server and the local MCP server).

use anyhow::Result;
use kvistcode_core::{Core, KvistcodeEvent};
use serde_json::Value;

use super::{platform, AppState, ProviderCache};
use crate::invoke::{not_served, to_json, Answer, Call, DeviceLevel::Phone, Served};

/// How long `get_state` waits for the provider check before answering without it.
const PROVIDERS_BOOT_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Everything the window loads at start. Detection runs every CLI's --version, which can be
/// slow: this doesn't wait for it past a short while (the host sends `ProvidersChanged` when
/// it ends). Unmasked: callers that send it off the machine call `AppState::mask_secrets`.
pub async fn get_state(core: &Core, providers: &ProviderCache, version: &str) -> Result<AppState> {
    let (settings, settings_revision) = core.settings_with_revision();
    Ok(AppState {
        agents: core.agents()?,
        accounts: core.accounts()?,
        providers: tokio::time::timeout(PROVIDERS_BOOT_WAIT, providers.get())
            .await
            .unwrap_or_default(),
        settings,
        settings_revision,
        version: version.to_string(),
        platform: platform(),
    })
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[("get_state", Phone)];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, _args: Value) -> Answer {
    let remote = call.remote;
    match command {
        "get_state" => {
            let mut state = get_state(&call.core(), &remote.providers, &remote.version).await?;
            state.mask_secrets();
            to_json(state)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(event: &KvistcodeEvent) -> Option<String> {
    match event {
        // With their secret values masked, like `get_state`.
        KvistcodeEvent::SettingsChanged { settings, revision } => {
            let mut settings = settings.clone();
            super::mask_settings(&mut settings);
            serde_json::to_string(&KvistcodeEvent::SettingsChanged {
                settings,
                revision: *revision,
            })
            .ok()
        }
        _ => None,
    }
}
