//! Tool-call rows say what the call does from the first moment it is shown, and stay
//! one row for their whole run, also when the call outlives its turn.

#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use kvistcode_core::*;
use tokio::sync::mpsc;

mod common;

struct Sink(mpsc::UnboundedSender<(Instant, KvistcodeEvent)>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send((Instant::now(), event));
    }
}

type Rx = mpsc::UnboundedReceiver<(Instant, KvistcodeEvent)>;

async fn wait_done(rx: &mut Rx, events: &mut Vec<(Instant, KvistcodeEvent)>) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = rx.recv().await.expect("channel open");
            let done = matches!(
                &ev.1,
                KvistcodeEvent::Attention {
                    reason: AttentionReason::Done,
                    ..
                }
            );
            events.push(ev);
            if done {
                return;
            }
        }
    })
    .await
    .expect("the turn finishes");
}

/// Every sent version of the tool call `call`: (when, title, kind, status).
fn sent(
    events: &[(Instant, KvistcodeEvent)],
    call: &str,
) -> Vec<(Instant, String, ToolKind, ToolStatus)> {
    events
        .iter()
        .filter_map(|(at, e)| match e {
            KvistcodeEvent::ItemUpserted { item } => match &item.body {
                ItemBody::ToolCall {
                    tool_call_id,
                    title,
                    tool_kind,
                    status,
                    ..
                } if tool_call_id == call => Some((*at, title.clone(), *tool_kind, *status)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

async fn start(prefix: &str) -> (Core, Rx, String) {
    let data = common::scratch(&format!("{prefix}-data"));
    let project = common::scratch(&format!("{prefix}-project"));
    let (tx, rx) = mpsc::unbounded_channel();
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_tool_rows.py").into()],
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
    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Custom,
            account_id: account,
            project_path: project.to_string_lossy().into_owned(),
            prompt: "start".into(),
            title: None,
            worktree: false,
            model: None,
            group_id: None,
            custom_agent_id: Some("mock".into()),
            permission_mode: None,
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();
    (core, rx, agent.id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tool_rows_are_titled_at_once_and_stay_one_row_across_turns() {
    let (core, mut rx, agent) = start("rows").await;
    let mut events = Vec::new();
    wait_done(&mut rx, &mut events).await;

    // The very first version sent already says what the call does: never a bare
    // placeholder that the next event (maybe minutes later) fixes.
    let long = sent(&events, "long");
    assert_eq!(long[0].1, "sleep 600");
    assert_eq!(long[0].2, ToolKind::Execute);
    for (_, title, _, _) in sent(&events, "long")
        .iter()
        .chain(&sent(&events, "bare"))
        .chain(&sent(&events, "read"))
    {
        assert_ne!(title, "Working…");
    }
    // No title: one from the input.
    let bare = sent(&events, "bare");
    assert_eq!(bare[0].1, "ls -la");
    assert_eq!(bare[0].2, ToolKind::Execute);
    assert_eq!(sent(&events, "read")[0].1, "Read /src/main.rs");

    // The shell call runs on past its turn; the next turn's report of its end updates
    // the same row (it carries only status and output).
    core.send_prompt(&agent, "finish", vec![]).await.unwrap();
    wait_done(&mut rx, &mut events).await;
    let rows: Vec<TimelineItem> = core
        .items(&agent)
        .unwrap()
        .into_iter()
        .filter(|i| matches!(&i.body, ItemBody::ToolCall { tool_call_id, .. } if tool_call_id == "long"))
        .collect();
    assert_eq!(rows.len(), 1, "one row for the call: {rows:?}");
    match &rows[0].body {
        ItemBody::ToolCall {
            title,
            status,
            output,
            command,
            ..
        } => {
            assert_eq!(title, "sleep 600");
            assert_eq!(*status, ToolStatus::Completed);
            assert_eq!(output, "slept");
            assert_eq!(command.as_deref(), Some("sleep 600"));
        }
        _ => unreachable!(),
    }
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_held_back_by_the_throttle_goes_out_without_waiting_for_the_next_event() {
    let (core, mut rx, agent) = start("rows-throttle").await;
    let mut events = Vec::new();
    wait_done(&mut rx, &mut events).await;
    core.send_prompt(&agent, "rename", vec![]).await.unwrap();
    wait_done(&mut rx, &mut events).await;
    let ren = sent(&events, "ren");
    assert_eq!(ren[0].1, "Terminal");
    let renamed = ren
        .iter()
        .find(|(_, t, _, _)| t == "make test")
        .expect("the new title was sent");
    // The mock stays quiet for 1.5 s after the rename: the title must not wait for that.
    assert_ne!(
        renamed.3,
        ToolStatus::Completed,
        "sent before the call's next event"
    );
    assert!(renamed.0.duration_since(ren[0].0) < Duration::from_millis(1200));
    core.shutdown().await;
}
