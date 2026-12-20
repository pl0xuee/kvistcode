//! Mode and Model pickers built from session/new's legacy `modes`/`models` survive later
//! `configOptions`-only updates and replies.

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

async fn wait_for<F>(timeout: Duration, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if pred() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("condition was not met within {timeout:?}");
}

fn picker(core: &Core, agent_id: &str, id: &str) -> Option<String> {
    core.agent(agent_id)
        .unwrap()
        .config_options
        .iter()
        .find(|o| o.id == id)
        .map(|o| o.current_value.clone())
}

#[tokio::test]
async fn legacy_mode_and_model_pickers_survive_config_option_updates() {
    let base = common::scratch("test-legacy-pickers");
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let core = Core::open(base.join("data"), Arc::new(Sink(tx))).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_legacy_pickers.py");
    core.update_settings(|s| {
        s.custom_agents = vec![CustomAgent {
            id: "legacy".into(),
            name: "Legacy".into(),
            command: "python3".into(),
            args: vec![script.into()],
            env: vec![],
            color: "#aaa".into(),
            enabled: true,
        }];
    })
    .unwrap();

    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Custom,
            account_id: "system-custom".into(),
            project_path: project.to_string_lossy().into_owned(),
            prompt: "hello".into(),
            title: Some("Legacy pickers".into()),
            worktree: false,
            model: None,
            group_id: None,
            custom_agent_id: Some("legacy".into()),
            permission_mode: None,
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();

    // The turn sends a `config_option_update` holding only "effort".
    wait_for(Duration::from_secs(15), || {
        core.agent(&agent.id).unwrap().status == AgentStatus::Idle
            && picker(&core, &agent.id, "effort").is_some()
    })
    .await;
    assert_eq!(picker(&core, &agent.id, "mode").as_deref(), Some("default"));
    assert_eq!(picker(&core, &agent.id, "model").as_deref(), Some("small"));

    // Changing them still goes through session/set_mode and session/set_model.
    core.set_agent_config(&agent.id, "mode", "plan")
        .await
        .unwrap();
    core.set_agent_config(&agent.id, "model", "big")
        .await
        .unwrap();
    assert_eq!(picker(&core, &agent.id, "mode").as_deref(), Some("plan"));
    assert_eq!(picker(&core, &agent.id, "model").as_deref(), Some("big"));

    // A set_config_option reply holds only "effort" too: the others keep their values.
    core.set_agent_config(&agent.id, "effort", "high")
        .await
        .unwrap();
    assert_eq!(picker(&core, &agent.id, "effort").as_deref(), Some("high"));
    assert_eq!(picker(&core, &agent.id, "mode").as_deref(), Some("plan"));
    assert_eq!(picker(&core, &agent.id, "model").as_deref(), Some("big"));
    // And they still route to session/set_mode (an unknown configId would be refused).
    core.set_agent_config(&agent.id, "mode", "default")
        .await
        .unwrap();
    assert_eq!(picker(&core, &agent.id, "mode").as_deref(), Some("default"));

    core.shutdown().await;
}
