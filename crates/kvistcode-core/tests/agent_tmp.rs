//! Agents' temp folders end to end: an agent's process is pointed at a private folder in
//! Kvistcode's data folder, which "Clear temp files" leaves alone while the agent runs, and
//! which goes with the agent when it is deleted.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::*;

mod common;

struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _: KvistcodeEvent) {}
}

async fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut pred: F) {
    let deadline = tokio::time::Instant::now() + timeout;
    while !pred() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition did not become true within {timeout:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn read_env(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_gets_its_own_temp_folder_and_it_is_cleaned_up() {
    let root = common::scratch("agent-tmp");
    // A folder set by whoever runs the tests (an agent shell has one) is kept on purpose; this
    // test is about the folder Kvistcode makes. The only test in this binary, so this is safe.
    std::env::remove_var("CLAUDE_CODE_TMPDIR");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let env_log = root.join("env.json");
    let data = root.join("data");
    let core = Core::open(data.clone(), Arc::new(Quiet)).unwrap();
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py").to_string();
    let mut settings = core.settings().unwrap();
    settings.custom_agents = vec![CustomAgent {
        id: "mock".into(),
        name: "Mock".into(),
        command: "python3".into(),
        args: vec![mock],
        env: vec![KeyValue {
            name: "MOCK_ENV_LOG".into(),
            value: env_log.to_string_lossy().into_owned(),
        }],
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
    let agent = core
        .create_agent(CreateAgentRequest {
            provider: Provider::Custom,
            account_id: account.id.clone(),
            project_path: project.to_string_lossy().into_owned(),
            prompt: String::new(),
            worktree: false,
            title: None,
            group_id: None,
            permission_mode: Some("auto".into()),
            custom_agent_id: Some("mock".into()),
            model: None,
            attachments: vec![],
            config_choices: Default::default(),
            base_ref: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(15), || {
        env_log.exists() && core.agent(&agent.id).is_ok_and(|a| a.running)
    })
    .await;
    let env = read_env(&env_log);

    if cfg!(target_os = "macos") {
        // The system keeps temp files per user on disk there: nothing is changed.
        assert!(env["CLAUDE_CODE_TMPDIR"].is_null(), "{env}");
        core.delete_agent(&agent.id, false, true).await.unwrap();
        return;
    }

    let folder = data.join("tmp").join(&agent.id.replace('-', "")[..8]);
    assert_eq!(
        env["CLAUDE_CODE_TMPDIR"].as_str().map(PathBuf::from),
        Some(folder.clone()),
        "{env}"
    );
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // A TMPDIR of the user's own (tests run with a private one) is kept; otherwise the
    // agent's folder is TMPDIR when its path is short enough for sockets in it.
    let inherited = std::env::var("TMPDIR").ok().filter(|v| !v.is_empty());
    let own = inherited
        .as_deref()
        .is_some_and(|v| v != "/tmp" && v != "/tmp/");
    let expected = if !own && folder.as_os_str().len() <= 70 {
        Some(folder.to_string_lossy().into_owned())
    } else {
        inherited
    };
    assert_eq!(env["TMPDIR"].as_str(), expected.as_deref(), "{env}");

    // While the agent runs, its temp files stay.
    std::fs::create_dir_all(folder.join("claude-1000")).unwrap();
    std::fs::write(folder.join("claude-1000/task.out"), "output").unwrap();
    let r = core.clear_temp_files().await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(folder.join("claude-1000/task.out").exists());
    let report = core.storage_report().await.unwrap();
    assert!(report.temp_bytes > 0, "{}", report.temp_bytes);
    assert!(report
        .data
        .iter()
        .any(|p| p.label == "Temp files" && p.bytes == report.temp_bytes));

    // Stopped, they can go; the folder itself stays for its next start.
    core.stop_agent(&agent.id).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id).is_ok_and(|a| !a.running)
    })
    .await;
    let r = core.clear_temp_files().await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (1, 0), "{r:?}");
    assert!(r.freed_bytes > 0);
    assert!(!folder.join("claude-1000").exists());
    assert!(folder.is_dir());

    // Deleting the agent removes its folder.
    std::fs::write(folder.join("left.txt"), "x").unwrap();
    core.delete_agent(&agent.id, false, true).await.unwrap();
    wait_until(Duration::from_secs(5), || !folder.exists()).await;
}
