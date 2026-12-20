//! Worktree setup & teardown hooks end to end:
//! - Untrusted repo commands pause with `NeedsTrust` and never run silently.
//! - Modifying a repo config on disk before approval invalidates the prompt (TOCTOU guard).
//! - Approving with `trust_always` copies files, runs setup, remembers the hash, and starts the agent.
//! - Failing setup surfaces redacted output and allows retry or skip.
//! - Deleting a worktree agent runs its trusted teardown command before removal.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::worktree_hooks::{ProjectWorktreeConfig, WorktreeSetupStatus};
use kvistcode_core::*;
use tokio::sync::mpsc;

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

mod common;

fn temp_dir(name: &str) -> PathBuf {
    common::scratch(&format!("wt-hooks-{name}"))
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    git(&dir, &["init", "-q"]);
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@t.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&dir, &["config", k, v]);
    }
    std::fs::write(dir.join("README.md"), "# test\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

async fn core_with_mock(name: &str) -> (Core, String) {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py").to_string();
    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(temp_dir(&format!("{name}-data")), Arc::new(Sink(tx))).unwrap();
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![mock],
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
        .expect("system custom account");
    (core, account.id)
}

async fn wait_until<F>(timeout: Duration, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if pred() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition did not become true within {timeout:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn create_req(account_id: &str, project: &Path, prompt: &str) -> CreateAgentRequest {
    CreateAgentRequest {
        provider: Provider::Custom,
        account_id: account_id.to_string(),
        project_path: project.to_string_lossy().into_owned(),
        prompt: prompt.to_string(),
        worktree: true,
        title: None,
        group_id: None,
        permission_mode: Some("auto".into()),
        custom_agent_id: Some("mock".into()),
        model: None,
        attachments: vec![],
        config_choices: Default::default(),
        base_ref: None,
    }
}

#[tokio::test]
async fn untrusted_repo_hooks_wait_for_approval_then_run_and_teardown() {
    let (core, account_id) = core_with_mock("trust-flow").await;
    let project = repo("trust-flow");
    let markers = temp_dir("trust-markers");
    let setup_marker = markers.join("setup.txt");
    let teardown_marker = markers.join("teardown.txt");

    // Untracked local env file in main checkout.
    std::fs::write(project.join(".env"), "LOCAL_FLAG=ok\n").unwrap();
    std::fs::write(
        project.join(".kvistcode.json"),
        serde_json::json!({
            "worktree": {
                "copyFiles": [".env"],
                "setupCommand": format!("printf 'ran:%s' \"$KVISTCODE_WORKTREE_PATH\" > \"{}\"", setup_marker.display()),
                "teardownCommand": format!("printf 'bye:%s' \"$KVISTCODE_AGENT_ID\" > \"{}\"", teardown_marker.display()),
            }
        })
        .to_string(),
    )
    .unwrap();

    // 1. Creating a worktree agent must NOT run the untrusted repo command.
    let agent = core
        .create_agent(create_req(&account_id, &project, ""))
        .await
        .unwrap();
    assert!(agent.worktree);
    let setup = agent.worktree_setup.as_ref().expect("needs_trust state");
    assert_eq!(setup.status, WorktreeSetupStatus::NeedsTrust);
    assert_eq!(setup.source_path.as_deref(), Some(".kvistcode.json"));
    assert!(!setup_marker.exists(), "untrusted script must not execute");

    // 2. TOCTOU guard: if the repo config changes on disk before approval, approval refuses.
    std::fs::write(
        project.join(".kvistcode.json"),
        serde_json::json!({
            "worktree": {
                "copyFiles": [".env"],
                "setupCommand": format!("printf 'updated:%s' \"$KVISTCODE_WORKTREE_PATH\" > \"{}\"", setup_marker.display()),
                "teardownCommand": format!("printf 'bye:%s' \"$KVISTCODE_AGENT_ID\" > \"{}\"", teardown_marker.display()),
            }
        })
        .to_string(),
    )
    .unwrap();
    let err = core
        .approve_worktree_hooks(&agent.id, true)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("changed on disk"), "{err:#}");
    assert!(!setup_marker.exists());

    // 3. Approving the refreshed command runs copyFiles + setupCommand and trusts the hash.
    core.approve_worktree_hooks(&agent.id, true).await.unwrap();
    wait_until(Duration::from_secs(10), || {
        core.agent(&agent.id)
            .ok()
            .is_some_and(|a| a.worktree_setup.is_none())
    })
    .await;

    assert!(setup_marker.exists(), "setup command should have run");
    assert!(std::fs::read_to_string(&setup_marker)
        .unwrap()
        .starts_with("updated:"),);
    // A stale second Approve (or Retry) doesn't run setup again.
    std::fs::remove_file(&setup_marker).unwrap();
    let err = core
        .approve_worktree_hooks(&agent.id, true)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already answered"), "{err:#}");
    assert!(core.retry_worktree_setup(&agent.id).await.is_err());
    assert!(!setup_marker.exists());
    std::fs::write(&setup_marker, "updated:").unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(&agent.cwd).join(".env")).unwrap(),
        "LOCAL_FLAG=ok\n"
    );

    let hooks = core.get_worktree_hooks(&project.to_string_lossy()).unwrap();
    assert!(!hooks.needs_trust);
    assert!(hooks.repo.unwrap().trusted);

    // 4. Deleting the agent runs the trusted teardown command right before removing the worktree.
    core.delete_agent(&agent.id, true, true).await.unwrap();
    assert!(
        teardown_marker.exists(),
        "trusted teardown command should run before worktree removal"
    );
    assert_eq!(
        std::fs::read_to_string(&teardown_marker).unwrap(),
        format!("bye:{}", agent.id)
    );
    assert!(!Path::new(&agent.cwd).exists());

    core.shutdown().await;
}

#[tokio::test]
async fn failing_user_setup_surfaces_redacted_output_and_can_be_skipped() {
    let (core, account_id) = core_with_mock("fail-flow").await;
    let project = repo("fail-flow");
    let key = project.to_string_lossy().into_owned();

    let mut settings = core.settings().unwrap();
    settings.project_worktrees.insert(
        key.clone(),
        ProjectWorktreeConfig {
            copy_files: vec![],
            setup_command: Some(
                "echo 'boom key=sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcd' >&2; exit 7"
                    .into(),
            ),
            teardown_command: None,
        },
    );
    core.save_settings(settings).unwrap();

    let agent = core
        .create_agent(create_req(&account_id, &project, ""))
        .await
        .unwrap();

    wait_until(Duration::from_secs(10), || {
        core.agent(&agent.id).ok().is_some_and(|a| {
            a.worktree_setup
                .as_ref()
                .is_some_and(|s| s.status == WorktreeSetupStatus::Failed)
        })
    })
    .await;

    let failed = core.agent(&agent.id).unwrap();
    assert_eq!(failed.status, AgentStatus::Error);
    let wt = failed.worktree_setup.as_ref().unwrap();
    assert!(wt.error.as_deref().unwrap_or("").contains("status 7"));
    let output = wt.output.as_deref().unwrap_or("");
    assert!(output.contains("boom"));
    assert!(
        !output.contains("sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        "secret must be redacted from setup output: {output}"
    );

    // Skipping clears the failure state and lets the agent warm up cleanly.
    let skipped = core.skip_worktree_hooks(&agent.id).await.unwrap();
    assert!(skipped.worktree_setup.is_none());

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

#[tokio::test]
async fn repo_copy_files_need_approval_but_settings_copy_files_do_not() {
    let (core, account_id) = core_with_mock("copy-trust").await;
    let project = repo("copy-trust");
    let key = project.to_string_lossy().into_owned();

    // Untracked secrets in the main checkout, and a repo config (no commands) that copies them.
    std::fs::write(project.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(project.join("key.pem"), "PRIVATE\n").unwrap();
    std::fs::write(project.join("mine.txt"), "mine\n").unwrap();
    std::fs::write(
        project.join(".kvistcode.json"),
        serde_json::json!({ "worktree": { "copyFiles": [".env", "*.pem"] } }).to_string(),
    )
    .unwrap();
    let mut settings = core.settings().unwrap();
    settings.project_worktrees.insert(
        key.clone(),
        ProjectWorktreeConfig {
            copy_files: vec!["mine.txt".into()],
            setup_command: None,
            teardown_command: None,
        },
    );
    core.save_settings(settings).unwrap();
    let hooks = core.get_worktree_hooks(&key).unwrap();
    assert!(hooks.needs_trust);
    assert!(hooks.repo.as_ref().unwrap().script_hash.is_some());

    // 1. Nothing is copied until approved.
    let agent = core
        .create_agent(create_req(&account_id, &project, ""))
        .await
        .unwrap();
    let setup = agent.worktree_setup.as_ref().expect("needs_trust state");
    assert_eq!(setup.status, WorktreeSetupStatus::NeedsTrust);
    // The card shows which repo files would be copied (not the user's own patterns).
    assert_eq!(
        setup.copy_files,
        vec![".env".to_string(), "*.pem".to_string()]
    );
    let wt = PathBuf::from(&agent.cwd);
    assert!(!wt.join(".env").exists());
    assert!(!wt.join("key.pem").exists());

    // 2. Skipping copies only the user's own patterns.
    core.skip_worktree_hooks(&agent.id).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(wt.join("mine.txt")).unwrap(),
        "mine\n"
    );
    assert!(!wt.join(".env").exists());
    assert!(!wt.join("key.pem").exists());
    core.delete_agent(&agent.id, true, true).await.unwrap();

    // 3. Approving copies the repo's files and remembers the approval.
    let agent = core
        .create_agent(create_req(&account_id, &project, ""))
        .await
        .unwrap();
    assert_eq!(
        agent.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::NeedsTrust)
    );
    core.approve_worktree_hooks(&agent.id, true).await.unwrap();
    wait_until(Duration::from_secs(10), || {
        core.agent(&agent.id)
            .ok()
            .is_some_and(|a| a.worktree_setup.is_none())
    })
    .await;
    let wt = PathBuf::from(&agent.cwd);
    assert_eq!(
        std::fs::read_to_string(wt.join(".env")).unwrap(),
        "SECRET=1\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("key.pem")).unwrap(),
        "PRIVATE\n"
    );
    assert!(!core.get_worktree_hooks(&key).unwrap().needs_trust);

    // 4. A changed pattern list needs approval again.
    std::fs::write(
        project.join(".kvistcode.json"),
        serde_json::json!({ "worktree": { "copyFiles": [".env", "*.pem", "id_*"] } }).to_string(),
    )
    .unwrap();
    assert!(core.get_worktree_hooks(&key).unwrap().needs_trust);

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// A setup command that runs until `release` exists (30 s at most).
fn blocking_setup(core: &Core, project: &Path, release: &Path) {
    let mut settings = core.settings().unwrap();
    settings.project_worktrees.insert(
        project.to_string_lossy().into_owned(),
        ProjectWorktreeConfig {
            copy_files: vec![],
            setup_command: Some(format!(
                "i=0; while [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done",
                release.display()
            )),
            teardown_command: None,
        },
    );
    core.save_settings(settings).unwrap();
}

fn user_texts(core: &Core, agent_id: &str) -> Vec<String> {
    core.items(agent_id)
        .unwrap()
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::UserMessage { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

/// While setup runs, a message can't start the agent early (in a worktree that isn't
/// ready, ahead of its first message). Stopping it then keeps the first message on hold.
#[tokio::test]
async fn a_message_waits_for_setup_and_stop_keeps_the_first_one() {
    let (core, account_id) = core_with_mock("setup-stop").await;
    let project = repo("setup-stop");
    let release = temp_dir("setup-stop-release").join("go");
    blocking_setup(&core, &project, &release);
    let agent = core
        .create_agent(create_req(&account_id, &project, "first task"))
        .await
        .unwrap();
    assert_eq!(
        agent.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::Running)
    );

    let err = core
        .send_prompt(&agent.id, "second", vec![])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("still being set up"), "{err:#}");
    let err = core
        .interrupt_and_send(&agent.id, "second", vec![])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("still being set up"), "{err:#}");
    let a = core.agent(&agent.id).unwrap();
    assert!(
        !a.running,
        "the agent started before its worktree was ready"
    );
    assert!(user_texts(&core, &agent.id).is_empty());

    // Stop: the first message is kept, on hold.
    core.stop_agent(&agent.id).await.unwrap();
    let a = core.agent(&agent.id).unwrap();
    assert_eq!(a.status, AgentStatus::Stopped);
    assert!(a.queue_paused);
    assert_eq!(
        a.queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        vec!["first task"]
    );

    // Setup finishing doesn't start anything on its own.
    std::fs::write(&release, "").unwrap();
    wait_until(Duration::from_secs(20), || {
        core.agent(&agent.id)
            .ok()
            .is_some_and(|a| a.worktree_setup.is_none())
    })
    .await;
    let a = core.agent(&agent.id).unwrap();
    assert_eq!(a.status, AgentStatus::Stopped);
    assert_eq!(a.queue.len(), 1);
    assert!(user_texts(&core, &agent.id).is_empty());

    // The user sends it when ready.
    core.resume_queue(&agent.id).await.unwrap();
    assert_eq!(user_texts(&core, &agent.id), vec!["first task"]);
    assert!(core.agent(&agent.id).unwrap().queue.is_empty());

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// Quitting while setup runs keeps the first message (setup can't resume): on hold in
/// the saved queue when Kvistcode opens again.
#[tokio::test]
async fn quitting_during_setup_keeps_the_first_message() {
    let (core, account_id) = core_with_mock("setup-quit").await;
    let project = repo("setup-quit");
    let release = temp_dir("setup-quit-release").join("go");
    blocking_setup(&core, &project, &release);
    let agent = core
        .create_agent(create_req(&account_id, &project, "first task"))
        .await
        .unwrap();
    core.shutdown().await;
    let data = core.data_dir().to_path_buf();
    std::fs::write(&release, "").unwrap();
    drop(core);

    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let a = core.agent(&agent.id).unwrap();
    assert!(a.queue_paused);
    assert_eq!(
        a.queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        vec!["first task"]
    );
    assert_eq!(
        a.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::Failed)
    );
    core.shutdown().await;
}

fn queue_texts(core: &Core, agent_id: &str) -> Vec<String> {
    core.agent(agent_id)
        .unwrap()
        .queue
        .into_iter()
        .map(|q| q.text)
        .collect()
}

async fn setup_done(core: &Core, agent_id: &str) {
    wait_until(Duration::from_secs(20), || {
        core.agent(agent_id)
            .ok()
            .is_some_and(|a| a.worktree_setup.is_none())
    })
    .await;
}

/// After a stop during setup, nothing starts the agent while setup still runs: not the held
/// first message sent from the queue, nor a new one, nor a picker change. Once setup is done
/// the held message runs.
#[tokio::test]
async fn after_a_stop_during_setup_nothing_starts_the_agent_until_it_is_done() {
    let (core, account_id) = core_with_mock("setup-stop-gate").await;
    let project = repo("setup-stop-gate");
    let release = temp_dir("setup-stop-gate-release").join("go");
    blocking_setup(&core, &project, &release);
    let agent = core
        .create_agent(create_req(&account_id, &project, "first task"))
        .await
        .unwrap();
    core.stop_agent(&agent.id).await.unwrap();
    let held = core.agent(&agent.id).unwrap().queue[0].id.clone();

    let refused = [
        core.resume_queue(&agent.id).await.unwrap_err(),
        core.send_queued_now(&agent.id, &held, false)
            .await
            .unwrap_err(),
        core.send_queued_now(&agent.id, &held, true)
            .await
            .unwrap_err(),
        core.send_prompt(&agent.id, "second", vec![])
            .await
            .unwrap_err(),
        core.resume_agent(&agent.id, false).await.unwrap_err(),
        core.resume_agent(&agent.id, true).await.unwrap_err(),
        core.set_agent_config(&agent.id, "mode", "plan")
            .await
            .unwrap_err(),
    ];
    for err in refused {
        assert!(err.to_string().contains("still being set up"), "{err:#}");
    }
    let a = core.agent(&agent.id).unwrap();
    assert!(
        !a.running,
        "the agent started before its worktree was ready"
    );
    assert_eq!(a.status, AgentStatus::Stopped);
    assert!(a.queue_paused);
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);
    assert!(user_texts(&core, &agent.id).is_empty());

    std::fs::write(&release, "").unwrap();
    setup_done(&core, &agent.id).await;
    core.send_queued_now(&agent.id, &held, false).await.unwrap();
    assert_eq!(user_texts(&core, &agent.id), vec!["first task"]);

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// The Stop the composer shows during setup (it stops the turn): setup carries on, but it no
/// longer starts the agent afterwards; the first message waits on hold.
#[tokio::test]
async fn stopping_the_turn_during_setup_keeps_the_first_message_on_hold() {
    let (core, account_id) = core_with_mock("setup-cancel").await;
    let project = repo("setup-cancel");
    let release = temp_dir("setup-cancel-release").join("go");
    blocking_setup(&core, &project, &release);
    let agent = core
        .create_agent(create_req(&account_id, &project, "first task"))
        .await
        .unwrap();
    assert_eq!(agent.status, AgentStatus::Starting);

    core.cancel_turn(&agent.id).await.unwrap();
    let a = core.agent(&agent.id).unwrap();
    assert_eq!(a.status, AgentStatus::Idle);
    assert!(a.queue_paused);
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);
    assert_eq!(
        a.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::Running)
    );
    // Pressing it again changes nothing.
    core.cancel_turn(&agent.id).await.unwrap();
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);

    std::fs::write(&release, "").unwrap();
    setup_done(&core, &agent.id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let a = core.agent(&agent.id).unwrap();
    assert!(!a.running, "setup started the agent after Stop");
    assert_eq!(a.status, AgentStatus::Idle);
    assert!(user_texts(&core, &agent.id).is_empty());
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);

    core.resume_queue(&agent.id).await.unwrap();
    assert_eq!(user_texts(&core, &agent.id), vec!["first task"]);

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// After a quit during setup, the held first message can't start the agent while setup
/// stays failed; retrying setup doesn't show the agent as starting (nothing starts it), and
/// once setup is through the message runs.
#[tokio::test]
async fn after_a_restart_the_held_message_waits_for_setup() {
    let (core, account_id) = core_with_mock("setup-restart").await;
    let project = repo("setup-restart");
    let release = temp_dir("setup-restart-release").join("go");
    blocking_setup(&core, &project, &release);
    let agent = core
        .create_agent(create_req(&account_id, &project, "first task"))
        .await
        .unwrap();
    core.shutdown().await;
    let data = core.data_dir().to_path_buf();
    drop(core);

    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    let held = core.agent(&agent.id).unwrap().queue[0].id.clone();
    let refused = [
        core.resume_queue(&agent.id).await.unwrap_err(),
        core.send_queued_now(&agent.id, &held, false)
            .await
            .unwrap_err(),
        core.send_prompt(&agent.id, "second", vec![])
            .await
            .unwrap_err(),
        core.resume_agent(&agent.id, false).await.unwrap_err(),
    ];
    for err in refused {
        assert!(err.to_string().contains("setup failed"), "{err:#}");
    }
    assert!(!core.agent(&agent.id).unwrap().running);
    assert!(user_texts(&core, &agent.id).is_empty());

    std::fs::write(&release, "").unwrap();
    let retried = core.retry_worktree_setup(&agent.id).await.unwrap();
    assert_ne!(retried.status, AgentStatus::Starting);
    setup_done(&core, &agent.id).await;
    let a = core.agent(&agent.id).unwrap();
    assert_eq!(a.status, AgentStatus::Idle);
    assert!(!a.running);
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);

    core.resume_queue(&agent.id).await.unwrap();
    assert_eq!(user_texts(&core, &agent.id), vec!["first task"]);

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

fn repo_setup_needing_trust(project: &Path, marker: &Path) -> String {
    let cmd = format!("printf ran > \"{}\"", marker.display());
    std::fs::write(
        project.join(".kvistcode.json"),
        serde_json::json!({ "worktree": { "setupCommand": cmd } }).to_string(),
    )
    .unwrap();
    cmd
}

/// The held first message of an agent whose setup waits for approval can't run before it is
/// approved (setup would then run under the agent's turn and show the agent as idle while
/// it waits for a permission). Approving doesn't show the agent as starting.
#[tokio::test]
async fn a_held_message_waits_for_setup_approval() {
    let (core, account_id) = core_with_mock("setup-trust-hold").await;
    let project = repo("setup-trust-hold");
    let marker = temp_dir("setup-trust-hold-marker").join("ran");
    repo_setup_needing_trust(&project, &marker);
    let mut req = create_req(&account_id, &project, "first task");
    req.permission_mode = Some("ask".into());
    let agent = core.create_agent(req).await.unwrap();
    assert_eq!(
        agent.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::NeedsTrust)
    );
    core.stop_agent(&agent.id).await.unwrap();
    assert_eq!(queue_texts(&core, &agent.id), vec!["first task"]);

    let err = core.resume_queue(&agent.id).await.unwrap_err();
    assert!(
        err.to_string().contains("waiting for your approval"),
        "{err:#}"
    );
    assert!(!core.agent(&agent.id).unwrap().running);

    let approved = core.approve_worktree_hooks(&agent.id, false).await.unwrap();
    assert_ne!(approved.status, AgentStatus::Starting);
    setup_done(&core, &agent.id).await;
    assert!(marker.exists());
    let a = core.agent(&agent.id).unwrap();
    assert!(!a.running);
    assert_ne!(a.status, AgentStatus::Starting);

    // Sent now, it runs and waits for a permission like any turn.
    core.resume_queue(&agent.id).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id)
            .is_ok_and(|a| a.status == AgentStatus::NeedsPermission && a.pending_permissions == 1)
    })
    .await;
    assert_eq!(user_texts(&core, &agent.id), vec!["first task"]);

    core.stop_agent(&agent.id).await.unwrap();
    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// An agent that already worked while its setup waited for approval (an older Kvistcode let
/// it) keeps working, but its setup isn't approved under a running turn: that would run the
/// setup command in the worktree the agent is editing, and show the agent as idle.
#[tokio::test]
async fn setup_is_not_approved_while_the_agent_works() {
    let (core, account_id) = core_with_mock("setup-mid-turn").await;
    let project = repo("setup-mid-turn");
    let mut req = create_req(&account_id, &project, "hello");
    req.permission_mode = Some("ask".into());
    // No setup yet: the agent starts right away.
    let agent = core.create_agent(req).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id)
            .is_ok_and(|a| a.pending_permissions == 1)
    })
    .await;
    let marker = temp_dir("setup-mid-turn-marker").join("ran");
    let cmd = repo_setup_needing_trust(&project, &marker);
    let hash = core
        .get_worktree_hooks(&project.to_string_lossy())
        .unwrap()
        .repo
        .and_then(|r| r.script_hash)
        .expect("a repo config needing approval");
    core.shutdown().await;
    let data = core.data_dir().to_path_buf();
    drop(core);
    // As an older Kvistcode left it: setup waits for approval, and the agent has worked.
    {
        let conn = rusqlite::Connection::open(data.join("armada.db")).unwrap();
        let raw: String = conn
            .query_row(
                "SELECT data FROM agents WHERE id = ?1",
                rusqlite::params![agent.id],
                |r| r.get(0),
            )
            .unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        v["status"] = "idle".into();
        v["worktreeSetup"] =
            serde_json::to_value(kvistcode_core::worktree_hooks::WorktreeSetupState {
                status: WorktreeSetupStatus::NeedsTrust,
                source_path: Some(".kvistcode.json".into()),
                setup_command: Some(cmd),
                teardown_command: None,
                script_hash: Some(hash),
                error: None,
                output: None,
                copy_files: vec![],
            })
            .unwrap();
        conn.execute(
            "UPDATE agents SET data = ?2 WHERE id = ?1",
            rusqlite::params![agent.id, v.to_string()],
        )
        .unwrap();
    }

    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(data, Arc::new(Sink(tx))).unwrap();
    core.send_prompt(&agent.id, "again", vec![]).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id)
            .is_ok_and(|a| a.status == AgentStatus::NeedsPermission && a.pending_permissions == 1)
    })
    .await;

    let err = core
        .approve_worktree_hooks(&agent.id, false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("working"), "{err:#}");
    let a = core.agent(&agent.id).unwrap();
    assert_eq!(a.status, AgentStatus::NeedsPermission);
    assert_eq!(
        a.worktree_setup.as_ref().map(|s| s.status),
        Some(WorktreeSetupStatus::NeedsTrust)
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!marker.exists(), "setup ran under the agent's turn");

    core.stop_agent(&agent.id).await.unwrap();
    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}

/// The model picked when the agent was created was to be set with its first start. When that
/// start is held (Stop during setup), the model is kept and applied once the message runs.
#[tokio::test]
async fn a_held_first_message_keeps_the_model_picked_for_it() {
    let (core, account_id) = core_with_mock("setup-model").await;
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_legacy_pickers.py");
    let mut settings = core.settings().unwrap();
    settings.custom_agents.push(CustomAgent {
        id: "pickers".into(),
        name: "Pickers".into(),
        command: "python3".into(),
        args: vec![script.into()],
        env: vec![],
        color: "#aaa".into(),
        enabled: true,
    });
    core.save_settings(settings).unwrap();
    let project = repo("setup-model");
    let release = temp_dir("setup-model-release").join("go");
    blocking_setup(&core, &project, &release);
    let mut req = create_req(&account_id, &project, "first task");
    req.custom_agent_id = Some("pickers".into());
    req.model = Some("big".into());
    let agent = core.create_agent(req).await.unwrap();
    core.stop_agent(&agent.id).await.unwrap();
    assert_eq!(
        core.agent(&agent.id)
            .unwrap()
            .config_choices
            .get("model")
            .map(String::as_str),
        Some("big")
    );

    std::fs::write(&release, "").unwrap();
    setup_done(&core, &agent.id).await;
    core.resume_queue(&agent.id).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id).is_ok_and(|a| {
            a.status == AgentStatus::Idle
                && a.config_options
                    .iter()
                    .any(|o| o.id == "model" && o.current_value == "big")
        })
    })
    .await;

    core.delete_agent(&agent.id, true, true).await.unwrap();
    core.shutdown().await;
}
