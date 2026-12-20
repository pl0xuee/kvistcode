//! A message sent into a running turn that gets no answer in time must not run a
//! second time, and `/btw` side questions end with their agent. Its own test binary:
//! the steer timeout it shortens is process-wide.

#![cfg(unix)]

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
    project: std::path::PathBuf,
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

/// A core whose only custom agent runs `args` with python3.
fn setup(name: &str, args: Vec<String>) -> Env {
    let (tx, rx) = mpsc::unbounded_channel();
    let core = Core::open(common::scratch(&format!("{name}-data")), Arc::new(Sink(tx))).unwrap();
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args,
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

fn texts(core: &Core, agent_id: &str, notice: bool) -> Vec<String> {
    core.items(agent_id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::AgentMessage { text, .. } if !notice => Some(text),
            ItemBody::Notice { text, .. } if notice => Some(text),
            _ => None,
        })
        .collect()
}

fn processes_with(marker: &str) -> usize {
    let out = std::process::Command::new("pgrep")
        .args(["-f", marker])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

async fn wait_processes(marker: &str, want: usize, secs: u64) -> usize {
    for _ in 0..secs * 10 {
        if processes_with(marker) == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    processes_with(marker)
}

/// The agent took the message but never said so: it is kept on hold in the queue
/// with a note, not queued to run again when the turn ends (it would run twice).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_steer_is_held_not_run_twice() {
    let mut env = setup(
        "steer-hang",
        vec![format!("{TESTS}/mock_modes.py"), "steer".into()],
    );
    env.core.set_steer_timeout(Duration::from_secs(1));
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    let perm = next_permission(&mut env).await;
    assert!(env.core.agent(&agent.id).unwrap().steerable);
    env.core
        .deliver_prompt(&agent.id, "STEERHANG once", vec![])
        .await
        .unwrap();
    let a = env.core.agent(&agent.id).unwrap();
    let queued: Vec<&str> = a.queue.iter().map(|q| q.text.as_str()).collect();
    assert_eq!(queued, ["STEERHANG once"]);
    assert!(a.queue_paused, "on hold");
    assert!(
        texts(&env.core, &agent.id, true)
            .iter()
            .any(|n| n.contains("didn't confirm it got your message")),
        "the user is told"
    );

    env.core
        .respond_permission(&agent.id, &perm, "yes")
        .await
        .unwrap();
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
    .expect("the turn finishes");
    // Anything queued to run would start right away; give it the chance.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        texts(&env.core, &agent.id, false),
        ["reply to PERM first +steered STEERHANG once"],
        "read once, by the turn it was sent into"
    );
    assert_eq!(env.core.agent(&agent.id).unwrap().queue.len(), 1);

    // "Send now" on the held message during another turn: same outcome, no error.
    env.core
        .send_prompt(&agent.id, "PERM second", vec![])
        .await
        .unwrap();
    let perm = next_permission(&mut env).await;
    let held = env.core.agent(&agent.id).unwrap().queue[0].id.clone();
    env.core
        .send_queued_now(&agent.id, &held, false)
        .await
        .unwrap();
    let a = env.core.agent(&agent.id).unwrap();
    assert_eq!(a.queue.len(), 1);
    assert!(a.queue_paused);
    env.core
        .respond_permission(&agent.id, &perm, "yes")
        .await
        .unwrap();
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
    .expect("the second turn finishes");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        texts(&env.core, &agent.id, false),
        [
            "reply to PERM first +steered STEERHANG once",
            "reply to PERM second +steered STEERHANG once"
        ]
    );
    env.core.shutdown().await;
}

/// Side questions are capped per agent and end (process and all) when their agent
/// is stopped or deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn side_questions_end_with_their_agent() {
    let marker = format!("kvistcode-btw-marker-{}", std::process::id());
    let mut env = setup(
        "btw-stop",
        vec![
            format!("{TESTS}/mock_wrapper.py"),
            format!("{TESTS}/mock_modes.py"),
            "normal".into(),
            marker.clone(),
        ],
    );
    let agent = env.core.create_agent(request(&env, "hi")).await.unwrap();
    wait_for(&mut env.rx, 15, |e| {
        matches!(
            e,
            KvistcodeEvent::Attention {
                reason: AttentionReason::Done,
                ..
            }
        )
    })
    .await
    .expect("first turn");
    assert_eq!(processes_with(&marker), 2, "launcher + agent");

    let a = env
        .core
        .ask_side_question(&agent.id, "HANG one")
        .await
        .unwrap();
    let b = env
        .core
        .ask_side_question(&agent.id, "HANG two")
        .await
        .unwrap();
    let third = env.core.ask_side_question(&agent.id, "HANG three").await;
    assert!(
        third
            .unwrap_err()
            .to_string()
            .contains("already running for this agent"),
        "a third one waits"
    );
    assert_eq!(
        wait_processes(&marker, 6, 15).await,
        6,
        "two side questions"
    );

    env.core.stop_agent(&agent.id).await.unwrap();
    assert_eq!(wait_processes(&marker, 0, 10).await, 0, "none left behind");
    let mut ended = std::collections::HashSet::new();
    while ended.len() < 2 {
        let ev = wait_for(&mut env.rx, 10, |e| {
            matches!(e, KvistcodeEvent::SideChatUpdated { entry } if entry.status == SideChatStatus::Error)
        })
        .await
        .expect("each side question ends");
        let KvistcodeEvent::SideChatUpdated { entry } = ev else {
            unreachable!()
        };
        ended.insert(entry.id);
    }
    assert!(ended.contains(&a.id) && ended.contains(&b.id));

    // Room again, and deleting the agent ends it too.
    env.core
        .ask_side_question(&agent.id, "HANG again")
        .await
        .unwrap();
    assert_eq!(wait_processes(&marker, 2, 15).await, 2);
    env.core
        .delete_agent(&agent.id, false, false)
        .await
        .unwrap();
    assert_eq!(
        wait_processes(&marker, 0, 10).await,
        0,
        "gone with the agent"
    );
    env.core.shutdown().await;
}
