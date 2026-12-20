//! `Core::unmerged_work`: what the Board and "Archive settled agents" ask before treating
//! an agent as having nothing left to ship.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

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
    common::scratch(&format!("unmerged-{name}"))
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

async fn create(core: &Core, account_id: &str, project: &Path, worktree: bool) -> Agent {
    core.create_agent(CreateAgentRequest {
        provider: Provider::Custom,
        account_id: account_id.to_string(),
        project_path: project.to_string_lossy().into_owned(),
        prompt: String::new(),
        worktree,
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
    .unwrap()
}

#[tokio::test]
async fn worktree_work_counts_until_another_branch_has_it() {
    let (core, account) = core_with_mock("flow").await;
    let project = repo("flow-project");
    let agent = create(&core, &account, &project, true).await;
    assert!(agent.worktree && agent.cwd != agent.project_path);
    let cwd = PathBuf::from(&agent.cwd);
    let branch = agent.branch.clone().expect("a worktree agent has a branch");

    // A fresh worktree has nothing of its own.
    assert_eq!(core.unmerged_work(&agent.id).await.unwrap(), None);

    // Uncommitted changes count.
    std::fs::write(cwd.join("new.txt"), "work\n").unwrap();
    let problem = core.unmerged_work(&agent.id).await.unwrap().unwrap();
    assert!(problem.contains("uncommitted change"), "{problem}");

    // So do commits that only its branch has.
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "work"]);
    let problem = core.unmerged_work(&agent.id).await.unwrap().unwrap();
    assert!(problem.contains("commit"), "{problem}");

    // Once merged, nothing is left to ship.
    git(
        &project,
        &["merge", "-q", "--no-ff", "-m", "merge", &branch],
    );
    assert_eq!(core.unmerged_work(&agent.id).await.unwrap(), None);

    assert!(core.unmerged_work("nope").await.is_err());
    core.shutdown().await;
}

#[tokio::test]
async fn an_agent_in_the_project_checkout_has_none_of_its_own() {
    let (core, account) = core_with_mock("checkout").await;
    let project = repo("checkout-project");
    let agent = create(&core, &account, &project, false).await;
    std::fs::write(project.join("dirty.txt"), "not the agent's alone\n").unwrap();
    assert_eq!(core.unmerged_work(&agent.id).await.unwrap(), None);
    core.shutdown().await;
}

#[tokio::test]
async fn a_pushed_branch_still_has_work_to_merge() {
    let (core, account) = core_with_mock("pushed").await;
    let project = repo("pushed-project");
    let remote = temp_dir("pushed-remote");
    git(&remote, &["init", "-q", "--bare"]);
    git(
        &project,
        &["remote", "add", "origin", &remote.to_string_lossy()],
    );
    let agent = create(&core, &account, &project, true).await;
    let cwd = PathBuf::from(&agent.cwd);
    let branch = agent.branch.clone().expect("a worktree agent has a branch");

    std::fs::write(cwd.join("new.txt"), "work\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "work"]);
    git(&cwd, &["push", "-q", "origin", &branch]);
    // Deleting would lose nothing now, but the work isn't merged anywhere.
    let problem = core.unmerged_work(&agent.id).await.unwrap().unwrap();
    assert!(problem.contains("commit"), "{problem}");

    // Another branch holding it (here a second remote branch) counts.
    git(
        &cwd,
        &[
            "push",
            "-q",
            "origin",
            &format!("{branch}:refs/heads/main-copy"),
        ],
    );
    assert_eq!(core.unmerged_work(&agent.id).await.unwrap(), None);
    core.shutdown().await;
}
