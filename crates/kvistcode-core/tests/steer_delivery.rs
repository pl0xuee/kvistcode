//! A message sent into a running turn stays "waiting to be read" until the agent shows
//! it read it. One the turn never read is not lost: stopped by the user it is marked
//! not delivered (with a notice to send it again), and otherwise it goes back to the
//! queue, also across a restart.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::*;
use tokio::sync::mpsc;

const TESTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");

mod common;

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

type Rx = mpsc::UnboundedReceiver<KvistcodeEvent>;

struct Env {
    core: Core,
    rx: Rx,
    data: PathBuf,
    project: PathBuf,
    account: String,
}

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
    let core = Core::open(data.to_path_buf(), Arc::new(Sink(tx))).unwrap();
    (core, rx)
}

/// A core whose only custom agent is `mock_modes.py` in `mode`.
fn setup(name: &str, mode: &str) -> Env {
    let data = common::scratch(&format!("{name}-data"));
    let (core, rx) = open(&data);
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![format!("{TESTS}/mock_modes.py"), mode.into()],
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
    Env {
        core,
        rx,
        data,
        project: common::scratch(&format!("{name}-project")),
        account,
    }
}

fn request(env: &Env, prompt: &str) -> CreateAgentRequest {
    CreateAgentRequest {
        provider: Provider::Custom,
        account_id: env.account.clone(),
        project_path: env.project.to_string_lossy().into_owned(),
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
    }
}

async fn next_permission(env: &mut Env) -> String {
    let ev = wait_for(&mut env.rx, 15, |e| {
        matches!(e, KvistcodeEvent::ItemUpserted { item } if matches!(item.body, ItemBody::Permission { resolution: None, .. }))
    })
    .await
    .expect("permission");
    let KvistcodeEvent::ItemUpserted { item } = ev else {
        unreachable!()
    };
    let ItemBody::Permission { request_id, .. } = item.body else {
        unreachable!()
    };
    request_id
}

async fn turn_done(env: &mut Env, what: &str) {
    wait_for(&mut env.rx, 20, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Done,
                ..
            }
        )
    })
    .await
    .unwrap_or_else(|| panic!("{what}"));
}

/// The steered messages: (item id, text, state).
fn steered(core: &Core, agent_id: &str) -> Vec<(String, String, Option<SteerState>)> {
    core.items(agent_id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::UserMessage {
                text,
                mid_turn: true,
                steer,
                ..
            } => Some((i.id, text, steer)),
            _ => None,
        })
        .collect()
}

fn notices(core: &Core, agent_id: &str) -> Vec<(String, Option<String>)> {
    core.items(agent_id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::Notice { text, resend, .. } => Some((text, resend)),
            _ => None,
        })
        .collect()
}

fn agent_texts(core: &Core, agent_id: &str) -> Vec<String> {
    core.items(agent_id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::AgentMessage { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn queued(core: &Core, agent_id: &str) -> Vec<String> {
    core.agent(agent_id)
        .unwrap()
        .queue
        .iter()
        .map(|q| q.text.clone())
        .collect()
}

async fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..secs * 20 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f()
}

/// Claude (prompt queueing): a message is waiting until the turn answers it, then read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steered_message_is_read_when_the_turn_answers_it() {
    let mut env = setup("steer-read", "queue");
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    let perm = next_permission(&mut env).await;
    env.core
        .deliver_prompt(&agent.id, "also this", vec![])
        .await
        .unwrap();
    let s = steered(&env.core, &agent.id);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].2, Some(SteerState::Pending), "sent is not read");

    env.core
        .respond_permission(&agent.id, &perm, "yes")
        .await
        .unwrap();
    turn_done(&mut env, "the turn finishes").await;
    assert!(
        until(5, || steered(&env.core, &agent.id)[0].2
            == Some(SteerState::Read))
        .await,
        "read: {:?}",
        steered(&env.core, &agent.id)
    );
    assert_eq!(
        agent_texts(&env.core, &agent.id),
        ["reply to PERM first +queued also this"]
    );
    assert!(env.core.agent(&agent.id).unwrap().queue.is_empty());
    env.core.shutdown().await;
}

/// Stopped before the agent read it: not delivered, with a notice that sends it again
/// (once). Messages only queued are held in order until Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_marks_unread_messages_not_delivered_and_holds_the_queue() {
    let mut env = setup("steer-stop", "queue");
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    next_permission(&mut env).await;
    env.core
        .deliver_prompt(&agent.id, "read this", vec![])
        .await
        .unwrap();
    env.core
        .send_prompt(&agent.id, "later one", vec![])
        .await
        .unwrap();
    env.core
        .send_prompt(&agent.id, "later two", vec![])
        .await
        .unwrap();
    assert_eq!(queued(&env.core, &agent.id), ["later one", "later two"]);

    env.core.cancel_turn(&agent.id).await.unwrap();
    assert!(
        until(10, || steered(&env.core, &agent.id)[0].2
            == Some(SteerState::NotDelivered))
        .await,
        "not delivered: {:?}",
        steered(&env.core, &agent.id)
    );
    let item = steered(&env.core, &agent.id)[0].0.clone();
    let lost = notices(&env.core, &agent.id);
    let notice = lost
        .iter()
        .find(|(_, r)| r.as_deref() == Some(item.as_str()))
        .expect("a notice to send it again");
    assert!(
        notice
            .0
            .starts_with("Your message wasn't read before the turn stopped")
            && notice.0.contains("read this"),
        "{notice:?}"
    );
    let a = env.core.agent(&agent.id).unwrap();
    assert!(a.queue_paused, "the queue holds after a stop");
    assert_eq!(queued(&env.core, &agent.id), ["later one", "later two"]);
    assert_eq!(
        lost.iter().filter(|(_, r)| r.is_some()).count(),
        1,
        "only the unread message is offered again"
    );

    // Held until Resume, then run in order.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(agent_texts(&env.core, &agent.id).len(), 0);
    env.core.resume_queue(&agent.id).await.unwrap();
    assert!(
        until(20, || agent_texts(&env.core, &agent.id).len() == 2).await,
        "{:?}",
        agent_texts(&env.core, &agent.id)
    );
    assert_eq!(
        agent_texts(&env.core, &agent.id),
        ["reply to later one", "reply to later two"]
    );

    // Resend: it runs (the agent is idle now), once.
    assert!(env.core.resend_message(&agent.id, &item).await.unwrap());
    assert_eq!(steered(&env.core, &agent.id)[0].2, Some(SteerState::Resent));
    assert!(!env.core.resend_message(&agent.id, &item).await.unwrap());
    assert!(
        until(20, || agent_texts(&env.core, &agent.id).len() == 3).await,
        "{:?}",
        agent_texts(&env.core, &agent.id)
    );
    assert_eq!(agent_texts(&env.core, &agent.id)[2], "reply to read this");
    env.core.shutdown().await;
}

/// A turn that ends on its own without reading what was sent into it (Grok here):
/// the message runs next, ahead of what was queued after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unread_message_runs_next_when_the_turn_ends() {
    let mut env = setup("steer-requeue", "grok");
    let agent = env
        .core
        .create_agent(request(&env, "PERM SILENT"))
        .await
        .unwrap();
    let perm = next_permission(&mut env).await;
    assert!(env.core.agent(&agent.id).unwrap().steerable);
    env.core
        .deliver_prompt(&agent.id, "first steer", vec![])
        .await
        .unwrap();
    env.core
        .deliver_prompt(&agent.id, "second steer", vec![])
        .await
        .unwrap();
    env.core
        .send_prompt(&agent.id, "queued after", vec![])
        .await
        .unwrap();
    let s = steered(&env.core, &agent.id);
    assert_eq!(
        s.iter().map(|s| s.2).collect::<Vec<_>>(),
        [Some(SteerState::Pending), Some(SteerState::Pending)]
    );

    env.core
        .respond_permission(&agent.id, &perm, "yes")
        .await
        .unwrap();
    assert!(
        until(20, || agent_texts(&env.core, &agent.id).len() == 3).await,
        "{:?}",
        agent_texts(&env.core, &agent.id)
    );
    assert_eq!(
        agent_texts(&env.core, &agent.id),
        [
            "reply to first steer",
            "reply to second steer",
            "reply to queued after"
        ],
        "in the order sent, before the later message"
    );
    assert_eq!(
        steered(&env.core, &agent.id)
            .iter()
            .map(|s| s.2)
            .collect::<Vec<_>>(),
        [Some(SteerState::Requeued), Some(SteerState::Requeued)]
    );
    env.core.shutdown().await;
}

/// Kvistcode closed while a message waited to be read: at the next start it is back in
/// the queue, on hold, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unread_message_is_queued_again_after_a_restart() {
    let mut env = setup("steer-restart", "queue");
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    next_permission(&mut env).await;
    env.core
        .deliver_prompt(&agent.id, "while you work", vec![])
        .await
        .unwrap();
    assert_eq!(
        steered(&env.core, &agent.id)[0].2,
        Some(SteerState::Pending)
    );
    env.core.shutdown().await;
    drop(env.core);

    let (core, _rx) = open(&env.data);
    assert_eq!(steered(&core, &agent.id)[0].2, Some(SteerState::Requeued));
    assert_eq!(queued(&core, &agent.id), ["while you work"]);
    assert!(core.agent(&agent.id).unwrap().queue_paused, "on hold");
    assert!(notices(&core, &agent.id)
        .iter()
        .any(|(n, _)| n.contains("wasn't read before Kvistcode closed")));
    core.shutdown().await;
    drop(core);

    // Once: the next start leaves it as it is.
    let (core, _rx) = open(&env.data);
    assert_eq!(queued(&core, &agent.id), ["while you work"]);
    assert_eq!(
        notices(&core, &agent.id)
            .iter()
            .filter(|(n, _)| n.contains("wasn't read before Kvistcode closed"))
            .count(),
        1
    );
    core.shutdown().await;
}

/// The steering extension: the turn it went into completing is what shows it read it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steering_message_is_read_when_its_turn_completes() {
    let mut env = setup("steer-ext", "steer");
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    let perm = next_permission(&mut env).await;
    env.core
        .deliver_prompt(&agent.id, "steer me", vec![])
        .await
        .unwrap();
    assert_eq!(
        steered(&env.core, &agent.id)[0].2,
        Some(SteerState::Pending)
    );
    env.core
        .respond_permission(&agent.id, &perm, "yes")
        .await
        .unwrap();
    turn_done(&mut env, "the turn finishes").await;
    assert!(
        until(5, || steered(&env.core, &agent.id)[0].2
            == Some(SteerState::Read))
        .await,
        "{:?}",
        steered(&env.core, &agent.id)
    );
    assert_eq!(
        agent_texts(&env.core, &agent.id),
        ["reply to PERM first +steered steer me"]
    );
    assert!(env.core.agent(&agent.id).unwrap().queue.is_empty());
    env.core.shutdown().await;
}
