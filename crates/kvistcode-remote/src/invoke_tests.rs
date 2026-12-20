//! The desktop web app's routes over real HTTP: `/api/invoke` (allowlist, scopes, device
//! levels, redaction), its event stream and the device level's storage.
//!
//! The harness (`Running`, `send`, `stream`, `read_until`) is shared: each area of
//! `commands` tests its own commands with it in its own `#[cfg(test)] mod tests`, so chunks
//! never edit this file at the same time (see docs/WEB-UI.md).

use super::*;
use kvistcode_core::{EventSink, Settings};
use std::io::BufRead;

struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _: KvistcodeEvent) {}
}

pub(crate) struct Running {
    pub remote: Arc<Remote>,
    pub core: Core,
    pub base: String,
    pub dir: PathBuf,
}

impl Running {
    pub async fn start() -> Running {
        // Settings writes may store secrets: never in the real keychain.
        std::env::set_var("KVISTCODE_SECRETS", "memory");
        let dir = std::env::temp_dir().join(format!("kvistcode-invoke-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let core = Core::open(dir.join("core"), Arc::new(NullSink)).unwrap();
        let remote = Remote::new(
            core.clone(),
            "0.0.0".into(),
            dir.join("data"),
            tokio::runtime::Handle::current(),
        );
        // A free port can be taken by a parallel test between probing and binding; retry.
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
        // `/api/invoke` and the desktop stream are the headless server's (see
        // `the_desktop_app_serves_only_the_phone_api`).
        remote.set_headless(true);
        Running {
            remote,
            core,
            base: format!("http://127.0.0.1:{port}"),
            dir,
        }
    }

    pub fn device(&self, level: DeviceLevel) -> String {
        self.remote
            .add_device_with_level("Laptop", level)
            .map_err(|e| e.1)
            .unwrap()
    }

    pub fn share(&self) -> String {
        let token = new_token();
        self.remote.tokens.lock().shares.push(Share {
            token: String::new(),
            token_hash: hash_token(&token),
            agent_id: "a1".into(),
            created_at: 1,
            expires_at: now_ms() + 60_000,
        });
        token
    }

    pub async fn post(&self, path: &str, token: &str, body: &str) -> (u16, Value) {
        send("POST", format!("{}{path}", self.base), token, body).await
    }

    pub async fn get(&self, path: &str, token: &str) -> (u16, Value) {
        send("GET", format!("{}{path}", self.base), token, "").await
    }

    /// `POST /api/invoke/{command}` with `args` (camelCase keys, as the window sends them).
    pub async fn invoke(&self, command: &str, token: &str, args: Value) -> (u16, Value) {
        self.post(&format!("/api/invoke/{command}"), token, &args.to_string())
            .await
    }

    pub async fn stop(self) {
        self.remote.shutdown().await;
        self.core.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(crate) async fn send(
    method: &'static str,
    url: String,
    token: &str,
    body: &str,
) -> (u16, Value) {
    let auth = format!("Bearer {token}");
    let body = body.to_string();
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(20)))
                .build(),
        );
        let mut res = if method == "GET" {
            agent.get(&url).header("Authorization", &auth).call()
        } else {
            agent
                .post(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(body.as_bytes())
        }
        .unwrap();
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().unwrap_or_default();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn invoke_serves_only_the_allowlist() {
    let s = Running::start().await;
    let token = s.device(DeviceLevel::Phone);

    let (code, body) = s.post("/api/invoke/get_state", &token, "").await;
    assert_eq!(code, 200, "{body}");
    assert!(body["agents"].is_array() && body["settings"].is_object());

    // Anything not in the table is refused, whether it exists in the desktop app or not.
    for command in [
        "set_window_title",
        "terminal_spawn",
        "nope",
        "test_full_only_x",
    ] {
        let (code, body) = s.invoke(command, &token, json!({})).await;
        assert_eq!(code, 404, "{command}: {body}");
        assert!(body["error"].as_str().unwrap().contains("isn't available"));
    }

    // The list says what this device may call.
    let (code, body) = s.get("/api/invoke", &token).await;
    assert_eq!(code, 200);
    assert_eq!(body["level"], "phone");
    assert_eq!(body["commands"]["send_prompt"], "phone");
    assert!(body["commands"].get("set_window_title").is_none());

    // No token, a wrong token: refused before anything runs.
    assert_eq!(s.post("/api/invoke/get_state", "", "").await.0, 401);
    assert_eq!(
        s.post("/api/invoke/get_state", &new_token(), "").await.0,
        401
    );
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn share_links_can_never_invoke() {
    let s = Running::start().await;
    let viewer = s.share();
    for path in ["/api/invoke/get_state", "/api/invoke/mark_read"] {
        let (code, body) = s.post(path, &viewer, r#"{"agentId":"a1"}"#).await;
        assert_eq!(code, 403, "{path}: {body}");
    }
    assert_eq!(s.get("/api/invoke", &viewer).await.0, 403);
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn full_only_commands_refuse_phone_devices() {
    let s = Running::start().await;
    let phone = s.device(DeviceLevel::Phone);
    let full = s.device(DeviceLevel::Full);
    let (code, body) = s.post("/api/invoke/test_full_only", &phone, "{}").await;
    assert_eq!(code, 403, "{body}");
    assert!(body["error"].as_str().unwrap().contains("--pair --full"));
    let (code, body) = s.post("/api/invoke/test_full_only", &full, "{}").await;
    assert_eq!((code, body), (200, json!("ran")));
    assert_eq!(s.get("/api/invoke", &full).await.1["level"], "full");
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invoke_errors_are_redacted() {
    let s = Running::start().await;
    let token = s.device(DeviceLevel::Phone);
    let key = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    // serde quotes the value it couldn't read.
    let (code, body) = s
        .post(
            "/api/invoke/list_items",
            &token,
            &json!({ "agentId": "x", "limit": key }).to_string(),
        )
        .await;
    assert_eq!(code, 400, "{body}");
    assert!(!body.to_string().contains(key), "{body}");

    // Errors from the core quote what they were given.
    let (code, body) = s
        .post(
            "/api/invoke/rename_agent",
            &token,
            &json!({ "agentId": key, "name": "x" }).to_string(),
        )
        .await;
    assert!(code >= 400, "{body}");
    assert!(!body.to_string().contains(key), "{body}");

    // Not JSON, not an object.
    assert_eq!(s.post("/api/invoke/get_state", &token, "{").await.0, 400);
    assert_eq!(s.post("/api/invoke/get_state", &token, "[1]").await.0, 400);
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn get_state_masks_secrets() {
    let s = Running::start().await;
    let token = s.device(DeviceLevel::Phone);
    s.core
        .update_settings(|st| st.ntfy_url = Some("https://ntfy.sh/my-private-topic".into()))
        .unwrap();
    let (code, body) = s.post("/api/invoke/get_state", &token, "").await;
    assert_eq!(code, 200);
    assert!(!body.to_string().contains("my-private-topic"), "{body}");
    assert_eq!(body["settings"]["ntfyUrl"], commands::MASKED);
    s.stop().await;
}

/// Opens an event stream and waits until the server has subscribed it.
pub(crate) async fn stream(
    url: String,
    token: &str,
) -> tokio::sync::mpsc::UnboundedReceiver<String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (ready, connected) = tokio::sync::oneshot::channel();
    let auth = format!("Bearer {token}");
    std::thread::spawn(move || {
        let res = ureq::get(&url)
            .header("Authorization", &auth)
            .call()
            .unwrap();
        let _ = ready.send(());
        let reader = std::io::BufReader::new(res.into_body().into_reader());
        for line in reader.lines().map_while(Result::ok) {
            if let Some(data) = line.strip_prefix("data: ") {
                if tx.send(data.to_string()).is_err() {
                    break;
                }
            }
        }
    });
    connected.await.unwrap();
    rx
}

/// Data lines up to and including the first that contains `until`.
pub(crate) async fn read_until(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    until: &str,
) -> Vec<String> {
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(line) = rx.recv().await {
            let done = line.contains(until);
            seen.push(line);
            if done {
                break;
            }
        }
    })
    .await
    .expect("the event never came");
    seen
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_stream_gets_masked_settings_and_phones_none() {
    let s = Running::start().await;
    let token = s.device(DeviceLevel::Phone);
    let mut desktop = stream(format!("{}/api/events?ui=desktop", s.base), &token).await;
    let mut phone = stream(format!("{}/api/events", s.base), &token).await;
    let settings = Settings {
        ntfy_url: Some("https://ntfy.sh/my-private-topic".into()),
        ..Settings::default()
    };
    s.remote.publish(&KvistcodeEvent::SettingsChanged {
        settings: Box::new(settings),
        revision: 7,
    });
    s.remote.publish(&KvistcodeEvent::AgentRemoved {
        agent_id: "gone".into(),
    });
    let got = read_until(&mut desktop, "settings_changed").await;
    let line = got.last().unwrap();
    assert!(!line.contains("my-private-topic"), "{line}");
    assert!(line.contains(commands::MASKED));
    let got = read_until(&mut phone, "gone").await;
    assert!(
        got.iter().all(|l| !l.contains("settings_changed")),
        "{got:?}"
    );
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_paired_before_levels_load_as_phone_and_full_codes_pair_full() {
    // remote.json as an older version wrote it: no `level`.
    let old = json!({
        "devices": [{
            "id": "d1", "name": "Phone", "tokenHash": hash_token("old-token"),
            "createdAt": 1, "lastSeen": 2
        }]
    });
    let tokens: Tokens = serde_json::from_value(old).unwrap();
    assert_eq!(tokens.devices[0].level, DeviceLevel::Phone);
    let saved = serde_json::to_value(&tokens).unwrap();
    assert_eq!(saved["devices"][0]["level"], "phone");

    let s = Running::start().await;
    s.remote.tokens.lock().devices.extend(tokens.devices);
    assert_eq!(s.remote.device_level("old-token"), Some(DeviceLevel::Phone));

    // A `--pair --full` code yields a full device; a plain one a phone device.
    for (level, want) in [(DeviceLevel::Full, "full"), (DeviceLevel::Phone, "phone")] {
        let (url, _) = s.remote.pairing_link_for(level).unwrap();
        let code = url.rsplit("#pair=").next().unwrap().to_string();
        let (status, body) = send(
            "POST",
            format!("{}/api/pair", s.base),
            "",
            &json!({ "code": code, "deviceName": "Laptop" }).to_string(),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let token = body["token"].as_str().unwrap();
        assert_eq!(s.get("/api/session", token).await.1["level"], want);
    }
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_ui_is_only_for_the_headless_server() {
    let s = Running::start().await;
    s.remote.set_headless(false);
    // The desktop app's own phone server never serves it.
    assert_eq!(
        send("GET", format!("{}/desktop/", s.base), "", "").await.0,
        404
    );
    let artifact = format!("{}/desktop/artifact.html", s.base);
    assert_eq!(send("GET", artifact.clone(), "", "").await.0, 404);
    s.remote.set_headless(true);
    // The previews' frame (no token needed: it holds nothing, and runs sandboxed).
    assert_eq!(send("GET", artifact, "", "").await.0, 200);
    let (code, _) = send("GET", format!("{}/desktop/", s.base), "", "").await;
    assert_eq!(code, if desktop_ui::available() { 200 } else { 404 });
    assert_eq!(
        send("GET", format!("{}/desktop/../Cargo.toml", s.base), "", "")
            .await
            .0,
        404
    );
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_app_serves_only_the_phone_api() {
    let s = Running::start().await;
    s.remote.set_headless(false);
    // Phones paired with the desktop app (and a full device, were there one) keep the phone
    // app's API and its few commands, at the phone level; the rest of the desktop web app's
    // command API and its stream are the headless server's.
    for level in [DeviceLevel::Phone, DeviceLevel::Full] {
        let token = s.device(level);
        let (code, body) = s.get("/api/invoke", &token).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["level"], "phone");
        assert_eq!(body["commands"]["rename_agent"], "phone");
        let (code, session) = s.get("/api/session", &token).await;
        assert_eq!(code, 200, "{session}");
        assert_eq!(session["level"], "phone", "{session}");
        assert!(body["commands"].get("get_state").is_none(), "{body}");
        assert!(body["commands"].get("remote_revoke_device").is_none());
        assert_eq!(s.post("/api/invoke/get_state", &token, "").await.0, 404);
        assert_eq!(s.invoke("mark_read", &token, json!({})).await.0, 404);
        assert_eq!(
            s.invoke("remote_revoke_device", &token, json!({ "id": "x" }))
                .await
                .0,
            404
        );
        // A full device gets no pairing link here: it acts as a phone.
        let (code, body) = s.invoke("remote_status", &token, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert!(body["pairingUrl"].is_null() && body["qrSvg"].is_null());
        assert_eq!(s.get("/api/events?ui=desktop", &token).await.0, 404);
        assert_eq!(s.get("/api/state", &token).await.0, 200);
    }
    // A wrong token is still refused as one.
    assert_eq!(s.get("/api/invoke", &new_token()).await.0, 401);
    s.remote.set_headless(true);
    let token = s.device(DeviceLevel::Phone);
    assert_eq!(s.get("/api/invoke", &token).await.0, 200);
    assert_eq!(s.post("/api/invoke/get_state", &token, "").await.0, 200);
    let full = s.device(DeviceLevel::Full);
    assert_eq!(s.get("/api/session", &full).await.1["level"], "full");
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_gives_owners_the_servers_home_folder() {
    let s = Running::start().await;
    let phone = s.device(DeviceLevel::Phone);
    // The web UI shows paths under the server's home as `~` (the server runs with its own HOME).
    let home = kvistcode_core::providers::home_dir().map(|h| folders::shown(&h));
    let (code, body) = s.get("/api/session", &phone).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["home"].as_str(), home.as_deref());
    assert!(
        body["machine"].as_str().is_some_and(|m| !m.contains('.')),
        "{body}"
    );
    // Read-only share links don't learn it.
    let (code, body) = s.get("/api/session", &s.share()).await;
    assert_eq!(code, 200, "{body}");
    assert!(body["home"].is_null(), "{body}");
    assert!(body["machine"].is_null(), "{body}");
    s.stop().await;
}
