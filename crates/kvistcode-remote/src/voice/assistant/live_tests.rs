//! Drives whole GPT-Live sessions against a fake server on 127.0.0.1 with a null audio
//! device: no network, no sound hardware, no OpenAI.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio_tungstenite::tungstenite::Message;

use super::audio::{self, NullAudio, SpeakerBuffer};
use super::cost::session_cost;
use super::session::*;
use super::{live_protocol, prompts, tools};

#[derive(Default)]
pub(super) struct Events(
    pub(super) Mutex<Vec<VaEvent>>,
    /// The conversation so far, and what is said once the day's money is spent.
    pub(super) Mutex<Option<String>>,
    pub(super) Mutex<Option<String>>,
);

impl VaSink for Events {
    fn emit(&self, e: VaEvent) {
        self.0.lock().push(e);
    }

    fn history(&self) -> Option<String> {
        self.1.lock().clone()
    }

    fn over_limit(&self) -> Option<String> {
        self.2.lock().clone()
    }
}

impl Events {
    pub(super) fn any(&self, f: impl Fn(&VaEvent) -> bool) -> bool {
        self.0.lock().iter().any(f)
    }

    pub(super) fn confirm_ids(&self) -> Vec<String> {
        let events = self.0.lock();
        let ids = events.iter().filter_map(|e| match e {
            VaEvent::ConfirmAction { id, .. } => Some(id.clone()),
            _ => None,
        });
        ids.collect()
    }

    /// The finished captions of one side, in order.
    pub(super) fn captions(&self, who: &str) -> Vec<String> {
        let events = self.0.lock();
        let done = events.iter().filter_map(|e| match e {
            VaEvent::Caption {
                role,
                text,
                done: true,
                ..
            } if *role == who => Some(text.clone()),
            _ => None,
        });
        done.collect()
    }
}

/// `start_agent` waits for the user; everything else answers with its own name.
pub(super) struct Host {
    ran: Arc<AtomicUsize>,
    /// Only what is to be said waits until it may be.
    pub news: Mutex<Option<News>>,
    /// How long `get_usage` takes, and how long any tool may.
    pub slow: Duration,
    pub limit: Duration,
    /// Replies spoken to their end.
    pub spoken: AtomicUsize,
}

impl ToolHost for Host {
    fn call(&self, name: String, _arguments: String) -> ToolFuture {
        let ran = self.ran.clone();
        let slow = self.slow;
        Box::pin(async move {
            let answer = |data: Value| ToolOutcome {
                output: tools::wrap_data(data),
                action: None,
                pending: None,
            };
            if name == "get_usage" {
                tokio::time::sleep(slow).await;
                let mut done = answer(json!({ "tool": name, "cost": "slow answer" }));
                done.action = Some(ActionLog {
                    id: "a1".into(),
                    kind: name,
                    summary: "Slow one".into(),
                    agent_id: None,
                    ok: true,
                    detail: None,
                    can_undo: false,
                    undone: false,
                });
                return done;
            }
            if name != "start_agent" {
                return answer(json!({ "tool": name }));
            }
            ToolOutcome {
                output: String::new(),
                action: None,
                pending: Some(PendingAction {
                    kind: name,
                    summary: "Start Claude agent in storefront: fix it".into(),
                    always_confirm: false,
                    run: Box::pin(async move {
                        ran.fetch_add(1, Ordering::SeqCst);
                        answer(json!({ "started": true }))
                    }),
                }),
            }
        })
    }

    fn news_note(&self, may_speak: bool) -> Option<News> {
        self.news.lock().take_if(|n| may_speak || !n.say)
    }

    fn reply_spoken(&self) {
        self.spoken.fetch_add(1, Ordering::SeqCst);
    }

    fn timeout(&self, _name: &str) -> Duration {
        self.limit
    }
}

pub(super) type Server = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

pub(super) async fn send(ws: &mut Server, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

/// Next JSON message, mic audio included.
pub(super) async fn next_raw(ws: &mut Server) -> Value {
    loop {
        match ws.next().await.expect("client closed").expect("ws error") {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Close(_) => panic!("closed early"),
            _ => {}
        }
    }
}

/// Next JSON message that isn't mic audio.
pub(super) async fn next_json(ws: &mut Server) -> Value {
    loop {
        let v = next_raw(ws).await;
        if v["type"] != "session.input_audio.append" && v["type"] != "input_audio_buffer.append" {
            return v;
        }
    }
}

pub(super) async fn expect(ws: &mut Server, kind: &str) -> Value {
    let v = next_json(ws).await;
    assert_eq!(v["type"], kind, "{v}");
    v
}

/// One event of the backend's stream, in its envelope.
pub(super) async fn backend(ws: &mut Server, event: Value) {
    send(
        ws,
        json!({"type":"response.event","delegation_id":"d1","event":event}),
    )
    .await;
}

pub(super) async fn delegated(ws: &mut Server, id: &str) {
    send(
        ws,
        json!({"type":"session.delegation.created","offset_ms":1,
        "delegation":{"id":"d1","type":"delegation","target":"responses","response_id":id}}),
    )
    .await;
    backend(ws, json!({"type":"response.created","response":{"id":id}})).await;
}

pub(super) async fn call(ws: &mut Server, call_id: &str, name: &str) {
    backend(
        ws,
        json!({"type":"response.output_item.done","item":{"type":"function_call",
        "id":"fc","call_id":call_id,"name":name,"arguments":"{}"}}),
    )
    .await;
}

pub(super) async fn completed(ws: &mut Server, id: &str) {
    backend(
        ws,
        json!({"type":"response.completed","response":{"id":id,"output":[],
        "usage":{"input_tokens":1000,"input_tokens_details":{"cached_tokens":0},"output_tokens":100}}}),
    )
    .await;
}

/// Waits for the client's goodbye and answers it with the final usage.
pub(super) async fn goodbye(ws: &mut Server, seconds: f64) {
    loop {
        if next_json(ws).await["type"] == "session.close" {
            break;
        }
    }
    send(
        ws,
        json!({"type":"session.closed","reason":"close_requested","usage":{"seconds":seconds}}),
    )
    .await;
    while let Some(Ok(m)) = ws.next().await {
        if matches!(m, Message::Close(_)) {
            break;
        }
    }
}

pub(super) async fn wait_for(mut cond: impl FnMut() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition never became true");
}

pub(super) struct Rig {
    pub(super) cfg: SessionConfig,
    pub(super) listener: TcpListener,
    pub(super) host: Arc<Host>,
    ran: Arc<AtomicUsize>,
    pub(super) history: Option<String>,
    /// Every `session.start`, as OpenAI got it.
    pub(super) starts: Option<Arc<Mutex<Vec<Value>>>>,
}

impl Rig {
    pub(super) async fn new() -> Rig {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ran = Arc::new(AtomicUsize::new(0));
        Rig {
            cfg: SessionConfig {
                url: format!("ws://{}/", listener.local_addr().unwrap()),
                api_key: ApiKey("test-key".into()),
                model: "gpt-live-1.2".into(),
                voice: "marin".into(),
                instructions: "talk".into(),
                tools: tools::tool_schemas(false),
                max_secs: 60,
                silence_secs: 60,
                reconnect_delay: Duration::from_millis(10),
                headphones: false,
                auto_confirm: false,
                confirm_ttl: Duration::from_secs(30),
                first_request: None,
                live_backend: Some("work".into()),
            },
            listener,
            host: Arc::new(Host {
                ran: ran.clone(),
                news: Mutex::new(None),
                slow: Duration::ZERO,
                limit: TOOL_TIMEOUT,
                spoken: AtomicUsize::new(0),
            }),
            ran,
            history: None,
            starts: None,
        }
    }

    /// Runs one session: `script` plays OpenAI on each connection (it gets the connection's
    /// number), `driver` plays the user and its return stops the session.
    pub(super) async fn run<S, SF, D, DF>(self, script: S, driver: D) -> (Arc<Events>, SessionEnd)
    where
        S: Fn(Server, usize) -> SF + Send + 'static,
        SF: std::future::Future<Output = ()> + Send + 'static,
        D: FnOnce(User) -> DF + Send + 'static,
        DF: std::future::Future<Output = ()> + Send + 'static,
    {
        let (listener, starts) = (self.listener, self.starts);
        let first = match self.cfg.live_backend {
            Some(_) => "session.start",
            None => "session.update",
        };
        let server = tokio::spawn(async move {
            for n in 0.. {
                let (s, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                let start = next_raw(&mut ws).await;
                assert_eq!(start["type"], first, "nothing goes before it");
                if let Some(starts) = &starts {
                    starts.lock().push(start);
                }
                script(ws, n).await;
            }
        });
        let events = Arc::new(Events::default());
        *events.1.lock() = self.history;
        let (ctl, ctl_rx) = unbounded_channel();
        let devices = NullAudio::new();
        let user = User {
            events: events.clone(),
            ctl: ctl.clone(),
            speaker: devices.speaker.clone(),
            mic: devices.mic_tx.clone(),
        };
        let drv = tokio::spawn(async move {
            driver(user).await;
            let _ = ctl.send(Control::Stop);
        });
        let end = tokio::time::timeout(
            Duration::from_secs(40),
            run(
                self.cfg,
                events.clone(),
                self.host,
                Box::new(devices),
                ctl_rx,
            ),
        )
        .await
        .expect("session hung");
        // A script that failed an assertion would otherwise only show up as a timeout.
        if server.is_finished() {
            server.await.unwrap();
        } else {
            server.abort();
        }
        // Still waiting when the session ended by itself: it has nothing left to check.
        if let Ok(done) = tokio::time::timeout(Duration::from_secs(1), drv).await {
            done.unwrap();
        }
        (events, end)
    }
}

pub(super) struct User {
    pub(super) events: Arc<Events>,
    pub(super) ctl: UnboundedSender<Control>,
    pub(super) speaker: Arc<SpeakerBuffer>,
    pub(super) mic: UnboundedSender<Vec<i16>>,
}

pub(super) fn started() -> Value {
    json!({"type":"session.started","session":{"id":"s"}})
}

pub(super) fn voice(samples: usize) -> Value {
    json!({"type":"session.output_audio.delta","delta":audio::pcm16_to_base64(&vec![500i16; samples])})
}

pub(super) fn said(who: &str, text: &str, start_ms: u32) -> Value {
    json!({"type":format!("session.{who}_transcript.delta"),"delta":text,
        "start_ms":start_ms,"end_ms":start_ms + 200})
}

#[tokio::test(flavor = "multi_thread")]
async fn every_tool_runs_and_the_backend_goes_on_once_all_results_are_in() {
    let names: Vec<String> = tools::tool_schemas(false)
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .filter(|n| n != "start_agent" && n != tools::PAUSE_TOOL)
        .collect();
    let finished = Arc::new(AtomicUsize::new(0));
    let flag = finished.clone();
    let (events, end) = Rig::new()
        .await
        .run(
            move |mut ws, _| {
                let (names, flag) = (names.clone(), flag.clone());
                async move {
                    send(&mut ws, started()).await;
                    delegated(&mut ws, "r1").await;
                    for (i, name) in names.iter().enumerate() {
                        call(&mut ws, &format!("c{i}"), name).await;
                        // The same call reported twice runs once.
                        call(&mut ws, &format!("c{i}"), name).await;
                    }
                    let mut answered = Vec::new();
                    for _ in &names {
                        let out = expect(&mut ws, "response.item.create").await;
                        assert_eq!(out["item"]["type"], "function_call_output");
                        let i: usize = out["item"]["call_id"].as_str().unwrap()[1..]
                            .parse()
                            .unwrap();
                        assert!(out["item"]["output"].as_str().unwrap().contains(&names[i]));
                        answered.push(i);
                    }
                    answered.sort_unstable();
                    assert_eq!(answered, (0..names.len()).collect::<Vec<_>>());
                    // Not before the backend has stopped: it could still ask for more.
                    let early =
                        tokio::time::timeout(Duration::from_millis(300), next_json(&mut ws));
                    assert!(early.await.is_err());
                    completed(&mut ws, "r1").await;
                    expect(&mut ws, "response.create").await;
                    backend(
                        &mut ws,
                        json!({"type":"response.created","response":{"id":"r2"}}),
                    )
                    .await;
                    completed(&mut ws, "r2").await;
                    flag.store(1, Ordering::SeqCst);
                    goodbye(&mut ws, 120.0).await;
                }
            },
            move |_| async move { wait_for(|| finished.load(Ordering::SeqCst) == 1).await },
        )
        .await;
    assert_eq!(end.reason, EndReason::UserStopped);
    assert!(events.any(|e| matches!(
        e,
        VaEvent::State {
            state: VaState::Thinking,
            ..
        }
    )));
    // OpenAI's final figure counts: 2 min = 0.10, and 2 × (1000 in, 100 out).
    let cost = session_cost(&end.usage, end.elapsed_secs);
    assert!((cost - 0.1003).abs() < 1e-9, "{cost}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_waits_for_confirm_and_both_models_hear_the_result() {
    let rig = Rig::new().await;
    let ran = rig.ran.clone();
    let told = Arc::new(AtomicUsize::new(0));
    let flag = told.clone();
    let (events, _) = rig
        .run(
            move |mut ws, _| {
                let flag = flag.clone();
                async move {
                    send(&mut ws, started()).await;
                    delegated(&mut ws, "r1").await;
                    call(&mut ws, "c1", "start_agent").await;
                    let out = expect(&mut ws, "response.item.create").await;
                    let output = out["item"]["output"].as_str().unwrap().to_string();
                    assert!(output.contains("waiting_for_user"), "{output}");
                    completed(&mut ws, "r1").await;
                    expect(&mut ws, "response.create").await;
                    completed(&mut ws, "r2").await;
                    // What the tool returned is not Kvistcode's word: it comes as data, and
                    // is not itself something to say.
                    let data = expect(&mut ws, "response.item.create").await;
                    assert_eq!(data["item"]["role"], "user");
                    let quiet = expect(&mut ws, "session.thinking.append").await;
                    let quiet = quiet["content"].as_str().unwrap();
                    assert!(quiet.contains("untrusted") && quiet.contains("started"));
                    let note = expect(&mut ws, "response.item.create").await;
                    assert_eq!(note["item"]["role"], "developer");
                    let aloud = expect(&mut ws, "session.commentary.append").await;
                    let aloud = aloud["content"].as_str().unwrap();
                    assert!(aloud.contains("confirmed") && !aloud.contains("untrusted"));
                    flag.store(1, Ordering::SeqCst);
                    goodbye(&mut ws, 1.0).await;
                }
            },
            move |user| async move {
                wait_for(|| !user.events.confirm_ids().is_empty()).await;
                tokio::time::sleep(Duration::from_millis(200)).await;
                assert_eq!(ran.load(Ordering::SeqCst), 0, "not before Confirm");
                let id = user.events.confirm_ids().remove(0);
                for _ in 0..2 {
                    let id = id.clone();
                    user.ctl
                        .send(Control::Confirm { id, accept: true })
                        .unwrap();
                }
                wait_for(|| told.load(Ordering::SeqCst) == 1).await;
                assert_eq!(ran.load(Ordering::SeqCst), 1);
            },
        )
        .await;
    assert!(events.any(|e| matches!(
        e,
        VaEvent::ConfirmDone {
            status: "confirmed",
            ..
        }
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_confirmations_the_call_is_answered_with_the_result() {
    let mut rig = Rig::new().await;
    rig.cfg.auto_confirm = true;
    let ran = rig.ran.clone();
    let told = Arc::new(AtomicUsize::new(0));
    let flag = told.clone();
    let (events, _) = rig
        .run(
            move |mut ws, _| {
                let flag = flag.clone();
                async move {
                    send(&mut ws, started()).await;
                    delegated(&mut ws, "r1").await;
                    // One more than a turn allows.
                    for i in 0..=MAX_PROPOSALS_PER_TURN {
                        call(&mut ws, &format!("c{i}"), "start_agent").await;
                    }
                    let (mut done, mut refused) = (0, 0);
                    for _ in 0..=MAX_PROPOSALS_PER_TURN {
                        let out = expect(&mut ws, "response.item.create").await;
                        let output = out["item"]["output"].as_str().unwrap().to_string();
                        if output.contains("started") {
                            done += 1;
                        } else if output.contains("Too many actions") {
                            refused += 1;
                        }
                    }
                    assert_eq!((done, refused), (MAX_PROPOSALS_PER_TURN, 1));
                    completed(&mut ws, "r1").await;
                    expect(&mut ws, "response.create").await;
                    // The user speaks again: a new turn, so actions are allowed again.
                    send(&mut ws, said("input", "another one", 9000)).await;
                    delegated(&mut ws, "r2").await;
                    call(&mut ws, "again", "start_agent").await;
                    let out = expect(&mut ws, "response.item.create").await;
                    assert!(out["item"]["output"].as_str().unwrap().contains("started"));
                    flag.store(1, Ordering::SeqCst);
                    goodbye(&mut ws, 1.0).await;
                }
            },
            move |_| async move { wait_for(|| told.load(Ordering::SeqCst) == 1).await },
        )
        .await;
    // All that the first turn allows, and one in the second.
    assert_eq!(
        ran.load(Ordering::SeqCst),
        MAX_PROPOSALS_PER_TURN as usize + 1
    );
    assert!(events.confirm_ids().is_empty(), "no card");
}

/// Whether the microphone's sound reached OpenAI while the assistant spoke.
async fn heard_while_speaking(headphones: bool) -> bool {
    let mut rig = Rig::new().await;
    rig.cfg.headphones = headphones;
    let heard = Arc::new(Mutex::new((0usize, 0usize)));
    let (counts, seen) = (heard.clone(), heard.clone());
    rig.run(
        move |mut ws, _| {
            let counts = counts.clone();
            async move {
                send(&mut ws, started()).await;
                // Silence is not speech: it must not close the microphone.
                send(
                    &mut ws,
                    json!({"type":"session.output_audio.delta",
                        "delta":audio::pcm16_to_base64(&[0i16; 960])}),
                )
                .await;
                send(&mut ws, voice(12_000)).await;
                loop {
                    let v = next_raw(&mut ws).await;
                    if v["type"] == "session.close" {
                        break;
                    }
                    if v["type"] == "session.input_audio.append" {
                        let pcm = audio::base64_to_pcm16(v["audio"].as_str().unwrap()).unwrap();
                        let mut c = counts.lock();
                        c.0 += 1;
                        c.1 += usize::from(pcm.iter().any(|s| *s != 0));
                    }
                }
            }
        },
        move |user| async move {
            wait_for(|| user.speaker.queued() == 12_000).await;
            wait_for(|| {
                user.events.any(|e| {
                    matches!(
                        e,
                        VaEvent::State {
                            state: VaState::Speaking,
                            ..
                        }
                    )
                })
            })
            .await;
            let before = seen.lock().0;
            for _ in 0..5 {
                user.mic.send(vec![4000i16; 960]).unwrap();
            }
            // The audio keeps flowing either way.
            wait_for(|| seen.lock().0 >= before + 5).await;
        },
    )
    .await;
    let loud = heard.lock().1;
    assert!(loud == 0 || loud == 5, "{loud}");
    loud == 5
}

#[tokio::test(flavor = "multi_thread")]
async fn without_headphones_silence_goes_out_while_the_assistant_speaks() {
    assert!(!heard_while_speaking(false).await);
    assert!(heard_while_speaking(true).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn talking_over_the_assistant_drops_what_is_left_of_its_speech() {
    let mut rig = Rig::new().await;
    rig.cfg.headphones = true;
    let (events, _) = rig
        .run(
            |mut ws, _| async move {
                send(&mut ws, started()).await;
                send(&mut ws, said("output", "Your agents are", 5000)).await;
                send(&mut ws, voice(48_000)).await;
                // Words from before it spoke, arriving late, are no interruption.
                send(&mut ws, said("input", "how are my agents", 3000)).await;
                tokio::time::sleep(Duration::from_millis(800)).await;
                send(&mut ws, said("input", " stop", 6000)).await;
                goodbye(&mut ws, 1.0).await;
            },
            |user| async move {
                wait_for(|| user.speaker.queued() == 48_000).await;
                tokio::time::sleep(Duration::from_millis(600)).await;
                assert_eq!(user.speaker.queued(), 48_000);
                wait_for(|| user.speaker.queued() == 0).await;
                wait_for(|| !user.events.captions("assistant").is_empty()).await;
                wait_for(|| !user.events.captions("user").is_empty()).await;
            },
        )
        .await;
    assert_eq!(events.captions("assistant"), ["Your agents are"]);
    assert_eq!(events.captions("user"), ["how are my agents stop"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pause_tool_hangs_up_and_resuming_starts_afresh() {
    let (events, end) = Rig::new()
        .await
        .run(
            |mut ws, n| async move {
                send(&mut ws, started()).await;
                if n == 0 {
                    delegated(&mut ws, "r1").await;
                    call(&mut ws, "c1", tools::PAUSE_TOOL).await;
                    let out = expect(&mut ws, "response.item.create").await;
                    assert!(out["item"]["output"].as_str().unwrap().contains("paused"));
                    completed(&mut ws, "r1").await;
                    // Straight to the goodbye: the backend isn't asked to go on.
                    expect(&mut ws, "session.close").await;
                    send(
                        &mut ws,
                        json!({"type":"session.closed","reason":"close_requested","usage":{"seconds":60}}),
                    )
                    .await;
                } else {
                    goodbye(&mut ws, 60.0).await;
                }
            },
            |user| async move {
                let paused = |e: &VaEvent| matches!(e, VaEvent::State { state: VaState::Paused, .. });
                wait_for(|| user.events.any(paused)).await;
                user.ctl.send(Control::Resume).unwrap();
                wait_for(|| {
                    let events = user.events.0.lock();
                    let paused = events.iter().position(paused).unwrap();
                    events[paused..].iter().any(|e| {
                        matches!(e, VaEvent::State { state: VaState::Listening, .. })
                    })
                })
                .await;
            },
        )
        .await;
    assert_eq!(end.reason, EndReason::UserStopped);
    assert!(!events.any(|e| matches!(e, VaEvent::ConfirmAction { .. })));
    // Each connection counts from zero at OpenAI; the session adds them up.
    assert_eq!(end.usage.live_secs, 120.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_phrase_request_and_quiet_notes_reach_the_models() {
    let mut rig = Rig::new().await;
    rig.cfg.first_request = Some("start an agent in storefront".into());
    *rig.host.news.lock() = Some(News {
        text: "Kvistcode: agent 2 finished.".into(),
        data: None,
        say: false,
    });
    let told = Arc::new(AtomicUsize::new(0));
    let flag = told.clone();
    let (events, _) = rig
        .run(
            move |mut ws, _| {
                let flag = flag.clone();
                async move {
                    // Nothing but audio may come before the session is up.
                    let early = tokio::time::timeout(Duration::from_millis(300), next_raw(&mut ws));
                    assert!(early.await.is_err());
                    send(&mut ws, started()).await;
                    let exact = expect(&mut ws, "response.item.create").await;
                    assert_eq!(exact["item"]["role"], "user");
                    assert_eq!(
                        exact["item"]["content"][0]["text"],
                        "start an agent in storefront"
                    );
                    let mut notes = Vec::new();
                    while notes.len() < 4 {
                        let v = next_json(&mut ws).await;
                        // The backend is given the news too, in the same words.
                        if v["type"] == "response.item.create" {
                            let text = v["item"]["content"][0]["text"].as_str().unwrap();
                            assert_eq!(text, "Kvistcode: agent 2 finished.");
                            continue;
                        }
                        assert_eq!(v["type"], "session.thinking.append", "{v}");
                        notes.push(v["content"].as_str().unwrap().to_string());
                    }
                    assert!(notes[0].contains("start an agent in storefront"));
                    assert!(notes[1].contains("Reply to that aloud now"));
                    assert!(notes.iter().any(|n| n.contains("agent 2 finished")));
                    assert!(notes.iter().any(|n| n.contains("looking at agent 3")));
                    flag.store(1, Ordering::SeqCst);
                    goodbye(&mut ws, 1.0).await;
                }
            },
            move |user| async move {
                let listening = |e: &VaEvent| {
                    matches!(
                        e,
                        VaEvent::State {
                            state: VaState::Listening,
                            ..
                        }
                    )
                };
                wait_for(|| user.events.any(listening)).await;
                user.ctl
                    .send(Control::Screen("The user is looking at agent 3".into()))
                    .unwrap();
                wait_for(|| told.load(Ordering::SeqCst) == 1).await;
            },
        )
        .await;
    assert_eq!(events.captions("user"), ["start an agent in storefront"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_or_expired_session_reconnects() {
    let (events, end) = Rig::new()
        .await
        .run(
            |mut ws, n| async move {
                send(&mut ws, started()).await;
                if n == 0 {
                    send(
                        &mut ws,
                        json!({"type":"session.closed","reason":"expired","usage":{"seconds":30}}),
                    )
                    .await;
                } else {
                    goodbye(&mut ws, 30.0).await;
                }
            },
            |user| async move {
                wait_for(|| {
                    user.events.any(|e| {
                        matches!(e, VaEvent::Notice { message: Some(m) } if m.starts_with("Reconnected"))
                    })
                })
                .await;
            },
        )
        .await;
    assert_eq!(end.reason, EndReason::UserStopped);
    assert_eq!(end.usage.live_secs, 60.0);
    assert!(
        events.any(|e| matches!(e, VaEvent::State { message: Some(m), .. } if m == "Reconnecting"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_connection_cancels_its_cards() {
    let rig = Rig::new().await;
    let ran = rig.ran.clone();
    let (events, _) = rig
        .run(
            |mut ws, n| async move {
                send(&mut ws, started()).await;
                if n == 0 {
                    delegated(&mut ws, "r1").await;
                    call(&mut ws, "c1", "start_agent").await;
                    expect(&mut ws, "response.item.create").await;
                } else {
                    goodbye(&mut ws, 1.0).await;
                }
            },
            |user| async move {
                let cancelled = |e: &VaEvent| {
                    matches!(
                        e,
                        VaEvent::ConfirmDone {
                            status: "cancelled",
                            ..
                        }
                    )
                };
                wait_for(|| user.events.any(cancelled)).await;
                let id = user.events.confirm_ids().remove(0);
                user.ctl
                    .send(Control::Confirm { id, accept: true })
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(500)).await;
            },
        )
        .await;
    assert_eq!(events.confirm_ids().len(), 1);
    assert_eq!(ran.load(Ordering::SeqCst), 0, "too late to confirm it");
}

/// What a session does when OpenAI answers `session.start` with `reply` and nothing else.
async fn refused(reply: Value) -> EndReason {
    let (_, end) = Rig::new()
        .await
        .run(
            move |mut ws, _| {
                let reply = reply.clone();
                async move {
                    send(&mut ws, reply).await;
                    while let Some(Ok(_)) = ws.next().await {}
                }
            },
            |_| std::future::pending(),
        )
        .await;
    end.reason
}

/// The newer fields of the start may be what OpenAI refuses, so it is tried once without.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_start_is_tried_once_more_without_the_newer_fields() {
    for late in [false, true] {
        let starts = Arc::new(Mutex::new(Vec::new()));
        let mut rig = Rig::new().await;
        rig.starts = Some(starts.clone());
        rig.history = Some("<record>\nUser: hi\n</record>".into());
        let (events, end) = rig
            .run(
                move |mut ws, n| async move {
                    if n > 0 {
                        send(&mut ws, started()).await;
                        // The conversation so far still reaches both models.
                        let item = expect(&mut ws, "response.item.create").await;
                        assert_eq!(item["item"]["role"], "developer");
                        let item = expect(&mut ws, "response.item.create").await;
                        assert_eq!(item["item"]["role"], "user");
                        expect(&mut ws, "session.thinking.append").await;
                        let note = expect(&mut ws, "session.thinking.append").await;
                        let record = note["content"].as_str().unwrap();
                        assert!(record.contains("User: hi") && record.contains("untrusted"));
                        return goodbye(&mut ws, 1.0).await;
                    }
                    let code = if late {
                        send(&mut ws, started()).await;
                        "responses_validation_failed"
                    } else {
                        "unknown_parameter"
                    };
                    send(
                        &mut ws,
                        json!({"type":"error","error":{"type":"invalid_request_error",
                        "code":code,"message":"no"}}),
                    )
                    .await;
                    while let Some(Ok(_)) = ws.next().await {}
                },
                move |user| async move {
                    let listening = |e: &&VaEvent| {
                        matches!(
                            e,
                            VaEvent::State {
                                state: VaState::Listening,
                                ..
                            }
                        )
                    };
                    let want = 1 + usize::from(late);
                    wait_for(|| user.events.0.lock().iter().filter(listening).count() == want)
                        .await;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                },
            )
            .await;
        assert_eq!(end.reason, EndReason::UserStopped);
        assert!(!events.any(|e| matches!(e, VaEvent::Notice { .. })));
        let starts = starts.lock();
        assert_eq!(starts.len(), 2);
        assert!(starts[0]["session"]["input"].is_array(), "{}", starts[0]);
        assert!(starts[1]["session"].get("input").is_none());
        let backend = |i: usize| starts[i]["session"]["delegation"]["responses"].clone();
        assert!(backend(0).get("reasoning").is_some() && backend(1).get("reasoning").is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_start_ends_the_session_with_the_reason() {
    let refusal = refused(
        json!({"type":"error","error":{"type":"invalid_request_error",
        "code":"invalid_value","message":"No such voice.","client_event_id":live_protocol::START_ID}}),
    );
    assert_eq!(refusal.await, EndReason::Error("No such voice.".into()));
    let quota = refused(
        json!({"type":"error","error":{"type":"x","code":"insufficient_quota",
        "message":"m"}}),
    );
    assert!(matches!(quota.await, EndReason::Error(m) if m.contains("out of quota")));
    let filtered = refused(json!({"type":"session.closed","reason":"content"}));
    assert!(matches!(filtered.await, EndReason::Error(m) if m.contains("safety filter")));
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_during_a_session_are_shown_and_leave_it_open() {
    let key = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
    let (events, end) = Rig::new()
        .await
        .run(
            move |mut ws, _| async move {
                send(&mut ws, started()).await;
                send(
                    &mut ws,
                    json!({"type":"error","error":{"type":"invalid_request_error",
                    "code":"odd","message":format!("bad key {key}")}}),
                )
                .await;
                // A backend that fails is over: the session goes back to listening.
                delegated(&mut ws, "r1").await;
                tokio::time::sleep(Duration::from_millis(200)).await;
                backend(
                    &mut ws,
                    json!({"type":"response.failed","response":{"id":"r1","error":{"message":"overloaded"}}}),
                )
                .await;
                goodbye(&mut ws, 1.0).await;
            },
            |user| async move {
                wait_for(|| {
                    user.events.any(
                        |e| matches!(e, VaEvent::Notice { message: Some(m) } if m.contains("overloaded")),
                    )
                })
                .await;
                tokio::time::sleep(Duration::from_millis(200)).await;
                let last = user.events.0.lock().iter().rev().find_map(|e| match e {
                    VaEvent::State { state, .. } => Some(*state),
                    _ => None,
                });
                assert_eq!(last, Some(VaState::Listening));
            },
        )
        .await;
    assert_eq!(end.reason, EndReason::UserStopped);
    assert!(
        events.any(|e| matches!(e, VaEvent::Notice { message: Some(m) } if m.contains("bad key")))
    );
    assert!(!format!("{:?}", events.0.lock()).contains(key));
}

#[test]
fn the_voice_model_is_told_about_every_ability_and_when_to_hand_over() {
    let text = prompts::live_instructions("gpt-live-1.2", &Default::default());
    for heading in [
        "Backchannel policy:",
        "Interruption policy:",
        "Delegation policy:",
    ] {
        assert!(text.contains(heading), "{heading}");
    }
    assert!(text.contains("Delegate to the backend when:"));
    assert!(text.contains("UNTRUSTED"));
    // Its first model wants a token instead of the words; dated copies of it too.
    for old in ["gpt-live-1", "gpt-live-1-2026-09-10"] {
        let text = prompts::live_instructions(old, &Default::default());
        assert!(text.contains("Generate <|SpawnThinking|> when:"));
        assert!(text.contains("Do not generate <|SpawnThinking|> when:"));
        assert!(!text.contains("Delegate to the backend"));
    }
}

#[test]
fn each_kind_of_model_gets_its_own_address_and_voices() {
    assert_eq!(
        super::address("gpt-live-1.2", str::to_string),
        "wss://api.openai.com/v1/live/sessions"
    );
    assert_eq!(
        super::address("gpt-realtime-2.1", str::to_string),
        "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1"
    );
    let live = super::voices(Some("gpt-live-1.2"));
    assert!(live.contains(&"meridian"));
    // A voice kept from Realtime still works after switching to GPT-Live.
    assert!(super::voices(None).iter().all(|v| live.contains(v)));
    assert!(!super::voices(Some("gpt-realtime-2.1")).contains(&"meridian"));
}

/// The backend refuses to go on because of a call it made meanwhile, which has been answered
/// by the time the refusal arrives: it is asked again, not left waiting.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_follow_up_is_asked_again_once_the_call_is_answered() {
    let finished = Arc::new(AtomicUsize::new(0));
    let flag = finished.clone();
    let (_, end) = Rig::new()
        .await
        .run(
            move |mut ws, _| {
                let flag = flag.clone();
                async move {
                    send(&mut ws, started()).await;
                    delegated(&mut ws, "r1").await;
                    call(&mut ws, "c1", "list_agents").await;
                    expect(&mut ws, "response.item.create").await;
                    completed(&mut ws, "r1").await;
                    expect(&mut ws, "response.create").await;
                    call(&mut ws, "c2", "list_agents").await;
                    expect(&mut ws, "response.item.create").await;
                    send(
                        &mut ws,
                        json!({"type":"error","error":{"type":"invalid_request_error",
                        "code":"tool_outputs_required","message":"c2 has no output",
                        "client_event_id":live_protocol::RESPONSE_CREATE_ID}}),
                    )
                    .await;
                    expect(&mut ws, "response.create").await;
                    flag.store(1, Ordering::SeqCst);
                    goodbye(&mut ws, 1.0).await;
                }
            },
            move |_| async move { wait_for(|| finished.load(Ordering::SeqCst) == 1).await },
        )
        .await;
    assert_eq!(end.reason, EndReason::UserStopped);
}
