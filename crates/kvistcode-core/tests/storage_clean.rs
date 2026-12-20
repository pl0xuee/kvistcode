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
        base_ref: None,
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

/// A hand-off agent works in the source agent's worktree (without a worktree of its own).
/// The folder is one worktree used by both: never cleaned while either works, not on
/// archiving one while the other is still around, and never a "leftover".
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_shared_after_a_hand_off_counts_both_agents() {
    let project = repo("handoff");
    let (core, account_id) = core_with_mock("handoff").await;
    let a = core
        .create_agent(create_req(&account_id, &project))
        .await
        .unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&a.id)
            .ok()
            .is_some_and(|x| x.worktree_setup.is_none() && x.status == AgentStatus::Idle)
    })
    .await;
    let wt = PathBuf::from(&a.cwd);
    fill(&wt);
    // The second agent's first turn waits on a permission request: it is working.
    let mut settings = core.settings().unwrap();
    settings.default_permission_mode = "ask".into();
    core.save_settings(settings).unwrap();
    let b = core
        .handoff_agent(
            &a.id,
            Provider::Custom,
            &account_id,
            "carry on",
            Some("mock"),
        )
        .await
        .unwrap();
    assert_eq!(b.cwd, a.cwd);
    assert!(!b.worktree);
    wait_until(Duration::from_secs(15), || {
        core.agent(&b.id)
            .is_ok_and(|x| x.status == AgentStatus::NeedsPermission)
    })
    .await;

    let r = core
        .clean_build_files(Some(vec![a.id.clone()]))
        .await
        .unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(wt.join("target/debug/app").exists());
    let report = core.storage_report().await.unwrap();
    let rows: Vec<_> = report.agents.iter().filter(|x| x.path == a.cwd).collect();
    assert_eq!(rows.len(), 1, "one row per folder: {:?}", report.agents);
    assert!(rows[0].busy, "{:?}", rows[0]);
    assert!(report.leftovers.is_empty(), "{:?}", report.leftovers);

    // Archiving the first agent leaves the folder alone: the other one still uses it.
    core.cancel_turn(&b.id).await.unwrap();
    wait_until(Duration::from_secs(15), || {
        core.agent(&b.id).is_ok_and(|x| !x.status.is_busy())
    })
    .await;
    core.archive_agent(&a.id, true).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(wt.join("target/debug/app").exists());

    // The first agent goes; the worktree stays for the second, which isn't a leftover.
    core.delete_agent(&a.id, true, true).await.unwrap();
    assert!(wt.join("src/main.rs").exists());
    let report = core.storage_report().await.unwrap();
    assert!(report.leftovers.is_empty(), "{:?}", report.leftovers);
    assert!(
        report.agents.iter().any(|x| x.agent_id == b.id),
        "{:?}",
        report.agents
    );
    let err = core.remove_leftover_worktree(&a.cwd).await.unwrap_err();
    assert!(err.to_string().contains("still uses"), "{err:#}");

    // Idle, it is cleaned like any other.
    let r = core
        .clean_build_files(Some(vec![b.id.clone()]))
        .await
        .unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(!wt.join("target").exists());
    assert!(wt.join("src/main.rs").exists());
    core.delete_agent(&b.id, true, true).await.unwrap();
}

/// An agent working in a sub-folder of its worktree (a project inside a monorepo) still
/// owns the worktree when that sub-folder is gone for a while (a branch without it).
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_whose_agent_folder_is_missing_is_not_a_leftover() {
    let project = repo("subdir");
    std::fs::create_dir_all(project.join("apps/web")).unwrap();
    std::fs::write(project.join("apps/web/index.ts"), "export {}\n").unwrap();
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-q", "-m", "web"]);
    let (core, account_id) = core_with_mock("subdir").await;
    let agent = core
        .create_agent(create_req(&account_id, &project.join("apps/web")))
        .await
        .unwrap();
    let cwd = PathBuf::from(&agent.cwd);
    assert!(cwd.ends_with("apps/web"), "{cwd:?}");
    let top = cwd.parent().unwrap().parent().unwrap().to_path_buf();
    std::fs::write(top.join("notes.txt"), "uncommitted\n").unwrap();
    std::fs::remove_dir_all(&cwd).unwrap();

    let report = core.storage_report().await.unwrap();
    assert!(report.leftovers.is_empty(), "{:?}", report.leftovers);
    let err = core
        .remove_leftover_worktree(&top.to_string_lossy())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("still uses"), "{err:#}");
    assert_eq!(
        std::fs::read_to_string(top.join("notes.txt")).unwrap(),
        "uncommitted\n"
    );
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

/// A terminal open in an agent's folder (say, running a dev server) keeps its build output,
/// whatever the agent itself is doing.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_held_by_a_terminal_is_left_alone() {
    let project = repo("held");
    let (core, account_id) = core_with_mock("held").await;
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
    let hold = core.hold_folder(&wt);
    let second = core.hold_folder(&wt.join("src"));
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(wt.join("target/debug/app").exists());
    let report = core.storage_report().await.unwrap();
    assert!(report
        .agents
        .iter()
        .any(|a| a.agent_id == agent.id && a.busy));
    drop(hold);
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 0, "still held: {r:?}");
    drop(second);
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(!wt.join("target").exists());
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

/// A dev server the agent left running in the background keeps the build output, also once
/// the agent is archived (archiving doesn't stop it). It can go once the server has ended.
#[tokio::test(flavor = "multi_thread")]
async fn archiving_an_agent_whose_dev_server_runs_keeps_its_build_output() {
    let project = repo("devserver");
    let (core, account_id) = core_with_mock("devserver").await;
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
    let tasks = common::scratch("storage-devserver-tasks").join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let output = tasks.join("bdev1.output");
    std::fs::write(&output, "> vite\n  ready in 300 ms\n").unwrap();
    core.send_prompt(
        &agent.id,
        &format!("BACKGROUND {}", output.display()),
        vec![],
    )
    .await
    .unwrap();
    wait_until(Duration::from_secs(15), || {
        core.background_tasks(&agent.id)
            .is_ok_and(|t| t.commands == 1)
            && core
                .agent(&agent.id)
                .is_ok_and(|a| a.status == AgentStatus::Idle)
    })
    .await;

    core.archive_agent(&agent.id, true).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(wt.join("target/debug/app").exists(), "removed on archive");
    let report = core.storage_report().await.unwrap();
    assert!(
        report
            .agents
            .iter()
            .any(|a| a.agent_id == agent.id && a.busy),
        "{:?}",
        report.agents
    );
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");
    assert!(wt.join("node_modules/left-pad/index.js").exists());

    // The server ended: now it goes.
    std::fs::write(&output, "> vite\n[exited with code 0]\n").unwrap();
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(!wt.join("target").exists());
    assert!(wt.join("src/main.rs").exists());
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

/// A worktree still being made for a new agent (`git worktree add` takes a while in a big
/// repository) is no leftover and can't be removed as one.
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_being_made_is_not_a_leftover() {
    let (core, _) = core_with_mock("making").await;
    let root = core.data_dir().join("worktrees");
    let making = root.join("repo-12345678");
    std::fs::create_dir_all(making.join("src")).unwrap();
    let hold = core.hold_folder(&making);
    let report = core.storage_report().await.unwrap();
    assert!(report.leftovers.is_empty(), "{:?}", report.leftovers);
    let err = core
        .remove_leftover_worktree(&making.to_string_lossy())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("still uses"), "{err:#}");
    assert!(making.join("src").exists());
    drop(hold);
    let report = core.storage_report().await.unwrap();
    assert_eq!(report.leftovers.len(), 1, "{:?}", report.leftovers);
}

/// A worktree whose `.git` file is gone isn't cleaned by the rules of some repository further
/// up (git would look there for them).
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_without_its_git_file_is_not_cleaned() {
    let project = repo("nogit");
    let (core, account_id) = core_with_mock("nogit").await;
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
    // A repository further up (say, dotfiles in the home folder) that ignores `target/`.
    let above = core.data_dir();
    git(above, &["init", "-q"]);
    std::fs::write(above.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    let git_file = std::fs::read(wt.join(".git")).unwrap();
    std::fs::remove_file(wt.join(".git")).unwrap();
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 0, "{r:?}");
    assert!(wt.join("target/debug/app").exists());
    let report = core.storage_report().await.unwrap();
    let row = report
        .agents
        .iter()
        .find(|a| a.agent_id == agent.id)
        .expect("listed");
    assert_eq!(row.build_bytes, 0, "{row:?}");
    std::fs::write(wt.join(".git"), git_file).unwrap();
    core.delete_agent(&agent.id, true, true).await.unwrap();
}

/// A leftover folder without a `.git` of its own counts as holding unsaved work, also when a
/// repository further up (dotfiles in the home folder) ignores it and so reports nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_leftover_without_git_counts_as_unsaved() {
    let (core, _) = core_with_mock("leftover-nogit").await;
    let above = core.data_dir();
    git(above, &["init", "-q"]);
    std::fs::write(above.join(".gitignore"), "*\n").unwrap();
    let stray = above.join("worktrees").join("stray-9999");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("notes.md"), "mine\n").unwrap();
    let report = core.storage_report().await.unwrap();
    assert_eq!(report.leftovers.len(), 1, "{:?}", report.leftovers);
    assert!(report.leftovers[0].has_changes, "{:?}", report.leftovers);
}

/// A dev server keeps the build output however much the agent did after starting it (more
/// than the agent list looks back over).
#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_started_long_before_keeps_its_build_output() {
    let project = repo("devserver-old");
    let (core, account_id) = core_with_mock("devserver-old").await;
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
    let tasks = common::scratch("storage-devserver-old-tasks").join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let output = tasks.join("bdev1.output");
    std::fs::write(&output, "> vite\n  ready in 300 ms\n").unwrap();
    core.send_prompt(
        &agent.id,
        &format!("BACKGROUND {}", output.display()),
        vec![],
    )
    .await
    .unwrap();
    wait_until(Duration::from_secs(15), || {
        core.background_tasks(&agent.id)
            .is_ok_and(|t| t.commands == 1)
            && core
                .agent(&agent.id)
                .is_ok_and(|a| a.status == AgentStatus::Idle)
    })
    .await;
    core.send_prompt(&agent.id, "BUSYWORK 400", vec![])
        .await
        .unwrap();
    // So much later that the agent list no longer sees the server.
    wait_until(Duration::from_secs(30), || {
        core.background_tasks(&agent.id)
            .is_ok_and(|t| t.commands == 0)
            && core
                .agent(&agent.id)
                .is_ok_and(|a| a.status == AgentStatus::Idle)
    })
    .await;

    core.archive_agent(&agent.id, true).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(wt.join("target/debug/app").exists(), "removed on archive");
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!((r.cleaned, r.skipped_busy), (0, 1), "{r:?}");

    std::fs::write(&output, "> vite\n[exited with code 0]\n").unwrap();
    let r = core.clean_build_files(None).await.unwrap();
    assert_eq!(r.cleaned, 1, "{r:?}");
    assert!(wt.join("src/main.rs").exists());
    core.delete_agent(&agent.id, true, true).await.unwrap();
}
