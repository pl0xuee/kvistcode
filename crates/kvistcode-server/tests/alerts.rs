//! The built `kvistcode-server` sends background alerts: a mock agent asks for an approval and
//! a webhook target and the phone push URL, both on a receiver on 127.0.0.1, get it. Scratch
//! HOME and data folder, in-memory secrets, no session bus, `--no-tool-updates`; nothing
//! leaves this computer.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kvistcode-server-alerts-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn server_command(scratch: &Scratch) -> Command {
    let home = scratch.0.join("home");
    let mock = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kvistcode-core/tests/mock_acp.py"
    );
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kvistcode-server"));
    cmd.env_remove("BROWSER")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("KVISTCODE_SECRETS", "memory")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .env("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"))
        .arg("--no-tool-updates")
        .arg("--data-dir")
        .arg(scratch.0.join("data"));
    cmd
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build(),
    )
}

fn post(base: &str, path: &str, token: Option<&str>, body: &Value) -> (u16, Value) {
    let agent = http();
    let mut req = agent
        .post(&format!("{base}{path}"))
        .header("Content-Type", "application/json");
    if let Some(t) = token {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    let mut res = req.send(&serde_json::to_vec(body).unwrap()[..]).unwrap();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    (
        res.status().as_u16(),
        serde_json::from_str(&text).unwrap_or(Value::Null),
    )
}

/// A receiver on 127.0.0.1 (random port): answers 200 and hands over each request's path
/// and body.
fn receiver() -> (String, mpsc::Receiver<(String, String)>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(120);
        while Instant::now() < until {
            let Ok((mut conn, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(10));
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
            let _ = conn
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let path = head
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let body = String::from_utf8_lossy(&buf[header_end..]).into_owned();
            if tx.send((path, body)).is_err() {
                return;
            }
        }
    });
    (base, rx)
}

#[test]
fn the_server_sends_webhooks_and_phone_pushes_when_an_agent_needs_you() {
    let scratch = Scratch::new();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = server_command(&scratch)
        .arg("--port")
        .arg(port.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting kvistcode-server");
    let stdout = child.stdout.take().unwrap();
    let server = Server(child);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("Press Ctrl+C") {
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60))
        .expect("the server never finished starting");
    let base = format!("http://127.0.0.1:{port}");

    // A full browser (settings with secrets in them).
    let out = server_command(&scratch)
        .arg("--pair")
        .arg("--full")
        .output()
        .expect("running --pair --full");
    let text = String::from_utf8_lossy(&out.stdout);
    let link = text
        .lines()
        .find(|l| l.contains("#pair="))
        .expect("a pairing link");
    let code = link.trim().rsplit("#pair=").next().unwrap();
    let (status, body) = post(
        &base,
        "/api/pair",
        None,
        &json!({ "code": code, "deviceName": "Test browser" }),
    );
    assert_eq!(status, 200, "{body}");
    let token = body["token"].as_str().unwrap().to_string();

    let (hooks, got) = receiver();
    let (status, state) = post(&base, "/api/invoke/get_state", Some(&token), &json!({}));
    assert_eq!(status, 200, "{state}");
    let mut settings = state["settings"].clone();
    settings["notifications"]["enabled"] = json!(true);
    settings["ntfyUrl"] = json!(format!("{hooks}/private-topic"));
    settings["alertTargets"] = json!([{
        "id": "t1", "name": "Hook", "kind": "webhook", "url": format!("{hooks}/hook"),
        "enabled": true,
    }]);
    let (status, body) = post(
        &base,
        "/api/invoke/update_settings",
        Some(&token),
        &json!({ "settings": settings, "baseRev": state["settingsRevision"] }),
    );
    assert_eq!(status, 200, "{body}");

    let account = state["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["provider"] == "grok")
        .expect("a Grok account")["id"]
        .clone();
    let (status, body) = post(
        &base,
        "/api/invoke/create_agent",
        Some(&token),
        &json!({ "req": {
            "provider": "grok", "accountId": account,
            "projectPath": scratch.0.join("project"), "prompt": "hello",
            "title": "Alert test", "worktree": false, "model": null, "groupId": null,
        }}),
    );
    assert_eq!(status, 200, "{body}");

    // The mock asks to run `ls` (or, if allowed by itself, finishes): either way an alert.
    let mut hook = None;
    let mut push = None;
    let until = Instant::now() + Duration::from_secs(60);
    while hook.is_none() || push.is_none() {
        let left = until
            .checked_duration_since(Instant::now())
            .expect("no webhook and phone push from the server");
        let Ok((path, body)) = got.recv_timeout(left) else {
            continue;
        };
        match path.as_str() {
            "/hook" => hook = hook.or(Some(body)),
            "/private-topic" => push = push.or(Some(body)),
            _ => {}
        }
    }
    let sent: Value = serde_json::from_str(&hook.unwrap()).unwrap();
    assert!(
        sent["event"] == "needs_you" || sent["event"] == "finished",
        "{sent}"
    );
    assert_eq!(sent["project"], "project", "{sent}");
    let push = push.unwrap();
    assert!(push == "Needs you" || push == "Finished", "{push}");

    // A clean stop with the alert engine running.
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(server.0.id().to_string())
        .status();
    let mut server = server;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the server did not stop on SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}");
}
