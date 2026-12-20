//! Chunk G over HTTP: who may call what, and what the commands do for a browser.

use std::io::{Read as _, Write as _};

use super::*;
use crate::commands::MASKED;
use crate::invoke::DeviceLevel;
use crate::invoke_tests::{read_until, stream, Running};
use kvistcode_core::KeyValue;

/// Every command of this area that needs full access, with arguments that would otherwise do
/// something.
fn full_only_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("workspace_terminal_open", json!({ "agentId": "a1" })),
        ("terminal_write", json!({ "terminalId": "t", "data": "x" })),
        (
            "terminal_resize",
            json!({ "terminalId": "t", "cols": 80, "rows": 24 }),
        ),
        ("terminal_kill", json!({ "terminalId": "t" })),
        (
            "preview_proxy_start",
            json!({ "agentId": "a1", "target": "http://localhost:5173/" }),
        ),
        ("preview_proxy_stop", json!({ "agentId": "a1" })),
        (
            "save_workspace_file",
            json!({ "agentId": "a1", "path": "x.txt", "content": "y" }),
        ),
        (
            "set_worktree_hooks_trust",
            json!({ "projectPath": "/tmp", "scriptHash": "h" }),
        ),
        (
            "approve_worktree_hooks",
            json!({ "agentId": "a1", "trustAlways": true }),
        ),
        ("retry_worktree_setup", json!({ "agentId": "a1" })),
        (
            "test_custom_agent",
            json!({ "agent": { "id": "c", "command": "true" } }),
        ),
        (
            "test_mcp_server",
            json!({ "server": { "id": "m", "command": "true" } }),
        ),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn phones_get_the_re_pair_message_and_share_links_nothing() {
    let s = Running::start().await;
    let phone = s.device(DeviceLevel::Phone);
    let viewer = s.share();
    for (command, a) in full_only_calls() {
        assert!(
            SERVED.contains(&(command, Full)),
            "{command} must need full access"
        );
        let (code, body) = s.invoke(command, &phone, a.clone()).await;
        assert_eq!(code, 403, "{command}: {body}");
        assert!(
            body["error"].as_str().unwrap().contains("--pair --full"),
            "{command}: {body}"
        );
        let (code, _) = s.invoke(command, &viewer, a).await;
        assert_eq!(code, 403, "{command}");
    }
    for (command, _) in SERVED {
        let (code, _) = s.invoke(command, &viewer, json!({})).await;
        assert_eq!(code, 403, "share links never invoke {command}");
    }
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn port_probes_see_listeners_for_phones() {
    let s = Running::start().await;
    let phone = s.device(DeviceLevel::Phone);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (code, body) = s
        .invoke("probe_ports", &phone, json!({ "ports": [port, 1] }))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, json!([port]));
    let (code, body) = s
        .invoke("probe_loopback", &phone, json!({ "ports": [port, 1] }))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body[0]["port"], port);
    assert_eq!(body[0]["v4"], true);
    assert_eq!(body.as_array().unwrap().len(), 1);
    s.stop().await;
}

#[test]
fn probe_sees_a_listener_and_a_closed_port() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    assert!(port_is_listening(port));
    drop(l);
    // Not the freed port: tests running in parallel may bind it again at once.
    // Port 1 is outside the ephemeral range and nothing listens there.
    assert!(!port_is_listening(1));
}

#[test]
fn families_tell_v4_from_v6_only_listeners() {
    let l4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p4 = l4.local_addr().unwrap().port();
    let f = port_families(p4);
    assert!(f.v4);
    // The v6 side is only checked when ::1 exists here and the port is free on it.
    if let Ok(l6) = std::net::TcpListener::bind("[::1]:0") {
        let p6 = l6.local_addr().unwrap().port();
        let f6 = port_families(p6);
        assert!(f6.v6);
        assert!(!f6.v4 || std::net::TcpListener::bind(("127.0.0.1", p6)).is_err());
    }
}

/// An entry with every field at its saved default.
fn blank<T: serde::de::DeserializeOwned>() -> T {
    serde_json::from_value(json!({})).unwrap()
}

#[test]
fn masked_values_come_back_from_the_saved_entry() {
    let kv = |n: &str, v: &str| KeyValue {
        name: n.into(),
        value: v.into(),
    };
    let mut server = McpServer {
        env: vec![kv("TOKEN", MASKED), kv("NEW", "typed"), kv("GONE", MASKED)],
        ..blank()
    };
    let saved = McpServer {
        env: vec![kv("TOKEN", "secret-value"), kv("NEW", "old")],
        ..blank()
    };
    unmask_mcp_server(&mut server, Some(&saved));
    let given = &server.env;
    assert_eq!(given[0].value, "secret-value");
    assert_eq!(given[1].value, "typed", "a typed value wins");
    assert_eq!(given[2].value, "", "never the mask itself");
}

#[test]
fn a_renamed_variable_keeps_its_value_when_testing() {
    let kv = |n: &str, v: &str| KeyValue {
        name: n.into(),
        value: v.into(),
    };
    let mut agent = CustomAgent {
        env: vec![kv("API_KEY", MASKED), kv("MODE", MASKED)],
        ..blank()
    };
    let saved = CustomAgent {
        env: vec![kv("OLD_KEY", "secret-value"), kv("MODE", "dev")],
        ..blank()
    };
    unmask_custom_agent(&mut agent, Some(&saved));
    assert_eq!(agent.env[0].value, "secret-value");
    assert_eq!(agent.env[1].value, "dev");
    let mut server = McpServer {
        headers: vec![kv("X-Renamed", MASKED)],
        ..blank()
    };
    let saved = McpServer {
        headers: vec![kv("X-Old", "header-secret")],
        ..blank()
    };
    unmask_mcp_server(&mut server, Some(&saved));
    assert_eq!(server.headers[0].value, "header-secret");
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_output_reaches_desktop_streams_only() {
    let s = Running::start().await;
    let token = s.device(DeviceLevel::Full);
    let mut desktop = stream(format!("{}/api/events?ui=desktop", s.base), &token).await;
    let mut phone = stream(format!("{}/api/events", s.base), &token).await;
    s.remote.publish(&KvistcodeEvent::TerminalOutput {
        terminal_id: "t1".into(),
        data: "hello from the shell".into(),
    });
    s.remote.publish(&KvistcodeEvent::TerminalExit {
        terminal_id: "t1".into(),
        code: Some(0),
    });
    s.remote.publish(&KvistcodeEvent::AgentRemoved {
        agent_id: "marker".into(),
    });
    let got = read_until(&mut desktop, "terminal_exit").await;
    assert!(
        got.iter().any(|l| l.contains("hello from the shell")),
        "{got:?}"
    );
    let got = read_until(&mut phone, "marker").await;
    assert!(got.iter().all(|l| !l.contains("terminal_")), "{got:?}");
    s.stop().await;
}

/// An agent working in `project` (a mock Grok agent; it only needs to exist).
#[cfg(unix)]
async fn agent_in(core: &Core, project: &std::path::Path) -> Agent {
    let mock = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kvistcode-core/tests/mock_acp.py"
    );
    std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
    let account = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == kvistcode_core::Provider::Grok)
        .unwrap();
    core.create_agent(kvistcode_core::CreateAgentRequest {
        provider: kvistcode_core::Provider::Grok,
        account_id: account.id,
        project_path: project.to_string_lossy().into_owned(),
        prompt: String::new(),
        title: None,
        worktree: false,
        model: None,
        group_id: None,
        custom_agent_id: None,
        permission_mode: None,
        attachments: vec![],
        config_choices: Default::default(),
        base_ref: None,
    })
    .await
    .unwrap()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminals_files_and_scripts_work_in_the_agents_folder() {
    let s = Running::start().await;
    let full = s.device(DeviceLevel::Full);
    let phone = s.device(DeviceLevel::Phone);
    let project = s.dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("package.json"),
        r#"{"scripts":{"hello":"echo hi"}}"#,
    )
    .unwrap();
    let agent = agent_in(&s.core, &project).await;

    // Scripts: phones may list them.
    let (code, body) = s
        .invoke("workspace_scripts", &phone, json!({ "agentId": agent.id }))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body[0]["id"], "npm:hello", "{body}");

    // A shell: open, type, resize, end.
    let (code, id) = s
        .invoke(
            "workspace_terminal_open",
            &full,
            json!({ "agentId": agent.id, "scriptId": null }),
        )
        .await;
    assert_eq!(code, 200, "{id}");
    let id = id.as_str().unwrap().to_string();
    let (code, body) = s
        .invoke(
            "terminal_write",
            &full,
            json!({ "terminalId": id, "data": "echo typed\n" }),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    let (code, _) = s
        .invoke(
            "terminal_resize",
            &full,
            json!({ "terminalId": id, "cols": 120, "rows": 40 }),
        )
        .await;
    assert_eq!(code, 200);
    let (code, _) = s
        .invoke("terminal_kill", &full, json!({ "terminalId": id }))
        .await;
    assert_eq!(code, 200);
    let gone = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (code, _) = s
                .invoke(
                    "terminal_write",
                    &full,
                    json!({ "terminalId": id, "data": "x" }),
                )
                .await;
            if code == 404 || code >= 500 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(gone.is_ok(), "the terminal never ended");

    // Saving a file (the editor saves files that exist): inside the folder only.
    std::fs::write(project.join("notes.txt"), "draft").unwrap();
    let (code, body) = s
        .invoke(
            "save_workspace_file",
            &full,
            json!({ "agentId": agent.id, "path": "notes.txt", "content": "saved", "expectedStamp": null }),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["saved"], true);
    assert_eq!(
        std::fs::read_to_string(project.join("notes.txt")).unwrap(),
        "saved"
    );
    let (code, _) = s
        .invoke(
            "save_workspace_file",
            &full,
            json!({ "agentId": agent.id, "path": "../outside.txt", "content": "no" }),
        )
        .await;
    assert!(code >= 400);
    assert!(!s.dir.join("outside.txt").exists());

    // Worktree hooks: phones may read them.
    let (code, body) = s
        .invoke(
            "get_worktree_hooks",
            &phone,
            json!({ "projectPath": project.to_string_lossy() }),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["needsTrust"], false);
    s.stop().await;
}

/// A tiny HTTP server on loopback: answers every request with `respond(request head)`.
fn upstream(respond: fn(&str) -> String) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut conn) = conn else { return };
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let reply = respond(&String::from_utf8_lossy(&head));
                let _ = conn.write_all(reply.as_bytes());
            });
        }
    });
    port
}

fn http_reply(content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: http://evil.example\r\nAccess-Control-Allow-Credentials: true\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A GET without the device token, following no redirects: status, headers, body.
async fn plain_get(url: String, referer: Option<String>) -> (u16, Vec<(String, String)>, String) {
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(10)))
                .build(),
        );
        let mut req = agent.get(&url);
        if let Some(r) = referer {
            req = req.header("Referer", &r);
        }
        let mut res = req.call().unwrap();
        let headers = res
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let body = res.body_mut().read_to_string().unwrap_or_default();
        (res.status().as_u16(), headers, body)
    })
    .await
    .unwrap()
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_are_served_under_their_own_secret_address() {
    let s = Running::start().await;
    let full = s.device(DeviceLevel::Full);
    let port = upstream(|head| {
        if head.starts_with("GET /api/state") {
            http_reply("application/json", r#"{"from":"dev server"}"#)
        } else {
            http_reply(
                "text/html",
                "<!doctype html><html><head><title>dev</title></head><body>hi</body></html>",
            )
        }
    });
    // Only this machine's dev servers.
    let (code, _) = s
        .invoke(
            "preview_proxy_start",
            &full,
            json!({ "agentId": "a1", "target": "http://example.com:3000/" }),
        )
        .await;
    assert!(code >= 400);

    let (code, info) = s
        .invoke(
            "preview_proxy_start",
            &full,
            json!({ "agentId": "a1", "target": format!("http://127.0.0.1:{port}/") }),
        )
        .await;
    assert_eq!(code, 200, "{info}");
    let url = info["url"].as_str().unwrap().to_string();
    let token = info["token"].as_str().unwrap().to_string();
    assert!(url.starts_with("/preview/") && url.ends_with('/'), "{url}");
    let prefix = url.trim_end_matches('/').to_string();
    assert!(
        prefix.len() > "/preview/".len() + 40,
        "a long secret: {prefix}"
    );

    // The same dev server again: the same address (the page keeps its state).
    let (_, again) = s
        .invoke(
            "preview_proxy_start",
            &full,
            json!({ "agentId": "a1", "target": format!("http://127.0.0.1:{port}/") }),
        )
        .await;
    assert_eq!(again["url"], info["url"]);

    // The page, without the device token, sandboxed, with the agent script from the preview.
    let (code, headers, body) = plain_get(format!("{}{url}", s.base), None).await;
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains(r#"<head><script type="importmap">"#)
            && body.contains(&format!(
                "<script src=\"{prefix}/__kvistcode/preview-agent.js\"></script><title>"
            )),
        "{body}"
    );
    let csp = header(&headers, "content-security-policy").join(";");
    assert!(csp.contains("sandbox allow-scripts"), "{csp}");
    assert!(!csp.contains("allow-same-origin"), "{csp}");
    // A navigation has no `Origin`: only the page's own requests ("null") may read the preview.
    assert!(header(&headers, "access-control-allow-origin").is_empty());
    assert!(header(&headers, "access-control-allow-credentials").is_empty());
    assert_eq!(header(&headers, "referrer-policy"), ["no-referrer"]);

    // Its agent script carries this session's key.
    let (code, _, js) = plain_get(
        format!("{}{prefix}/__kvistcode/preview-agent.js", s.base),
        None,
    )
    .await;
    assert_eq!(code, 200);
    assert!(js.contains(&token));

    // Without the trailing slash: sent to it.
    let (code, headers, _) = plain_get(format!("{}{prefix}", s.base), None).await;
    assert_eq!(code, 307);
    assert_eq!(header(&headers, "location"), [format!("{prefix}/")]);

    // The dev server's own paths under the preview's address; the server's routes, even with
    // a preview's address as the Referer, stay the server's (and need a token).
    let (code, _, body) = plain_get(format!("{}{prefix}/api/state", s.base), None).await;
    assert_eq!(code, 200);
    assert!(body.contains("dev server"), "{body}");
    let (code, _, _) = plain_get(
        format!("{}/api/state", s.base),
        Some(format!("{}{prefix}/", s.base)),
    )
    .await;
    assert_eq!(code, 401);
    let (code, _, body) = plain_get(format!("{}/preview/nosuchpreview/", s.base), None).await;
    assert_eq!(code, 404);
    assert!(body.contains("This preview has ended"), "{body}");

    // A stale pane's cleanup (another token) leaves it alone; closing it ends the address.
    let (code, _) = s
        .invoke(
            "preview_proxy_stop",
            &full,
            json!({ "agentId": "a1", "token": "old-pane" }),
        )
        .await;
    assert_eq!(code, 200);
    assert_eq!(plain_get(format!("{}{url}", s.base), None).await.0, 200);
    let (code, _) = s
        .invoke(
            "preview_proxy_stop",
            &full,
            json!({ "agentId": "a1", "token": token }),
        )
        .await;
    assert_eq!(code, 200);
    assert_eq!(plain_get(format!("{}{url}", s.base), None).await.0, 404);
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_stream_progress_on_a_channel() {
    let s = Running::start().await;
    let phone = s.device(DeviceLevel::Phone);
    let port = upstream(|head| {
        assert!(head.starts_with("POST /api/pull"), "{head}");
        let body = concat!(
            "{\"status\":\"pulling manifest\"}\n",
            "{\"status\":\"downloading\",\"total\":100,\"completed\":50}\n",
            "{\"status\":\"success\"}\n"
        );
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    });
    let mut desktop = stream(format!("{}/api/events?ui=desktop", s.base), &phone).await;
    let (code, body) = s
        .invoke(
            "pull_local_model",
            &phone,
            json!({
                "baseUrl": format!("http://127.0.0.1:{port}"),
                "model": "tiny:1b",
                "pullId": "p1",
                "onProgress": "ch-7",
            }),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    let got = read_until(&mut desktop, "success").await;
    let msgs: Vec<Value> = got
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|v: &Value| v["type"] == "channel")
        .collect();
    assert!(msgs.iter().all(|m| m["id"] == "ch-7"), "{msgs:?}");
    assert_eq!(
        msgs.first().unwrap()["message"]["status"],
        "pulling manifest"
    );
    assert_eq!(msgs.last().unwrap()["message"]["done"], true);

    // Phones only download into this machine or a local account's server.
    let (code, body) = s
        .invoke(
            "pull_local_model",
            &phone,
            json!({
                "baseUrl": "http://192.168.77.77:11434",
                "model": "tiny:1b",
                "pullId": "p2",
                "onProgress": "ch-8",
            }),
        )
        .await;
    assert!(code >= 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("--pair --full"));
    let (code, _) = s
        .invoke("cancel_local_pull", &phone, json!({ "pullId": "p2" }))
        .await;
    assert_eq!(code, 200);
    s.stop().await;
}

/// Whether the event stream ends (within 10 s).
async fn ends(rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while rx.recv().await.is_some() {}
    })
    .await
    .is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_output_and_install_logs_reach_full_devices_only() {
    let s = Running::start().await;
    let full = s.device(DeviceLevel::Full);
    let phone = s.device(DeviceLevel::Phone);
    let mut full_desktop = stream(format!("{}/api/events?ui=desktop", s.base), &full).await;
    let mut phone_desktop = stream(format!("{}/api/events?ui=desktop", s.base), &phone).await;
    let mut phone_app = stream(format!("{}/api/events", s.base), &phone).await;
    s.remote.publish(&KvistcodeEvent::TerminalOutput {
        terminal_id: "t9".into(),
        data: "OPENAI_API_KEY=sk-live-from-the-shell".into(),
    });
    // How an install's log goes out (`accounts::tasks::publish`).
    s.remote
        .publish_full(r#"{"type":"terminal_output","terminalId":"task-9","data":"x"}"#.into());
    s.remote.publish(&KvistcodeEvent::TerminalExit {
        terminal_id: "t9".into(),
        code: Some(0),
    });
    s.remote.publish(&KvistcodeEvent::AgentRemoved {
        agent_id: "marker".into(),
    });
    let got = read_until(&mut full_desktop, "terminal_exit")
        .await
        .join("\n");
    assert!(got.contains("sk-live-from-the-shell"), "{got}");
    assert!(got.contains("task-9"), "{got}");
    for rx in [&mut phone_desktop, &mut phone_app] {
        let got = read_until(rx, "marker").await;
        assert!(got.iter().all(|l| !l.contains("terminal_")), "{got:?}");
    }

    // Unpairing a device ends its desktop stream; another device's stays.
    let id = s
        .remote
        .status()
        .devices
        .iter()
        .find(|d| d.level == DeviceLevel::Phone)
        .unwrap()
        .id
        .clone();
    s.remote.revoke_device(&id);
    assert!(
        ends(&mut phone_desktop).await,
        "a revoked device's stream ends"
    );
    s.remote.publish(&KvistcodeEvent::AgentRemoved {
        agent_id: "still-here".into(),
    });
    read_until(&mut full_desktop, "still-here").await;
    s.remote.unpair_all();
    assert!(ends(&mut full_desktop).await, "unpairing ends every stream");
    s.stop().await;
}

/// Starts `agent`'s preview of `target` as `token`'s device: its full address.
async fn preview(s: &Running, token: &str, agent: &str, target: &str) -> String {
    let (code, info) = s
        .invoke(
            "preview_proxy_start",
            token,
            json!({ "agentId": agent, "target": target }),
        )
        .await;
    assert_eq!(code, 200, "{info}");
    format!("{}{}", s.base, info["url"].as_str().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_end_with_their_devices_pairing_and_the_server() {
    let s = Running::start().await;
    let port = upstream(|_| http_reply("text/html", "<html><head></head><body>dev</body></html>"));
    let target = format!("http://127.0.0.1:{port}/");
    let (a, b) = (s.device(DeviceLevel::Full), s.device(DeviceLevel::Full));
    let first = preview(&s, &a, "revoke-1", &target).await;
    let second = preview(&s, &b, "revoke-2", &target).await;
    // The same preview opened by another device: both know its address.
    assert_eq!(preview(&s, &b, "revoke-1", &target).await, first);
    assert_eq!(plain_get(first.clone(), None).await.0, 200);

    let id = |s: &Running, n: usize| s.remote.status().devices[n].id.clone();
    s.remote.revoke_device(&id(&s, 0));
    assert_eq!(plain_get(first, None).await.0, 404, "the revoked device's");
    assert_eq!(plain_get(second.clone(), None).await.0, 200, "another's");
    let third = preview(&s, &b, "revoke-3", &target).await;
    s.remote.unpair_all();
    assert_eq!(plain_get(second, None).await.0, 404);
    assert_eq!(plain_get(third, None).await.0, 404);

    // Turning remote access off ends them too (the address isn't back when it's on again).
    let c = s.device(DeviceLevel::Full);
    let fourth = preview(&s, &c, "revoke-4", &target).await;
    let settings = |enabled| crate::RemoteSettings {
        enabled,
        lan: false,
        port: s.base.rsplit(':').next().unwrap().parse().unwrap(),
        ..Default::default()
    };
    s.remote.apply(&settings(false)).await;
    s.remote.apply(&settings(true)).await;
    assert!(s.remote.status().running, "{:?}", s.remote.status().error);
    assert_eq!(plain_get(fourth, None).await.0, 404);
    s.stop().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminals_end_with_their_devices_pairing() {
    let s = Running::start().await;
    let (a, b) = (s.device(DeviceLevel::Full), s.device(DeviceLevel::Full));
    let project = s.dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let agent = agent_in(&s.core, &project).await;
    let open = |token: String| {
        let s = &s;
        let agent_id = agent.id.clone();
        async move {
            let (code, id) = s
                .invoke(
                    "workspace_terminal_open",
                    &token,
                    json!({ "agentId": agent_id, "scriptId": null }),
                )
                .await;
            assert_eq!(code, 200, "{id}");
            id.as_str().unwrap().to_string()
        }
    };
    let ended = |id: String| async move {
        tokio::time::timeout(Duration::from_secs(10), async {
            while terminals().is_open(&id) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .is_ok()
    };
    let mine = open(a.clone()).await;
    let theirs = open(b.clone()).await;
    let device = |n: usize| s.remote.status().devices[n].id.clone();
    s.remote.revoke_device(&device(0));
    assert!(ended(mine).await, "the revoked device's shell ends");
    assert!(
        terminals().is_open(&theirs),
        "another device's shell keeps running"
    );
    s.remote.unpair_all();
    assert!(ended(theirs).await, "unpairing ends every browser shell");
    s.stop().await;
}

/// A shell open in an agent's worktree keeps its build output while it runs a command (a dev
/// server, a build). Waiting at its prompt it keeps nothing: the shell the app opens by
/// itself for every agent you look at doesn't stop clean-ups.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_open_terminal_keeps_the_worktrees_build_output() {
    async fn busy(core: &Core, agent_id: &str) -> bool {
        let report = core.storage_report().await.unwrap();
        report
            .agents
            .iter()
            .any(|a| a.agent_id == agent_id && a.busy)
    }
    async fn settles(core: &Core, agent_id: &str, want: bool) -> bool {
        tokio::time::timeout(Duration::from_secs(15), async {
            while busy(core, agent_id).await != want {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .is_ok()
    }
    let s = Running::start().await;
    let full = s.device(DeviceLevel::Full);
    let project = s.dir.join("wt-project");
    std::fs::create_dir_all(&project).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&project)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(project.join(".gitignore"), "node_modules/\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let mock = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kvistcode-core/tests/mock_acp.py"
    );
    std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
    let account = s
        .core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == kvistcode_core::Provider::Grok)
        .unwrap();
    let agent = s
        .core
        .create_agent(kvistcode_core::CreateAgentRequest {
            provider: kvistcode_core::Provider::Grok,
            account_id: account.id,
            project_path: project.to_string_lossy().into_owned(),
            prompt: String::new(),
            title: None,
            worktree: true,
            model: None,
            group_id: None,
            custom_agent_id: None,
            permission_mode: None,
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();
    assert!(agent.worktree);
    let idle = tokio::time::timeout(Duration::from_secs(15), async {
        while !s.core.agent(&agent.id).is_ok_and(|a| {
            a.worktree_setup.is_none() && a.status == kvistcode_core::AgentStatus::Idle
        }) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(idle.is_ok(), "the agent never settled");
    let wt = std::path::PathBuf::from(&agent.cwd);
    std::fs::create_dir_all(wt.join("node_modules/dep")).unwrap();
    std::fs::write(wt.join("node_modules/dep/index.js"), "x").unwrap();

    let (code, id) = s
        .invoke(
            "workspace_terminal_open",
            &full,
            json!({ "agentId": agent.id, "scriptId": null }),
        )
        .await;
    assert_eq!(code, 200, "{id}");
    let id = id.as_str().unwrap().to_string();
    assert!(
        settles(&s.core, &agent.id, false).await,
        "a shell at its prompt keeps the worktree busy"
    );

    // A command running in it (a dev server) keeps the build output.
    terminals().write(&id, "sleep 60\r").unwrap();
    assert!(
        settles(&s.core, &agent.id, true).await,
        "the running command wasn't seen"
    );
    let r = s.core.clean_build_files(None).await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(wt.join("node_modules/dep/index.js").exists());

    // Stopped (Ctrl-C), back at the prompt: it can go, though the shell is still open.
    terminals().write(&id, "\u{3}").unwrap();
    assert!(
        settles(&s.core, &agent.id, false).await,
        "still busy after the command ended"
    );
    let r = s.core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(!wt.join("node_modules").exists());
    assert!(terminals().is_open(&id));

    let (code, _) = s
        .invoke("terminal_kill", &full, json!({ "terminalId": id }))
        .await;
    assert_eq!(code, 200);
    s.core.delete_agent(&agent.id, true, true).await.unwrap();
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_never_takes_kvistcode_itself_for_a_dev_server() {
    // With Tailscale (or LAN access off) the server listens on 127.0.0.1, where dev servers are.
    let s = Running::start().await;
    let own: u16 = s.base.rsplit(':').next().unwrap().parse().unwrap();
    let full = s.device(DeviceLevel::Full);
    let (code, body) = s
        .invoke("probe_ports", &full, json!({ "ports": [own] }))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, json!([]));
    let (_, body) = s
        .invoke("probe_loopback", &full, json!({ "ports": [own] }))
        .await;
    assert_eq!(body, json!([]));
    let (code, body) = s
        .invoke(
            "preview_proxy_start",
            &full,
            json!({ "agentId": "a1", "target": format!("http://localhost:{own}/") }),
        )
        .await;
    assert!(code >= 400, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("Kvistcode itself"),
        "{body}"
    );
    s.stop().await;
    assert!(!preview_proxy::is_own_port(own), "released when it stops");
}

/// "Open in terminal" runs the CLI as the agent's account: its profile folder reaches the
/// program in the terminal, and the user's own exported provider settings don't.
#[cfg(unix)]
#[test]
fn open_in_terminal_runs_the_cli_as_the_agents_account() {
    struct Output(Mutex<String>);
    impl kvistcode_core::EventSink for Output {
        fn emit(&self, e: KvistcodeEvent) {
            if let KvistcodeEvent::TerminalOutput { data, .. } = e {
                self.0.lock().push_str(&data);
            }
        }
    }
    std::env::set_var("KVISTCODE_SECRETS", "memory");
    let dir = std::env::temp_dir().join(format!("kvistcode-resume-{}", uuid::Uuid::new_v4()));
    let output = Arc::new(Output(Mutex::new(String::new())));
    let core = Core::open(dir.join("core"), output.clone()).unwrap();
    let profile = dir.join("profile");
    let account: Account = serde_json::from_value(json!({
        "id": "work", "provider": "claude", "name": "Work", "color": "#888888",
        "authKind": "oauth", "isSystem": false,
        "configDir": profile.to_string_lossy(), "createdAt": 0, "status": null
    }))
    .unwrap();
    let mut agent: Agent = serde_json::from_value(json!({
        "id": "a1", "title": "Fix", "provider": "claude", "accountId": "work",
        "projectPath": dir.to_string_lossy(), "cwd": dir.to_string_lossy(),
        "worktree": false, "status": "idle", "running": false,
        "branch": null, "baseBranch": null, "baseCommit": null,
        "sessionId": "abc-123", "groupId": null, "createdAt": 0,
        "updatedAt": 0, "lastActivityAt": 0, "costUsd": 0.0,
        "tokensUsed": 0, "contextUsed": null, "contextSize": null,
        "unread": false, "archived": false, "lastMessage": null,
        "pendingPermissions": 0
    }))
    .unwrap();

    let spec = resume_spec(&agent, &account, dir.clone()).unwrap();
    assert_eq!(spec.args.last().unwrap(), "claude --resume abc-123");
    let want = (
        "CLAUDE_CONFIG_DIR".to_string(),
        profile.to_string_lossy().into_owned(),
    );
    assert!(spec.env.contains(&want), "{:?}", spec.env);
    assert!(spec
        .env_remove
        .iter()
        .any(|k| k == "CLAUDE_CODE_USE_BEDROCK"));

    // The same environment, with a stand-in for the CLI that prints what it got.
    std::env::set_var("CLAUDE_CODE_USE_BEDROCK", "1");
    let probe = SpawnSpec {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "printf 'profile=%s bedrock=%s;' \"$CLAUDE_CONFIG_DIR\" \"${CLAUDE_CODE_USE_BEDROCK:-none}\""
                .into(),
        ],
        ..spec
    };
    let (tx, rx) = std::sync::mpsc::channel();
    Terminals::default()
        .spawn(core, probe, move |_| {
            let _ = tx.send(());
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(10))
        .expect("the terminal ended");
    std::env::remove_var("CLAUDE_CODE_USE_BEDROCK");
    let got = output.0.lock().clone();
    assert!(
        got.contains(&format!("profile={} bedrock=none;", profile.display())),
        "{got:?}"
    );

    // Not while a turn runs, and not for a provider without such a command.
    agent.status = kvistcode_core::AgentStatus::Working;
    assert!(resume_spec(&agent, &account, dir.clone()).is_err());
    agent.status = kvistcode_core::AgentStatus::Idle;
    agent.provider = kvistcode_core::Provider::Grok;
    assert!(resume_spec(&agent, &account, dir.clone()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
