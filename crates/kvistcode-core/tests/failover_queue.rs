//! A usage limit puts the user's queue on hold; once the agent has moved to another
//! account on its own and carries on there, the held messages run after it.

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

type Rx = mpsc::UnboundedReceiver<KvistcodeEvent>;

mod common;

async fn next_matching(rx: &mut Rx, mut f: impl FnMut(&KvistcodeEvent) -> bool) -> KvistcodeEvent {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = rx.recv().await.expect("channel open");
            if f(&ev) {
                return ev;
            }
        }
    })
    .await
    .expect("timed out waiting for event")
}

/// Answers the next approval with "yes".
async fn approve_next(core: &Core, rx: &mut Rx, agent_id: &str) {
    let ev = next_matching(rx, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Permission,
                request_id: Some(_),
                ..
            }
        )
    })
    .await;
    let KvistcodeEvent::Attention {
        request_id: Some(request_id),
        ..
    } = ev
    else {
        unreachable!()
    };
    core.respond_permission(agent_id, &request_id, "yes")
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_held_queue_runs_after_an_automatic_account_switch() {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py");
    std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
    let data = common::scratch("fq-data");
    let project = common::scratch("fq-project");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let mut settings = core.settings().unwrap();
    settings.failover = "auto".into();
    settings.default_permission_mode = "ask".into();
    core.save_settings(settings).unwrap();
    let system = core
        .accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.provider == Provider::Grok && a.is_system)
        .unwrap();
    let second = core
        .create_account(CreateAccountRequest {
            provider: Provider::Grok,
            name: "Work".into(),
            color: "#4FC3F7".into(),
            auth_kind: AuthKind::Oauth,
            api_key: None,
            local: None,
        })
        .await
        .unwrap();
    let signed_in = AccountStatus {
        logged_in: true,
        label: None,
        email: None,
        plan: None,
        checked_at: 0,
        error: None,
        not_set_up: false,
    };
    core.set_account_status(&system.id, signed_in.clone())
        .unwrap();
    core.set_account_status(&second.id, signed_in).unwrap();

    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Grok,
            account_id: system.id.clone(),
            project_path: project.to_string_lossy().into_owned(),
            prompt: "first".into(),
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
    // Queued behind the first turn: the one that hits the limit, and one more.
    next_matching(&mut rx, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Permission,
                ..
            }
        )
    })
    .await;
    core.send_prompt(&agent.id, "TRIGGER_LIMIT now", vec![])
        .await
        .unwrap();
    core.send_prompt(&agent.id, "after the limit", vec![])
        .await
        .unwrap();
    assert_eq!(core.agent(&agent.id).unwrap().queue.len(), 2);
    let items = core.items(&agent.id).unwrap();
    let ItemBody::Permission { request_id, .. } = &items
        .iter()
        .rev()
        .find(|i| {
            matches!(
                i.body,
                ItemBody::Permission {
                    resolution: None,
                    ..
                }
            )
        })
        .unwrap()
        .body
    else {
        unreachable!()
    };
    core.respond_permission(&agent.id, request_id, "yes")
        .await
        .unwrap();

    // The limit holds the queue, the agent moves to the other account and continues...
    approve_next(&core, &mut rx, &agent.id).await;
    assert_eq!(core.agent(&agent.id).unwrap().account_id, second.id);
    // ...and then the message that waited runs.
    let ev = next_matching(&mut rx, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Permission | AttentionReason::Done,
                ..
            }
        )
    })
    .await;
    let KvistcodeEvent::Attention {
        reason: AttentionReason::Permission,
        request_id: Some(request_id),
        ..
    } = ev
    else {
        panic!("the held message did not run: {ev:?}")
    };
    core.respond_permission(&agent.id, &request_id, "yes")
        .await
        .unwrap();
    let ev = next_matching(&mut rx, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Done,
                ..
            }
        )
    })
    .await;
    let KvistcodeEvent::Attention { body, .. } = ev else {
        unreachable!()
    };
    assert!(body.contains("after the limit"), "{body}");
    let a = core.agent(&agent.id).unwrap();
    assert!(a.queue.is_empty());
    assert!(!a.queue_paused);
    core.shutdown().await;
}
