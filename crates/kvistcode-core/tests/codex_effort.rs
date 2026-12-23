//! Codex's Reasoning picker follows what model/list says each model takes, and a `/compact`
//! cancelled before Codex names its turn is still stopped.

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

async fn wait_for<F>(timeout: Duration, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if pred() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition was not met within {timeout:?}");
}

fn messages(core: &Core, id: &str) -> Vec<String> {
    core.items(id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::AgentMessage { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

/// The Reasoning picker: its choices and what it shows.
fn effort(core: &Core, id: &str) -> (Vec<String>, String) {
    let agent = core.agent(id).unwrap();
    let o = agent
        .config_options
        .iter()
        .find(|o| o.id == "effort")
        .expect("a Reasoning picker");
    (
        o.options.iter().map(|c| c.value.clone()).collect(),
        o.current_value.clone(),
    )
}

async fn run(core: &Core, id: &str, text: &str) -> String {
    let before = messages(core, id).len();
    core.send_prompt(id, text, vec![]).await.unwrap();
    wait_for(Duration::from_secs(20), || {
        messages(core, id).len() > before && core.agent(id).unwrap().status == AgentStatus::Idle
    })
    .await;
    messages(core, id).last().unwrap().clone()
}

#[tokio::test]
async fn codex_reasoning_follows_the_model_and_compact_cancels_early() {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_codex_effort.py");
    std::env::set_var("KVISTCODE_CODEX_COMMAND", format!("python3 {mock}"));
    let data = common::scratch("test-codex-effort-data");
    let project = common::scratch("test-codex-effort-project");
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let account = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == Provider::Codex && a.is_system)
        .unwrap();
    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Codex,
            account_id: account.id,
            project_path: project.to_string_lossy().into_owned(),
            prompt: "go".into(),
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
    let id = agent.id.clone();
    wait_for(Duration::from_secs(20), || {
        !messages(&core, &id).is_empty() && core.agent(&id).unwrap().status == AgentStatus::Idle
    })
    .await;

    // Nothing chosen: the model's own efforts, showing its default, and none is sent.
    assert_eq!(
        effort(&core, &id),
        (vec!["low".into(), "high".into()], "high".into())
    );
    assert_eq!(messages(&core, &id)[0], "model=m1 effort=none");

    // An effort the model doesn't take is refused.
    assert!(core
        .set_agent_config(&id, "effort", "medium")
        .await
        .is_err());
    let defaults = |core: &Core| core.config_defaults();
    let before = defaults(&core);
    // For this agent only: new ones keep starting as before.
    core.set_agent_config_once(&id, "effort", "low")
        .await
        .unwrap();
    assert_eq!(effort(&core, &id).1, "low");
    assert_eq!(defaults(&core), before);
    core.set_agent_config(&id, "effort", "low").await.unwrap();
    assert_ne!(defaults(&core), before);

    // Another model: its own list; "low" is kept since it takes it.
    core.set_agent_config(&id, "model", "m2").await.unwrap();
    assert_eq!(
        effort(&core, &id),
        (vec!["minimal".into(), "low".into()], "low".into())
    );
    core.set_agent_config(&id, "effort", "minimal")
        .await
        .unwrap();
    assert_eq!(run(&core, &id, "again").await, "model=m2 effort=minimal");

    // Back to a model that doesn't take "minimal": its default shows and nothing is sent.
    core.set_agent_config(&id, "model", "m1").await.unwrap();
    assert_eq!(
        effort(&core, &id),
        (vec!["low".into(), "high".into()], "high".into())
    );
    assert_eq!(run(&core, &id, "once more").await, "model=m1 effort=none");

    // `/compact` answers without a turn id; cancelling before Codex names its turn still
    // interrupts it as soon as it does.
    core.send_prompt(&id, "/compact", vec![]).await.unwrap();
    wait_for(Duration::from_secs(5), || {
        core.agent(&id).unwrap().status.is_busy()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    core.cancel_turn(&id).await.unwrap();
    wait_for(Duration::from_millis(3000), || {
        core.agent(&id).unwrap().status == AgentStatus::Idle
    })
    .await;
    assert!(
        !messages(&core, &id).contains(&"compact ran to the end".to_string()),
        "{:?}",
        messages(&core, &id)
    );
    core.shutdown().await;
}
