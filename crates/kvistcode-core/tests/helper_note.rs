//! A Claude agent is told its helpers' model and effort, so its helper launches already match
//! and the helper hook has nothing to change (auto mode refuses a launch a hook changed). A
//! change while it runs reaches it with its next prompt.

#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::*;
use tokio::sync::mpsc;

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

mod common;

async fn idle(core: &Core, id: &str, log: &std::path::Path) {
    let done = tokio::time::timeout(Duration::from_secs(20), async {
        while !core
            .agent(id)
            .is_ok_and(|a| a.status == AgentStatus::Idle && a.running)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    if done.is_err() {
        let a = core.agent(id).ok();
        let log = std::fs::read_to_string(log).unwrap_or_default();
        panic!(
            "the turn didn't finish: {:?}\n{log}",
            a.map(|a| (a.status, a.running))
        );
    }
}

/// What the mock agent was given, of one kind (`system` or `prompt`).
fn given(log: &std::path::Path, kind: &str) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["kind"] == kind)
        .map(|v| v["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claude_agent_is_told_its_helper_model() {
    let data = common::scratch("helper-note-data");
    let project = common::scratch("helper-note-project");
    let log = data.join("mock.log");
    // Its own test binary, so setting the process environment touches no other test.
    std::env::set_var(
        "KVISTCODE_CLAUDE_COMMAND",
        format!(
            "python3 {}",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py")
        ),
    );
    std::env::set_var("MOCK_LOG", &log);
    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(data.clone(), Arc::new(Sink(tx))).unwrap();
    core.update_settings(|s| {
        s.token_saver.subagent_model = Some("sonnet".into());
        s.token_saver.subagent_effort = Some("medium".into());
    })
    .unwrap();
    let account = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == Provider::Claude)
        .expect("a Claude account")
        .id;
    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Claude,
            account_id: account,
            project_path: project.to_string_lossy().into_owned(),
            prompt: "SENDFILE hello".into(),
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
        .unwrap();
    idle(&core, &agent.id, &log).await;
    let system = given(&log, "system").join("\n");
    assert!(
        system.contains("model \"sonnet\" and effort \"medium\""),
        "the system prompt names the helper setting: {system}"
    );

    // Changed while it runs: the next prompt carries the new choice.
    core.set_agent_subagents(&agent.id, Some("haiku".into()), None)
        .unwrap();
    core.send_prompt(&agent.id, "SENDFILE again", vec![])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while given(&log, "prompt").len() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the second prompt reaches the agent");
    let prompts = given(&log, "prompt");
    let last = prompts.last().expect("a prompt");
    assert!(last.ends_with("again"), "{last}");
    assert!(
        last.contains("model \"haiku\" and effort \"medium\""),
        "the next prompt names the new helper model: {last}"
    );
    core.delete_agent(&agent.id, false, true).await.unwrap();
}
