//! Codex MCP tool approvals delivered as `mcpServer/elicitation/request` with
//! `_meta.codex_approval_kind = "mcp_tool_call"` and an empty `requestedSchema.properties`.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::*;
use tokio::sync::mpsc;

mod common;

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

fn write_mock(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

const MOCK_CODEX_MCP_APPROVAL: &str = r#"#!/usr/bin/env python3
import json, sys

def send(m):
    sys.stdout.write(json.dumps(m) + "\n")
    sys.stdout.flush()

def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    return json.loads(line)

def ask(rid, method, params):
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    while True:
        r = read()
        if r.get("id") == rid and "method" not in r:
            return r.get("result", r.get("error"))
        if r.get("method") == "turn/interrupt":
            send({"jsonrpc": "2.0", "id": r["id"], "result": {}})

def note(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})

policy = None
while True:
    msg = read()
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "thread/start":
        policy = msg["params"].get("approvalPolicy")
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "thread": {"id": "th1"},
            "model": "gpt-5-codex",
            "approvalPolicy": policy,
        }})
    elif method == "model/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"data": []}})
    elif method == "turn/start":
        text_in = msg["params"]["input"][0]["text"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "t1"}}})
        note("turn/started", {"threadId": "th1", "turn": {"id": "t1"}})
        if text_in == "cancel-test":
            res = ask(600, "mcpServer/elicitation/request", {
                "threadId": "th1",
                "turnId": "t1",
                "serverName": "pinwright",
                "mode": "form",
                "message": "Allow the pinwright MCP server to run tool \"scene.delete\"?",
                "requestedSchema": {"type": "object", "properties": {}},
                "_meta": {
                    "codex_approval_kind": "mcp_tool_call",
                    "tool_name": "scene.delete",
                    "tool_params": {"actor": "Cube_1"},
                    "persist": ["session", "always"],
                },
            })
            note("item/completed", {"threadId": "th1", "item": {
                "id": "m-cancel",
                "type": "agentMessage",
                "text": json.dumps({"cancel_res": res}, sort_keys=True),
            }})
            note("turn/completed", {"threadId": "th1", "turn": {"id": "t1", "status": "interrupted"}})
            continue

        answers = {}
        # 1. Codex 0.172 style with empty params & both persist scopes -> allow once
        answers["once"] = ask(601, "mcpServer/elicitation/request", {
            "threadId": "th1",
            "turnId": "t1",
            "serverName": "pinwright",
            "mode": "form",
            "message": "Allow the pinwright MCP server to run tool \"system.identity\"?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": "system.identity",
                "tool_params": {},
                "persist": ["session", "always"],
            },
        })
        # 2. With arguments & session persist -> allow for session
        answers["session"] = ask(602, "mcpServer/elicitation/request", {
            "threadId": "th1",
            "turnId": "t1",
            "serverName": "pinwright",
            "mode": "form",
            "message": "Allow the pinwright MCP server to run tool \"level.open\"?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": "level.open",
                "tool_params": {"map": "/Game/Main"},
                "persist": "session",
            },
        })
        # 3. With always persist -> always allow
        answers["always"] = ask(603, "mcpServer/elicitation/request", {
            "threadId": "th1",
            "turnId": "t1",
            "serverName": "pinwright",
            "mode": "form",
            "message": "Allow the pinwright MCP server to run tool \"asset.list\"?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": "asset.list",
                "persist": "always",
            },
        })
        # 4. Codex 0.166 style (no tool_name, no persist) -> decline
        answers["decline"] = ask(604, "mcpServer/elicitation/request", {
            "threadId": "th1",
            "turnId": "t1",
            "serverName": "pinwright",
            "mode": "form",
            "message": "Allow the pinwright MCP server to run tool \"actor.destroy\"?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_params": {"id": 7},
            },
        })
        # 5. Ordinary URL elicitation without codex_approval_kind -> still declined with notice
        answers["url"] = ask(605, "mcpServer/elicitation/request", {
            "threadId": "th1",
            "turnId": "t1",
            "serverName": "oauth-srv",
            "mode": "url",
            "message": "Sign in",
            "url": "https://example.test/auth",
            "elicitationId": "e1",
        })
        note("item/completed", {"threadId": "th1", "item": {
            "id": "m1",
            "type": "agentMessage",
            "text": json.dumps(answers, sort_keys=True),
        }})
        note("turn/completed", {"threadId": "th1", "turn": {"id": "t1", "status": "completed"}})
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn agent_text(items: &[TimelineItem]) -> String {
    items
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::AgentMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn codex_mcp_tool_approvals_show_cards_and_reply_in_ask_and_auto_modes() {
    let root = common::scratch("codex-mcp-approval");
    let mock = write_mock(&root, "mock_codex_mcp_approval.py", MOCK_CODEX_MCP_APPROVAL);
    std::env::set_var(
        "KVISTCODE_CODEX_COMMAND",
        format!("python3 {}", mock.display()),
    );

    // --- 1. Ask mode ("untrusted"): every mcp_tool_call shows an approval card ---
    {
        let data = root.join("ask-data");
        let proj = root.join("ask-proj");
        std::fs::create_dir_all(&proj).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
        let account = core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == Provider::Codex && a.is_system)
            .expect("codex system account");

        let agent = core
            .create_agent(CreateAgentRequest {
                provider: Provider::Codex,
                account_id: account.id,
                project_path: proj.to_string_lossy().into_owned(),
                prompt: "run mcp tools".into(),
                title: None,
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: Some("ask".into()),
                attachments: vec![],
                config_choices: Default::default(),
                base_ref: None,
            })
            .await
            .unwrap();

        let mut seen: Vec<(String, Option<String>, Vec<String>)> = Vec::new();
        let picks = ["accept", "acceptForSession", "acceptAlways", "decline"];
        let mut pick_idx = 0usize;

        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match rx.recv().await.expect("channel open") {
                    KvistcodeEvent::ItemUpserted { item } => {
                        if let ItemBody::Permission {
                            request_id,
                            title,
                            command,
                            options,
                            resolution: None,
                            ..
                        } = &item.body
                        {
                            let opt_ids: Vec<String> =
                                options.iter().map(|o| o.id.clone()).collect();
                            seen.push((title.clone(), command.clone(), opt_ids));
                            let choice = picks[pick_idx];
                            pick_idx += 1;
                            core.respond_permission(&agent.id, request_id, choice)
                                .await
                                .unwrap();
                        }
                    }
                    KvistcodeEvent::Attention {
                        reason: AttentionReason::Done,
                        ..
                    } => break,
                    KvistcodeEvent::Attention {
                        reason: AttentionReason::Error,
                        body,
                        ..
                    } => panic!("turn failed: {body}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for ask-mode turn");

        assert_eq!(seen.len(), 4, "expected 4 MCP tool approvals: {seen:?}");
        assert_eq!(seen[0].0, "Run pinwright \u{b7} system.identity");
        assert_eq!(seen[0].1, None);
        assert_eq!(
            seen[0].2,
            [
                "accept",
                "acceptForSession",
                "acceptAlways",
                "decline",
                "cancel"
            ]
        );

        assert_eq!(seen[1].0, "Run pinwright \u{b7} level.open");
        assert!(
            seen[1]
                .1
                .as_deref()
                .is_some_and(|a| a.contains("\"/Game/Main\"")),
            "expected formatted arguments: {:?}",
            seen[1].1
        );
        assert_eq!(
            seen[1].2,
            ["accept", "acceptForSession", "decline", "cancel"]
        );

        assert_eq!(seen[2].0, "Run pinwright \u{b7} asset.list");
        assert_eq!(seen[2].2, ["accept", "acceptAlways", "decline", "cancel"]);

        assert_eq!(
            seen[3].0,
            "Allow the pinwright MCP server to run tool \"actor.destroy\"?"
        );
        assert!(
            seen[3]
                .1
                .as_deref()
                .is_some_and(|a| a.contains("\"id\": 7")),
            "{:?}",
            seen[3].1
        );
        assert_eq!(seen[3].2, ["accept", "decline", "cancel"]);

        let items = core.items(&agent.id).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&agent_text(&items)).expect("json reply");
        assert_eq!(
            parsed["once"],
            serde_json::json!({ "action": "accept", "content": {} })
        );
        assert_eq!(
            parsed["session"],
            serde_json::json!({ "action": "accept", "content": {}, "_meta": { "persist": "session" } })
        );
        assert_eq!(
            parsed["always"],
            serde_json::json!({ "action": "accept", "content": {}, "_meta": { "persist": "always" } })
        );
        assert_eq!(
            parsed["decline"],
            serde_json::json!({ "action": "decline", "content": null })
        );
        assert_eq!(
            parsed["url"],
            serde_json::json!({ "action": "decline", "content": null })
        );

        // Only the URL elicitation should have produced a warning notice (not pinwright).
        let notices: Vec<String> = items
            .iter()
            .filter_map(|i| match &i.body {
                ItemBody::Notice {
                    level: NoticeLevel::Warn,
                    text,
                    ..
                } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "unexpected notices: {notices:?}");
        assert!(notices[0].contains("oauth-srv"), "{notices:?}");

        core.shutdown().await;
    }

    // --- 2. Auto mode ("on-request"): MCP tool approvals are auto-allowed without a card ---
    {
        let data = root.join("auto-data");
        let proj = root.join("auto-proj");
        std::fs::create_dir_all(&proj).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
        let account = core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == Provider::Codex && a.is_system)
            .expect("codex system account");

        let agent = core
            .create_agent(CreateAgentRequest {
                provider: Provider::Codex,
                account_id: account.id,
                project_path: proj.to_string_lossy().into_owned(),
                prompt: "run mcp tools".into(),
                title: None,
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: Some("auto".into()),
                attachments: vec![],
                config_choices: Default::default(),
                base_ref: None,
            })
            .await
            .unwrap();

        let mut cards = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match rx.recv().await.expect("channel open") {
                    KvistcodeEvent::ItemUpserted { item } => {
                        if let ItemBody::Permission {
                            title,
                            resolution: None,
                            ..
                        } = &item.body
                        {
                            cards.push(title.clone());
                        }
                    }
                    KvistcodeEvent::Attention {
                        reason: AttentionReason::Done,
                        ..
                    } => break,
                    KvistcodeEvent::Attention {
                        reason: AttentionReason::Error,
                        body,
                        ..
                    } => panic!("turn failed: {body}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for auto-mode turn");

        assert!(
            cards.is_empty(),
            "approval card shown in auto mode: {cards:?}"
        );
        let items = core.items(&agent.id).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&agent_text(&items)).expect("json reply");
        for key in ["once", "session", "always", "decline"] {
            assert_eq!(
                parsed[key],
                serde_json::json!({ "action": "accept", "content": {} }),
                "auto mode should allow {key} once"
            );
        }
        assert_eq!(
            parsed["url"],
            serde_json::json!({ "action": "decline", "content": null })
        );
        core.shutdown().await;
    }

    // --- 3. Cancelling a pending MCP tool approval sends action=cancel ---
    {
        let data = root.join("cancel-data");
        let proj = root.join("cancel-proj");
        std::fs::create_dir_all(&proj).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
        let account = core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == Provider::Codex && a.is_system)
            .expect("codex system account");

        let agent = core
            .create_agent(CreateAgentRequest {
                provider: Provider::Codex,
                account_id: account.id,
                project_path: proj.to_string_lossy().into_owned(),
                prompt: "cancel-test".into(),
                title: None,
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: Some("ask".into()),
                attachments: vec![],
                config_choices: Default::default(),
                base_ref: None,
            })
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(20), async {
            let mut cancelled = false;
            loop {
                match rx.recv().await.expect("channel open") {
                    KvistcodeEvent::ItemUpserted { item } => {
                        if !cancelled
                            && matches!(
                                &item.body,
                                ItemBody::Permission {
                                    resolution: None,
                                    ..
                                }
                            )
                        {
                            cancelled = true;
                            core.cancel_turn(&agent.id).await.unwrap();
                        }
                    }
                    KvistcodeEvent::AgentUpdated { agent: updated }
                        if updated.id == agent.id
                            && matches!(
                                updated.status,
                                AgentStatus::Idle | AgentStatus::Interrupted
                            ) =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for cancel turn");

        let items = core.items(&agent.id).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&agent_text(&items)).expect("json reply");
        assert_eq!(
            parsed["cancel_res"],
            serde_json::json!({ "action": "cancel", "content": null })
        );
        core.shutdown().await;
    }

    let _ = std::fs::remove_dir_all(&root);
}
