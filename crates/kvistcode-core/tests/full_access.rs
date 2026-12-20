//! "Full access": Codex runs with no sandbox and never asks (its own `--yolo`); picking another
//! Approvals choice puts the sandbox back and drops the agent's full access. Antigravity runs in
//! its accept-edits mode (no sandbox) with Kvistcode approving for the user.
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

/// Waits for the turn to end, counting the approval cards shown (none are answered).
async fn turn_end(rx: &mut mpsc::UnboundedReceiver<KvistcodeEvent>) -> usize {
    let mut cards = 0;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match rx.recv().await.expect("channel open") {
                KvistcodeEvent::ItemUpserted { item } => {
                    if matches!(
                        item.body,
                        ItemBody::Permission {
                            resolution: None,
                            ..
                        }
                    ) {
                        cards += 1;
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
    .expect("timed out waiting for the turn");
    cards
}

fn last_reply(core: &Core, agent_id: &str) -> String {
    core.items(agent_id)
        .unwrap()
        .iter()
        .rev()
        .find_map(|i| match &i.body {
            ItemBody::AgentMessage { text, .. } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

async fn start_full(
    provider: Provider,
    name: &str,
) -> (Core, Agent, mpsc::UnboundedReceiver<KvistcodeEvent>) {
    let data = common::scratch(&format!("test-full-{name}-data"));
    let project = common::scratch(&format!("test-full-{name}-project"));
    let (tx, rx) = mpsc::unbounded_channel();
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let account = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == provider && a.is_system)
        .expect("system account");
    let agent = core
        .create_agent(CreateAgentRequest {
            provider,
            account_id: account.id,
            project_path: project.to_string_lossy().into_owned(),
            prompt: "go".into(),
            title: None,
            worktree: false,
            model: None,
            group_id: None,
            custom_agent_id: None,
            permission_mode: Some("full".into()),
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();
    (core, agent, rx)
}

fn current(core: &Core, agent_id: &str, option: &str) -> String {
    core.agent(agent_id)
        .unwrap()
        .config_options
        .into_iter()
        .find(|o| o.id == option)
        .map(|o| o.current_value)
        .unwrap_or_default()
}

#[tokio::test]
async fn codex_full_access_drops_the_sandbox_until_another_choice_is_picked() {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_codex_sandbox.py");
    std::env::set_var("KVISTCODE_CODEX_COMMAND", format!("python3 {mock}"));
    let (core, agent, mut rx) = start_full(Provider::Codex, "codex").await;
    turn_end(&mut rx).await;
    assert_eq!(
        last_reply(&core, &agent.id),
        "start=never/danger-full-access turn=never/unchanged"
    );
    assert_eq!(current(&core, &agent.id, "approval"), "full-access");

    // Back to "Run without asking": the sandbox returns from the next turn, and a restart
    // wouldn't bring full access back.
    core.set_agent_config(&agent.id, "approval", "on-request")
        .await
        .unwrap();
    assert_eq!(
        core.agent(&agent.id).unwrap().permission_mode.as_deref(),
        Some("auto")
    );
    core.send_prompt(&agent.id, "again", vec![]).await.unwrap();
    turn_end(&mut rx).await;
    assert_eq!(
        last_reply(&core, &agent.id),
        "start=never/danger-full-access turn=on-request/workspaceWrite"
    );

    // And into Full access again mid-session.
    core.set_agent_config(&agent.id, "approval", "full-access")
        .await
        .unwrap();
    assert_eq!(
        core.agent(&agent.id).unwrap().permission_mode.as_deref(),
        Some("full")
    );
    core.send_prompt(&agent.id, "once more", vec![])
        .await
        .unwrap();
    turn_end(&mut rx).await;
    assert_eq!(
        last_reply(&core, &agent.id),
        "start=never/danger-full-access turn=never/dangerFullAccess"
    );
    assert!(core
        .set_agent_config(&agent.id, "approval", "whatever")
        .await
        .is_err());
    core.shutdown().await;
}

#[tokio::test]
async fn antigravity_full_access_uses_accept_edits_and_answers_for_the_user() {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py");
    std::env::set_var(
        "KVISTCODE_GEMINI_COMMAND",
        format!("env MOCK_ACP_MODES=default,accept-edits,auto,plan python3 {mock}"),
    );
    let (core, agent, mut rx) = start_full(Provider::Gemini, "gemini").await;
    let cards = turn_end(&mut rx).await;
    assert_eq!(cards, 0, "an approval waited on the user");
    assert_eq!(current(&core, &agent.id, "mode"), "accept-edits");
    let ran = core.items(&agent.id).unwrap().iter().any(|i| {
        matches!(&i.body, ItemBody::ToolCall { title, status, .. }
            if title == "Run ls" && matches!(status, ToolStatus::Completed))
    });
    assert!(ran, "the command wasn't approved");

    // Picking "Ask first" ends full access: the next approval waits for the user.
    core.set_agent_config(&agent.id, "mode", "default")
        .await
        .unwrap();
    assert_eq!(
        core.agent(&agent.id).unwrap().permission_mode.as_deref(),
        Some("ask")
    );
    core.shutdown().await;
}
