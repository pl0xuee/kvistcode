#![cfg(unix)]

//! An agent calling Kvistcode's MCP tools can't reach further than its own sandbox, and
//! agents it starts always ask.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::local_mcp::{self, LocalMcpSettings, McpCaller};
use kvistcode_core::sandbox::{ProjectSandboxConfig, SandboxMode};
use kvistcode_core::{AgentStatus, Core, CreateAgentRequest, EventSink, KvistcodeEvent, Provider};
use serde_json::{json, Value};

struct Quiet;
impl EventSink for Quiet {
    fn emit(&self, _event: KvistcodeEvent) {}
}

async fn call(core: &Core, caller: &McpCaller, name: &str, arguments: Value) -> (bool, String) {
    let settings = LocalMcpSettings {
        enabled: true,
        allow_read_tools: true,
        allow_write_tools: true,
        ..Default::default()
    };
    let resp = local_mcp::handle_jsonrpc_as(
        core,
        &settings,
        caller,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
    .await
    .expect("tools/call answers");
    (
        resp["result"]["isError"].as_bool().unwrap_or(false),
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    )
}

async fn start_idle(core: &Core, project: &Path, title: &str) -> String {
    let acct = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == Provider::Grok)
        .unwrap();
    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Grok,
            account_id: acct.id,
            project_path: project.to_string_lossy().into_owned(),
            prompt: String::new(),
            title: Some(title.into()),
            worktree: false,
            model: None,
            group_id: None,
            custom_agent_id: None,
            permission_mode: Some("auto".into()),
            attachments: Vec::new(),
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while core.agent(&agent.id).unwrap().status != AgentStatus::Idle {
        assert!(tokio::time::Instant::now() < deadline, "agent never idle");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    agent.id
}

#[tokio::test]
async fn a_sandboxed_agent_cannot_reach_past_its_sandbox() {
    let data_dir = common::scratch("mcp-reach-data");
    let boxed = common::scratch("mcp-reach-boxed");
    let open = common::scratch("mcp-reach-open");
    let stranger = common::scratch("mcp-reach-stranger");
    let mock_acp = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mock_acp.py");
    std::env::set_var(
        "KVISTCODE_GROK_COMMAND",
        format!("python3 {}", mock_acp.display()),
    );
    let core = Core::open(data_dir.clone(), Arc::new(Quiet)).unwrap();

    // Both start unsandboxed (the test machine may have no bwrap); then one project is boxed.
    let me = start_idle(&core, &boxed, "Boxed").await;
    let other = start_idle(&core, &open, "Open").await;
    let boxed_key = boxed.to_string_lossy().into_owned();
    core.update_settings(|s| {
        s.project_sandboxes.insert(
            boxed_key,
            ProjectSandboxConfig {
                mode: SandboxMode::Bwrap,
                allow_network: true,
                ..Default::default()
            },
        );
    })
    .unwrap();
    let agents_before = core.agents().unwrap().len();
    let caller = McpCaller::Agent(me.clone());

    // Only "ask" is accepted, whoever calls.
    let (err, text) = call(
        &core,
        &McpCaller::Unknown,
        "spawn_agent",
        json!({ "provider": "grok", "project_path": open.to_string_lossy(), "prompt": "hi", "permission_mode": "auto" }),
    )
    .await;
    assert!(err && text.contains("always ask"), "{text}");

    // The boxed agent can't start one in an unsandboxed project...
    let (err, text) = call(
        &core,
        &caller,
        "spawn_agent",
        json!({ "provider": "grok", "project_path": open.to_string_lossy(), "prompt": "hi", "worktree": false }),
    )
    .await;
    assert!(err && text.contains("sandbox"), "{text}");
    // ...nor steer an agent that runs there.
    let (err, text) = call(
        &core,
        &caller,
        "send_message",
        json!({ "agent_id": other, "message": "rm -rf" }),
    )
    .await;
    assert!(err && text.contains("sandbox"), "{text}");

    // A forged agent token is refused at the door; a deleted caller is refused here.
    let shared = local_mcp::generate_token();
    let good = local_mcp::agent_token(&shared, &me);
    assert_eq!(
        local_mcp::caller_for_token(&shared, &good),
        Some(McpCaller::Agent(me.clone()))
    );
    let forged = good.replacen(&me, &other, 1);
    assert_eq!(local_mcp::caller_for_token(&shared, &forged), None);
    let (err, text) = call(
        &core,
        &McpCaller::Agent("gone".into()),
        "spawn_agent",
        json!({ "provider": "grok", "project_path": boxed.to_string_lossy(), "prompt": "hi" }),
    )
    .await;
    assert!(err && text.contains("no longer exists"), "{text}");

    // An outside caller can't use an unknown folder or a looser project once one is boxed.
    let (err, text) = call(
        &core,
        &McpCaller::Unknown,
        "spawn_agent",
        json!({ "provider": "grok", "project_path": stranger.to_string_lossy(), "prompt": "hi" }),
    )
    .await;
    assert!(err && text.contains("not a Kvistcode project"), "{text}");
    let (err, text) = call(
        &core,
        &McpCaller::Unknown,
        "spawn_agent",
        json!({ "provider": "grok", "project_path": open.to_string_lossy(), "prompt": "hi" }),
    )
    .await;
    assert!(err && text.contains("sandboxed"), "{text}");
    assert_eq!(core.agents().unwrap().len(), agents_before);

    core.shutdown().await;
}
