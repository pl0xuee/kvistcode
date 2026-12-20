//! An agent a restart for an update cut off (waiting for an approval nobody answered) is
//! resumed by the next start even with `auto_resume` off; other interrupted agents wait for
//! the user, as before.

#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::*;
use tokio::sync::mpsc;

const TESTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

type Rx = mpsc::UnboundedReceiver<KvistcodeEvent>;

mod common;

async fn wait_for(
    rx: &mut Rx,
    secs: u64,
    mut f: impl FnMut(&KvistcodeEvent) -> bool,
) -> Option<KvistcodeEvent> {
    tokio::time::timeout(Duration::from_secs(secs), async {
        loop {
            let ev = rx.recv().await?;
            if f(&ev) {
                return Some(ev);
            }
        }
    })
    .await
    .ok()
    .flatten()
}

fn open(data: &std::path::Path) -> (Core, Rx) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Core::open(data.to_path_buf(), Arc::new(Sink(tx))).unwrap(),
        rx,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_agents_an_update_cut_off_resume_without_auto_resume() {
    let data = common::scratch("update-resume-data");
    let project = common::scratch("update-resume-project");
    let (core, mut rx) = open(&data);
    let mut settings = core.settings().unwrap();
    settings.auto_resume = false;
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![format!("{TESTS}/mock_modes.py"), "normal".into()],
        env: vec![],
        color: "#B39DDB".into(),
        enabled: true,
    }];
    core.save_settings(settings).unwrap();
    let account = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == Provider::Custom)
        .unwrap()
        .id;
    let request = |prompt: &str| CreateAgentRequest {
        provider: Provider::Custom,
        account_id: account.clone(),
        project_path: project.to_string_lossy().into_owned(),
        prompt: prompt.into(),
        title: None,
        worktree: false,
        model: None,
        group_id: None,
        custom_agent_id: Some("mock".into()),
        permission_mode: Some("ask".into()),
        attachments: vec![],
        config_choices: Default::default(),
        base_ref: None,
    };
    let mut waiting = Vec::new();
    for prompt in ["PERM cut off", "PERM left alone"] {
        let agent = core.create_agent(request(prompt)).await.unwrap();
        wait_for(&mut rx, 15, |e| {
            matches!(e, KvistcodeEvent::ItemUpserted { item }
                if item.agent_id == agent.id
                    && matches!(item.body, ItemBody::Permission { resolution: None, .. }))
        })
        .await
        .expect("the approval is shown");
        waiting.push(agent.id);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.shutdown().await;
    drop(core);

    let (core, mut rx) = open(&data);
    for id in &waiting {
        assert_eq!(core.agent(id).unwrap().status, AgentStatus::Interrupted);
    }
    let cut_off = vec![waiting[0].clone()];
    let watched = core.startup_resuming(&cut_off).await;
    assert_eq!(watched.len(), 1, "a task for each cut-off agent");
    let (id, task) = watched.into_iter().next().unwrap();
    assert_eq!(id, waiting[0]);
    assert!(
        tokio::time::timeout(Duration::from_secs(30), task)
            .await
            .expect("the resume finishes")
            .unwrap(),
        "the cut-off agent was sent its continue prompt"
    );
    wait_for(&mut rx, 20, |e| {
        matches!(e, KvistcodeEvent::AgentUpdated { agent }
            if agent.id == waiting[0] && agent.status != AgentStatus::Interrupted)
    })
    .await
    .expect("the cut-off agent works again");
    // Give a wrong resume of the other one time to start.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        core.agent(&waiting[1]).unwrap().status,
        AgentStatus::Interrupted,
        "auto_resume is off: the other agent waits for the user"
    );
    // A plain start resumes nobody with auto_resume off.
    assert!(core.startup_resuming(&[]).await.is_empty());
    core.shutdown().await;
}
