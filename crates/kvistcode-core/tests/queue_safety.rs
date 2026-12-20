//! What the user sent or kept on hold is never run, repeated or dropped behind their back:
//! auto-resume leaves a held queue alone, Stop doesn't put a delivered message back, refused
//! messages go back in order, an approval asked after a cancel is declined, a queue survives
//! an agent row this version can't read, and a silent model switch can't leave a warm-up
//! "starting" for good.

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

struct Env {
    core: Core,
    rx: Rx,
    project: std::path::PathBuf,
    account: String,
}

/// A core whose only custom agent is `mock_modes.py` in mode `m`.
async fn setup(name: &str, m: &str) -> Env {
    let (tx, rx) = mpsc::unbounded_channel();
    let core = Core::open(
        common::scratch(&format!("qs-{name}-data")),
        Arc::new(Sink(tx)),
    )
    .unwrap();
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![format!("{TESTS}/mock_modes.py"), m.into()],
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
        project: common::scratch(&format!("qs-{name}-project")),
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

/// Waits for the turn's approval to be shown, and a moment more so the turn is settled on it.
async fn first_permission(env: &mut Env) {
    wait_for(&mut env.rx, 15, |e| {
        matches!(e, KvistcodeEvent::ItemUpserted { item }
            if matches!(item.body, ItemBody::Permission { resolution: None, .. }))
    })
    .await
    .expect("the approval is shown");
    tokio::time::sleep(Duration::from_millis(300)).await;
}

fn queued(core: &Core, id: &str) -> Vec<String> {
    core.agent(id)
        .unwrap()
        .queue
        .iter()
        .map(|q| q.text.clone())
        .collect()
}

fn open(data: &std::path::Path) -> (Core, Rx) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Core::open(data.to_path_buf(), Arc::new(Sink(tx))).unwrap(),
        rx,
    )
}

/// Auto-resume sends its "continue" to an interrupted agent, but a queue that came back on
/// hold stays on hold: only the user lets it run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_resume_continues_but_keeps_the_held_queue_on_hold() {
    let mut env = setup("autoresume", "normal").await;
    let data = env.core.data_dir().to_path_buf();
    env.core.update_settings(|s| s.auto_resume = true).unwrap();
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    first_permission(&mut env).await;
    env.core
        .send_prompt(&agent.id, "second", vec![])
        .await
        .unwrap();
    env.core.shutdown().await;
    drop(env.core);

    let (core, mut rx) = open(&data);
    assert!(core.agent(&agent.id).unwrap().queue_paused);
    core.startup().await;
    let mut ran = Vec::new();
    wait_for(&mut rx, 20, |e| match e {
        KvistcodeEvent::Attention {
            reason: AttentionReason::Done,
            body,
            ..
        } => {
            ran.push(body.clone());
            body.contains("Kvistcode was closed")
        }
        _ => false,
    })
    .await
    .expect("the interrupted agent was told to continue");
    // Give a wrongly unpaused queue the time to start.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let a = core.agent(&agent.id).unwrap();
    assert!(
        !ran.iter().any(|b| b.contains("second")),
        "the held queue ran: {ran:?}"
    );
    assert_eq!(queued(&core, &agent.id), ["second"]);
    assert!(a.queue_paused, "still on hold");
    core.shutdown().await;
}

/// A message delivered into the running turn (shown as sent) does not come back in the
/// queue when the user stops the agent: it would run twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_does_not_requeue_a_delivered_message() {
    let mut env = setup("stop-delivered", "queue").await;
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    first_permission(&mut env).await;
    env.core
        .deliver_prompt(&agent.id, "midturn", vec![])
        .await
        .unwrap();
    assert!(
        queued(&env.core, &agent.id).is_empty(),
        "delivered, not queued"
    );
    env.core.stop_agent(&agent.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        queued(&env.core, &agent.id).is_empty(),
        "a delivered message was put back after Stop"
    );
    env.core.shutdown().await;
}

/// Messages the agent refuses go back to the queue in the order they were sent, whatever
/// order the refusals are handled in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_messages_go_back_in_order() {
    let mut env = setup("bounce-order", "queue").await;
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    first_permission(&mut env).await;
    let sent = ["BOUNCE one", "BOUNCE two", "BOUNCE three"];
    for text in sent {
        env.core
            .deliver_prompt(&agent.id, text, vec![])
            .await
            .unwrap();
    }
    let core = env.core.clone();
    let id = agent.id.clone();
    let back = tokio::time::timeout(Duration::from_secs(10), async move {
        while queued(&core, &id).len() < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(back.is_ok(), "both refused messages are back");
    assert_eq!(queued(&env.core, &agent.id), sent);
    env.core.shutdown().await;
}

/// An approval the agent asks for after the user cancelled the turn is declined, never shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_approval_asked_after_cancel_is_declined() {
    let mut env = setup("late-perm", "normal").await;
    let agent = env
        .core
        .create_agent(request(&env, "LATEPERM go"))
        .await
        .unwrap();
    wait_for(&mut env.rx, 15, |e| {
        matches!(e, KvistcodeEvent::AgentUpdated { agent: a } if a.id == agent.id && a.status == AgentStatus::Working)
    })
    .await
    .expect("the turn runs");
    tokio::time::sleep(Duration::from_millis(300)).await;
    env.core.cancel_turn(&agent.id).await.unwrap();
    let core = env.core.clone();
    let id = agent.id.clone();
    let answered = tokio::time::timeout(Duration::from_secs(10), async move {
        loop {
            let items = core.items(&id).unwrap();
            if let Some(text) = items.iter().find_map(|i| match &i.body {
                ItemBody::AgentMessage { text, .. } if text.contains("late=") => Some(text.clone()),
                _ => None,
            }) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the agent reports the answer");
    assert!(answered.contains("late=cancelled"), "{answered}");
    let shown = env
        .core
        .items(&agent.id)
        .unwrap()
        .into_iter()
        .any(|i| matches!(i.body, ItemBody::Permission { .. }));
    assert!(!shown, "the late approval was shown");
    env.core.shutdown().await;
}

/// A saved queue whose agent row can't be read (written by a newer version) is kept for when
/// it can; a queue whose agent is gone is cleaned up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_survives_an_unreadable_agent_row() {
    let mut env = setup("unreadable", "normal").await;
    let data = env.core.data_dir().to_path_buf();
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    first_permission(&mut env).await;
    env.core
        .send_prompt(&agent.id, "second", vec![])
        .await
        .unwrap();
    env.core.shutdown().await;
    drop(env.core);

    let db = data.join("armada.db");
    let original: String = {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let original = conn
            .query_row("SELECT data FROM agents WHERE id = ?1", [&agent.id], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute(
            "UPDATE agents SET data = '{\"fromTheFuture\": true}' WHERE id = ?1",
            [&agent.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO queues (agent_id, data) VALUES ('gone', '[{\"id\":\"q\",\"text\":\"orphan\"}]')",
            [],
        )
        .unwrap();
        original
    };
    let queue_rows = || {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let mut stmt = conn
            .prepare("SELECT agent_id FROM queues ORDER BY agent_id")
            .unwrap();
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        rows
    };

    let (core, _rx) = open(&data);
    assert!(core.agent(&agent.id).is_err(), "the row can't be read");
    core.shutdown().await;
    drop(core);
    assert_eq!(
        queue_rows(),
        std::slice::from_ref(&agent.id),
        "kept; the orphan is gone"
    );

    // Readable again (the newer version's data is back): the message is there, on hold.
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE agents SET data = ?2 WHERE id = ?1",
            rusqlite::params![agent.id, original],
        )
        .unwrap();
    }
    let (core, _rx) = open(&data);
    assert_eq!(queued(&core, &agent.id), ["second"]);
    assert!(core.agent(&agent.id).unwrap().queue_paused);
    core.shutdown().await;
}

/// A new agent warming up with a model the agent never confirms gives up on the switch
/// (with a notice) instead of staying "starting" for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_warm_up_whose_model_switch_hangs_ends() {
    let mut env = setup("warm-hang", "hangconfig").await;
    let mut req = request(&env, "");
    req.model = Some("big".into());
    let agent = env.core.create_agent(req).await.unwrap();
    let notice = wait_for(&mut env.rx, 45, |e| {
        matches!(e, KvistcodeEvent::ItemUpserted { item }
            if matches!(&item.body, ItemBody::Notice { text, .. } if text.contains("Couldn't switch to model big")))
    })
    .await;
    assert!(notice.is_some(), "the switch was given up on");
    let core = env.core.clone();
    let id = agent.id.clone();
    let idle = tokio::time::timeout(Duration::from_secs(5), async move {
        while core.agent(&id).unwrap().status != AgentStatus::Idle {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(idle.is_ok(), "ready for a message");
    env.core.shutdown().await;
}

/// The user's own Continue on an interrupted agent lets the queue that came back on hold
/// run after the "continue": they asked to carry on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn continue_lets_the_held_queue_run() {
    let mut env = setup("continue-held", "normal").await;
    let data = env.core.data_dir().to_path_buf();
    let agent = env
        .core
        .create_agent(request(&env, "PERM first"))
        .await
        .unwrap();
    first_permission(&mut env).await;
    env.core
        .send_prompt(&agent.id, "second", vec![])
        .await
        .unwrap();
    env.core.shutdown().await;
    drop(env.core);

    let (core, mut rx) = open(&data);
    assert!(core.agent(&agent.id).unwrap().queue_paused);
    core.startup().await;
    core.resume_agent(&agent.id, true).await.unwrap();
    wait_for(&mut rx, 20, |e| {
        matches!(e, KvistcodeEvent::Attention { reason: AttentionReason::Done, body, .. }
            if body.contains("second"))
    })
    .await
    .expect("the held message ran after the continue");
    assert!(queued(&core, &agent.id).is_empty());
    assert!(!core.agent(&agent.id).unwrap().queue_paused);
    core.shutdown().await;
}
