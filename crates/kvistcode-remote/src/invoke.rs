//! `POST /api/invoke/{command}`: the desktop app's commands over HTTP, for the desktop web
//! app the headless server serves (apps/desktop built with `--mode server`). The body is the
//! same JSON object the window passes to Tauri's `invoke`; the answer is the command's result
//! as JSON (`null` for none), or `{"error": ...}`.
//!
//! Deny by default: only the commands in an area's `SERVED` (`commands::<area>`) exist here,
//! each with the device level it needs. Share links (viewers) can't call any of them, not even
//! reads. Errors are redacted (`ApiError`), and results that could carry secrets are masked
//! before they leave (`AppState::mask_secrets`). `GET /api/invoke` tells the web app what it
//! may call. The desktop app's own phone server serves only the phone app's few (`PHONE_APP`).
//! See docs/WEB-UI.md.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::commands;
use crate::{ApiError, Ctx, Remote, Scope};

/// What a paired device may do with the desktop web app. Chosen when pairing:
/// `kvistcode-server --pair` makes a `phone` device, `--pair --full` a `full` one.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeviceLevel {
    /// What the phone app can do: run and answer agents, nothing that changes how this
    /// machine runs programs.
    #[default]
    Phone,
    /// Everything the desktop app can do, including commands that run programs of the
    /// user's choosing or change secrets.
    Full,
}

use DeviceLevel::Full;
#[cfg(test)]
use DeviceLevel::Phone;

/// One area's served commands and the level each needs (`commands::<area>::SERVED`).
pub(crate) type Served = &'static [(&'static str, DeviceLevel)];

/// What a served command answers: its result as JSON (`null` for none), or the error sent.
pub(crate) type Answer = Result<Value, ApiError>;

/// The call an area's `dispatch` runs: the server, and the level of the device asking (for
/// commands that take some changes only from `full` devices, like settings).
pub(crate) struct Call<'a> {
    pub remote: &'a Arc<Remote>,
    pub level: DeviceLevel,
    /// The device's own token (to tell which paired device is asking; never sent back).
    pub token: &'a str,
}

impl Call<'_> {
    pub fn core(&self) -> kvistcode_core::Core {
        self.remote.core()
    }
}

/// Walks every area of `commands` (one file each). The list is complete: a new command goes
/// into its area's `SERVED` and `dispatch`, never here. `scripts/check_contract.py` checks
/// that every file in `commands/` is listed and that each `SERVED` matches its `dispatch`.
macro_rules! areas {
    ($($area:ident),* $(,)?) => {
        /// Every served command, by area. A command not listed in one is a 404, whatever the
        /// desktop app registers. Kept in sync with `scripts/web_commands/*.tsv`
        /// (`scripts/check_contract.py` compares them).
        const AREAS: &[Served] = &[$(commands::$area::SERVED),*];

        /// The commands that may carry pictures (the large body limit), by area.
        const AREA_UPLOADS: &[&[&str]] = &[$(commands::$area::UPLOADS),*];

        /// Runs a served command in the area that serves it.
        async fn route(call: &Call<'_>, command: &str, args: Value) -> Answer {
            $(
                if commands::$area::SERVED.iter().any(|(name, _)| *name == command) {
                    return commands::$area::dispatch(call, command, args).await;
                }
            )*
            Err(not_served())
        }

        /// What the desktop web app's event stream gets for an event the phone app has no
        /// use for, as sent (secrets masked); `None` when no area claims it.
        pub(crate) fn desktop_event(event: &kvistcode_core::KvistcodeEvent) -> Option<String> {
            None$(.or_else(|| commands::$area::desktop_event(event)))*
        }

        /// How many areas claim `event` for the desktop stream (at most one may).
        #[cfg(test)]
        fn desktop_event_claims(event: &kvistcode_core::KvistcodeEvent) -> usize {
            0 $(+ usize::from(commands::$area::desktop_event(event).is_some()))*
        }
    };
}

areas!(settings, agents, git, github, projects, accounts, automation, streaming, platform, voice,);

/// Every served command and the level it needs.
fn served() -> impl Iterator<Item = &'static (&'static str, DeviceLevel)> {
    AREAS.iter().flat_map(|area| area.iter())
}

/// Whether `command` may carry pictures (the large body limit).
pub(crate) fn takes_uploads(command: &str) -> bool {
    AREA_UPLOADS.iter().any(|area| area.contains(&command))
}

/// A stand-in for the full-only commands Phase 1 adds, so the refusal path is tested now.
#[cfg(test)]
const TEST_ONLY: &[(&str, DeviceLevel)] = &[("test_full_only", Full)];

fn required_level(command: &str) -> Option<DeviceLevel> {
    let found = served().find(|(name, _)| *name == command);
    #[cfg(test)]
    let found = found.or_else(|| TEST_ONLY.iter().find(|(name, _)| *name == command));
    found.map(|(_, level)| *level)
}

pub(crate) fn not_served() -> ApiError {
    ApiError(
        StatusCode::NOT_FOUND,
        "That isn't available in the web app yet.".into(),
    )
}

/// What the desktop app's own phone server serves here: the phone app's actions (pull requests,
/// pushing, renaming, share links, usage-limit and auto-review answers) and the paired devices,
/// all `phone` commands. Everything else is the headless server's (a 404, like `/desktop/`):
/// the desktop app has its own window for it.
const PHONE_APP: &[&str] = &[
    "pr_status",
    "pr_fix_ci_prompt",
    "pr_review_prompt",
    "pr_mark_ready",
    "pr_merge",
    "create_pr",
    "push_agent_branch",
    "push_base_branch",
    "rename_agent",
    "create_share_link",
    "revoke_share_link",
    "cancel_limit_resume",
    "dismiss_auto_review_finding",
    "send_auto_review_findings",
    "remote_status",
    "resend_message",
];

/// Whether this server is the headless one (it serves every command).
fn headless(c: &Ctx) -> bool {
    c.remote.headless.load(std::sync::atomic::Ordering::SeqCst)
}

/// Whether `command` is served here: by the headless server, any served command; by the
/// desktop app, only the phone app's.
fn served_here(headless: bool, command: &str) -> bool {
    headless || PHONE_APP.contains(&command)
}

/// The level a device acts at here. The desktop app serves only `phone` commands, so a device
/// paired with it never acts as `full`, whatever level it was given.
pub(crate) fn level_here(headless: bool, level: DeviceLevel) -> DeviceLevel {
    if headless {
        level
    } else {
        DeviceLevel::Phone
    }
}

/// The paired device behind a request, refusing share links.
fn device(c: &Ctx, peer: &SocketAddr, headers: &HeaderMap) -> Result<DeviceLevel, ApiError> {
    device_and_token(c, peer, headers).map(|(level, _)| level)
}

/// [`device`], and the token it used.
fn device_and_token(
    c: &Ctx,
    peer: &SocketAddr,
    headers: &HeaderMap,
) -> Result<(DeviceLevel, String), ApiError> {
    let (scope, token) = c.remote.authorize(c.epoch, peer.ip(), headers)?;
    if let Scope::Viewer(_) = scope {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "This is a read-only link.".into(),
        ));
    }
    Ok((c.remote.device_level(&token).unwrap_or_default(), token))
}

/// `GET /api/invoke`: this device's level and every served command with the level it needs.
pub(crate) async fn list(
    State(c): State<Ctx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let headless = headless(&c);
    let level = level_here(headless, device(&c, &peer, &headers)?);
    let commands: serde_json::Map<String, Value> = served()
        .filter(|(name, _)| served_here(headless, name))
        .map(|(name, level)| (name.to_string(), json!(level)))
        .collect();
    Ok(Json(json!({ "level": level, "commands": commands })))
}

/// `POST /api/invoke/{command}`.
pub(crate) async fn invoke(
    State(c): State<Ctx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(command): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let headless = headless(&c);
    let (level, token) = device_and_token(&c, &peer, &headers)?;
    let level = level_here(headless, level);
    let required = required_level(&command)
        .filter(|_| served_here(headless, &command))
        .ok_or_else(not_served)?;
    if required == Full && level != Full {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "This needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link.".into(),
        ));
    }
    let args: Value = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "The arguments aren't JSON.".into()))?
    };
    if !args.is_object() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "The arguments must be a JSON object.".into(),
        ));
    }
    #[cfg(test)]
    if command == "test_full_only" {
        return Ok(Json(json!("ran")));
    }
    let call = Call {
        remote: &c.remote,
        level,
        token: &token,
    };
    route(&call, &command, args).await.map(Json)
}

/// Reads a command's arguments (camelCase keys, as Tauri passes them).
pub(crate) fn args<T: DeserializeOwned>(v: Value) -> Result<T, ApiError> {
    serde_json::from_value(v).map_err(|e| {
        // serde may quote the offending value: it could be anything the client sent.
        let msg =
            kvistcode_core::redact::redact_secrets(&format!("Invalid arguments: {e}")).into_owned();
        ApiError(StatusCode::BAD_REQUEST, msg)
    })
}

pub(crate) fn to_json<T: Serialize>(v: T) -> Answer {
    serde_json::to_value(v).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// The answer of a command that returns nothing.
pub(crate) const UNIT: Value = Value::Null;

/// The arguments of the many commands that take only an agent.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentArg {
    pub agent_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_served_command_is_listed_once() {
        let mut names: Vec<&str> = served().map(|(n, _)| *n).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "a command is listed twice");
        for upload in AREA_UPLOADS.iter().flat_map(|area| area.iter()) {
            assert!(
                names.contains(upload),
                "{upload} takes uploads but isn't served"
            );
        }
    }

    #[test]
    fn desktop_only_events_belong_to_one_area() {
        use kvistcode_core::KvistcodeEvent;
        let claimed = [
            KvistcodeEvent::SettingsChanged {
                settings: Box::default(),
                revision: 1,
            },
            KvistcodeEvent::ProvidersChanged { providers: vec![] },
            KvistcodeEvent::ScheduleRemoved {
                schedule_id: "s".into(),
            },
        ];
        for event in &claimed {
            assert_eq!(desktop_event_claims(event), 1, "{event:?}");
            assert!(desktop_event(event).is_some());
        }
        let removed = KvistcodeEvent::AgentRemoved {
            agent_id: "a".into(),
        };
        assert_eq!(
            desktop_event_claims(&removed),
            0,
            "the phone app's events aren't desktop-only"
        );
    }

    #[test]
    fn the_desktop_app_serves_only_phone_commands() {
        for name in PHONE_APP {
            assert_eq!(required_level(name), Some(Phone), "{name}");
            assert!(served_here(false, name));
        }
        assert!(!served_here(false, "get_state"));
        assert!(served_here(true, "get_state"));
        assert_eq!(level_here(false, Full), Phone);
        assert_eq!(level_here(true, Full), Full);
    }

    #[test]
    fn device_levels_read_and_default() {
        assert_eq!(DeviceLevel::default(), Phone);
        assert_eq!(serde_json::to_value(Full).unwrap(), json!("full"));
        assert_eq!(
            serde_json::from_value::<DeviceLevel>(json!("phone")).unwrap(),
            Phone
        );
    }
}

#[cfg(test)]
mod large_saves {
    #[test]
    fn saving_a_large_file_gets_the_large_limit() {
        // The core saves workspace files up to 512 KB and instructions up to 1 MiB.
        assert!(super::takes_uploads("save_workspace_file"));
        assert!(super::takes_uploads("instructions_save"));
    }
}
