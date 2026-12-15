//! Settings → Storage end to end: build folders leave an agent's worktree while its code,
//! secrets and uncommitted changes stay; agents still setting up are skipped; leftover
//! folders are found and removed, and nothing outside Kvistcode's worktrees folder can be.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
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
    let dir = common::scratch(&format!("storage-{name}"));
    git(&dir, &["init", "-q"]);
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@t.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&dir, &["config", k, v]);
    }
    std::fs::write(dir.join(".gitignore"), "target/\nnode_modules/\n.env\n").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

async fn core_with_mock(name: &str) -> (Core, String) {
    let mock = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_acp.py").to_string();
    let (tx, rx) = mpsc::unbounded_channel();
    std::mem::forget(rx);
    let core = Core::open(
        common::scratch(&format!("storage-{name}-data")),
        Arc::new(Sink(tx)),
    )
    .unwrap();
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

fn create_req(account_id: &str, project: &Path) -> CreateAgentRequest {
    CreateAgentRequest {
        provider: Provider::Custom,
        account_id: account_id.to_string(),
        project_path: project.to_string_lossy().into_owned(),
        prompt: String::new(),
        worktree: true,
        title: None,
        group_id: None,
        permission_mode: Some("auto".into()),
        custom_agent_id: Some("mock".into()),
        model: None,
        attachments: vec![],
        config_choices: Default::default(),
    }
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

/// Fills `wt` with build output and files that must survive a clean.
fn fill(wt: &Path) {
    std::fs::create_dir_all(wt.join("target/debug")).unwrap();
    std::fs::write(wt.join("target/debug/app"), vec![7u8; 64 * 1024]).unwrap();
    std::fs::create_dir_all(wt.join("node_modules/left-pad")).unwrap();
    std::fs::write(wt.join("node_modules/left-pad/index.js"), "x").unwrap();
    std::fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(wt.join("src/main.rs"), "fn main() { /* edited */ }\n").unwrap();
    // A folder named like build output but tracked by git is the user's code.
    std::fs::create_dir_all(wt.join("src/build")).unwrap();
    std::fs::write(wt.join("src/build/keep.rs"), "// mine\n").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cleaning_removes_only_ignored_build_folders() {
    let project = repo("clean");
    let (core, account_id) = core_with_mock("clean").await;
    let agent = core
        .create_agent(create_req(&account_id, &project))
        .await
        .unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&agent.id)
            .ok()
            .is_some_and(|a| a.worktree_setup.is_none() && a.status == AgentStatus::Idle)
    })
    .await;
    let wt = PathBuf::from(&agent.cwd);
    fill(&wt);
    std::fs::write(wt.join("src/build/keep.rs"), "// mine\n").unwrap();
    git(&wt, &["add", "src/build/keep.rs"]);

    let report = core.storage_report().await.unwrap();
    let row = report
        .agents
        .iter()
        .find(|a| a.agent_id == agent.id)
        .expect("the agent's worktree is listed");
    assert!(row.build_bytes >= 64 * 1024, "{row:?}");
    assert!(row.bytes >= row.build_bytes);
    assert!(report.leftovers.is_empty(), "{:?}", report.leftovers);

    // Another agent's id: nothing happens to this one.
    let none = core
        .clean_build_files(Some(vec!["someone-else".into()]))
        .await
        .unwrap();
    assert_eq!(none.cleaned, 0);
    assert!(wt.join("target").exists());

    let r = core
        .clean_build_files(Some(vec![agent.id.clone()]))
        .await
        .unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(r.freed_bytes >= 64 * 1024, "{r:?}");
    assert!(!wt.join("target").exists());
    assert!(!wt.join("node_modules").exists());
    assert_eq!(
        std::fs::read_to_string(wt.join(".env")).unwrap(),
        "SECRET=1\n"
    );
    assert!(std::fs::read_to_string(wt.join("src/main.rs"))
        .unwrap()
        .contains("edited"));
    assert!(wt.join("src/build/keep.rs").exists());

    let again = core.clean_build_files(None).await.unwrap();
    assert_eq!(again.cleaned, 0, "nothing left to remove: {again:?}");
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_still_setting_up_is_left_alone() {
    let project = repo("busy");
    // A repo command that needs approval keeps the agent in setup.
    std::fs::write(
        project.join(".kvistcode.json"),
        r#"{"worktree":{"setupCommand":"true"}}"#,
    )
    .unwrap();
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-q", "-m", "hooks"]);
    let (core, account_id) = core_with_mock("busy").await;
    let agent = core
        .create_agent(create_req(&account_id, &project))
        .await
        .unwrap();
    assert!(agent.worktree_setup.is_some(), "waits for approval");
    let wt = PathBuf::from(&agent.cwd);
    fill(&wt);

    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(wt.join("target/debug/app").exists());
    let report = core.storage_report().await.unwrap();
    assert!(report
        .agents
        .iter()
        .any(|a| a.agent_id == agent.id && a.busy));
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn leftover_folders_are_found_and_only_they_can_be_removed() {
    let project = repo("leftover");
    let (core, account_id) = core_with_mock("leftover").await;
    let agent = core
        .create_agent(create_req(&account_id, &project))
        .await
        .unwrap();
    let root = core.data_dir().join("worktrees");

    // A folder nothing uses (say, from a crash).
    let stray = root.join("stray-1234");
    std::fs::create_dir_all(stray.join("target")).unwrap();
    std::fs::write(stray.join("target/blob"), vec![1u8; 32 * 1024]).unwrap();
    // A git worktree whose agent is gone: removed through git, its branch kept.
    let orphan = root.join("orphan-5678");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "kvistcode/orphan",
            &orphan.to_string_lossy(),
        ],
    );

    let report = core.storage_report().await.unwrap();
    let paths: Vec<PathBuf> = report
        .leftovers
        .iter()
        .map(|l| PathBuf::from(&l.path))
        .collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.iter().all(|p| p.starts_with(&root)), "{paths:?}");

    // Refused: the agent's own worktree, anything outside the worktrees folder, a missing one.
    let own = core.remove_leftover_worktree(&agent.cwd).await.unwrap_err();
    assert!(own.to_string().contains("still uses"), "{own:#}");
    let outside = core
        .remove_leftover_worktree(&project.to_string_lossy())
        .await
        .unwrap_err();
    assert!(
        outside.to_string().contains("worktrees folder"),
        "{outside:#}"
    );
    let nested = core
        .remove_leftover_worktree(&stray.join("target").to_string_lossy())
        .await
        .unwrap_err();
    assert!(
        nested.to_string().contains("worktrees folder"),
        "{nested:#}"
    );
    assert!(project.join("src/main.rs").exists());

    let freed = core
        .remove_leftover_worktree(&stray.to_string_lossy())
        .await
        .unwrap();
    assert!(freed >= 32 * 1024);
    assert!(!stray.exists());

    core.remove_leftover_worktree(&orphan.to_string_lossy())
        .await
        .unwrap();
    assert!(!orphan.exists());
    let out = Command::new("git")
        .args(["branch", "--list", "kvistcode/orphan"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("kvistcode/orphan"),
        "the branch is kept"
    );
    assert!(core.storage_report().await.unwrap().leftovers.is_empty());
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

#[test]
fn old_settings_get_storage_defaults() {
    common::keep_off_the_real_keychain();
    let s: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
    assert!(s.storage.auto_clean);
    assert_eq!(s.storage.clean_after_days, 7);
    assert!(s.storage.low_disk_warning);
}
