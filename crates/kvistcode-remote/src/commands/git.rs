//! Chunk B: an agent's changes. Diffs, checkpoints, commit / merge / ship / discard,
//! reverting and re-applying patches, base branch status and pushes.

use std::collections::VecDeque;

use anyhow::Result;
use kvistcode_core::checkpoints::{CheckpointList, RestorePreview, RestoreResult, TurnDiff};
use kvistcode_core::{Core, KvistcodeEvent};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::git_review::{self, AgentDiff, BaseBranchStatus, BaseDrift, CommitSummary};
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, DeviceLevel, Served};
use crate::invoke::{DeviceLevel::Phone, UNIT};
use crate::ops::{
    commit_excluding_impl, lock_idle_agent, secret_files_impl, ship_excluding_impl, ShipResult,
};

/// What the agent changed: every changed file, and the patch (capped at
/// [`git_review::MAX_PATCH_BYTES`]).
pub async fn get_diff(core: &Core, agent_id: &str) -> Result<AgentDiff> {
    let agent = core.agent(agent_id)?;
    git_review::get_diff(&agent).await
}

/// The unified diff of one turn (its checkpoint to the next one, or to the current files).
pub async fn turn_diff(core: &Core, agent_id: &str, checkpoint_id: &str) -> Result<TurnDiff> {
    core.turn_diff(agent_id, checkpoint_id).await
}

pub async fn list_checkpoints(core: &Core, agent_id: &str) -> Result<CheckpointList> {
    core.list_checkpoints(agent_id).await
}

pub async fn preview_checkpoint(
    core: &Core,
    agent_id: &str,
    checkpoint_id: &str,
) -> Result<RestorePreview> {
    core.preview_checkpoint(agent_id, checkpoint_id).await
}

/// Restores the agent's files to a checkpoint. Also used to undo a restore (restore
/// the `safety_id` it returned).
pub async fn restore_checkpoint(
    core: &Core,
    agent_id: &str,
    checkpoint_id: &str,
) -> Result<RestoreResult> {
    let (_guard, _agent) = lock_idle_agent(core, agent_id, "restoring its files")?;
    core.restore_checkpoint(agent_id, checkpoint_id).await
}

/// New files a commit would add whose names look like secrets (`.env`, `*.pem`, …),
/// so the UI can ask before committing them.
pub async fn secret_looking_files(core: &Core, agent_id: &str) -> Result<Vec<String>> {
    secret_files_impl(core, agent_id).await
}

/// Returns a [`CommitSummary`] (`{hash, files, leftUncommitted, skipped, message}`).
pub async fn commit_agent(
    core: &Core,
    agent_id: &str,
    message: &str,
    exclude: Option<Vec<String>>,
) -> Result<CommitSummary> {
    commit_excluding_impl(core, agent_id, message, &exclude.unwrap_or_default()).await
}

/// Merges the agent's branch into its base branch (same lock and checks as commit).
pub async fn merge_agent(core: &Core, agent_id: &str) -> Result<String> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "merging")?;
    let merged = git_review::merge(&agent).await?;
    core.mark_merged(agent_id);
    Ok(merged)
}

/// "Commit & merge". See [`ShipResult`] for the partial-failure contract.
pub async fn ship_agent(
    core: &Core,
    agent_id: &str,
    message: &str,
    exclude: Option<Vec<String>>,
) -> Result<ShipResult> {
    ship_excluding_impl(core, agent_id, message, &exclude.unwrap_or_default()).await
}

/// Deletes the agent with its worktree, uncommitted and unmerged changes included: the
/// user confirmed discarding them.
pub async fn discard_worktree(core: &Core, agent_id: &str) -> Result<()> {
    core.delete_agent(agent_id, true, true).await
}

/// Reverts a file's or a hunk's changes (a slice of the agent's diff patch).
pub async fn revert_patch(core: &Core, agent_id: &str, patch: &str) -> Result<()> {
    revert(core, agent_id, patch, false).await
}

/// Undo of a revert: applies the same slice forward again.
pub async fn apply_patch(core: &Core, agent_id: &str, patch: &str) -> Result<()> {
    reapply(core, agent_id, patch, false).await
}

/// Upstream state of the agent's base branch (no network).
pub async fn base_branch_status(core: &Core, agent_id: &str) -> Result<BaseBranchStatus> {
    let agent = core.agent(agent_id)?;
    git_review::base_branch_status(&agent).await
}

/// How far the agent's base branch has moved on, and whether the agent's branch still
/// merges into it cleanly (a dry run). For when the diff or PR status refreshes.
pub async fn base_drift(core: &Core, agent_id: &str) -> Result<Option<BaseDrift>> {
    let agent = core.agent(agent_id)?;
    git_review::base_drift(&agent).await
}

/// How many agents' git checks run at once in [`agents_with_unmerged_work`].
const UNMERGED_CHECKS_AT_ONCE: usize = 4;

/// Of `agent_ids`, the agents in a worktree of their own with work that is nowhere else yet:
/// uncommitted changes, or commits no other branch contains (the branch's own copy on a remote
/// doesn't count, so pushed work still has to be merged). When git can't tell, the agent
/// counts as having some. Unknown ids are left out. For the Board and "Archive settled agents".
pub async fn agents_with_unmerged_work(core: &Core, agent_ids: &[String]) -> Result<Vec<String>> {
    use futures_util::stream::{self, StreamExt};
    let found: Vec<Option<String>> = stream::iter(agent_ids.iter().cloned())
        .map(|id| async move { matches!(core.unmerged_work(&id).await, Ok(Some(_))).then_some(id) })
        .buffered(UNMERGED_CHECKS_AT_ONCE)
        .collect()
        .await;
    Ok(found.into_iter().flatten().collect())
}

/// "Update branch": merges the latest base branch into the agent's branch. None when the
/// agent has uncommitted work (ask the agent to merge instead).
pub async fn update_from_base(core: &Core, agent_id: &str) -> Result<Option<String>> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "updating its branch")?;
    git_review::update_from_base(&agent).await
}

/// Pushes the agent's base branch to its upstream (never forced).
pub async fn push_base_branch(core: &Core, agent_id: &str) -> Result<BaseBranchStatus> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "pushing")?;
    git_review::push_base_branch(&agent).await
}

/// Pushes the agent's current branch to its remote (never forced).
pub async fn push_agent_branch(core: &Core, agent_id: &str) -> Result<String> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "pushing")?;
    crate::github::push_agent(&agent).await
}

// ---- reverting and putting back slices of a diff -------------------------------------

/// The last reverts (a hash of agent and patch), so a device that may only take back the
/// agent's own changes can still undo one of them.
static REVERTED: parking_lot::Mutex<VecDeque<Vec<u8>>> = parking_lot::Mutex::new(VecDeque::new());

/// How many reverts stay undoable that way.
const UNDOABLE_REVERTS: usize = 64;

fn revert_key(agent_id: &str, patch: &str) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(agent_id.as_bytes());
    hash.update([0]);
    hash.update(patch.as_bytes());
    hash.finalize().to_vec()
}

/// `only_from_diff`: refuse a patch that isn't a slice of the agent's current diff, so the
/// revert can only put back what the files were before the agent changed them.
async fn revert(core: &Core, agent_id: &str, patch: &str, only_from_diff: bool) -> Result<()> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "reverting changes")?;
    if only_from_diff {
        let diff = git_review::get_diff(&agent).await?;
        if !is_slice_of(&diff.patch, patch) {
            anyhow::bail!("Couldn't find that change in the current diff. Refresh and try again.");
        }
    }
    git_review::revert_patch(&agent, patch).await?;
    let mut reverted = REVERTED.lock();
    if reverted.len() >= UNDOABLE_REVERTS {
        reverted.pop_front();
    }
    reverted.push_back(revert_key(agent_id, patch));
    Ok(())
}

/// `only_undo`: refuse a patch that isn't one this process just reverted for the agent.
async fn reapply(core: &Core, agent_id: &str, patch: &str, only_undo: bool) -> Result<()> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "restoring changes")?;
    let key = revert_key(agent_id, patch);
    if only_undo && !REVERTED.lock().contains(&key) {
        anyhow::bail!("That revert can't be undone any more.");
    }
    git_review::reapply_patch(&agent, patch).await?;
    REVERTED.lock().retain(|k| *k != key);
    Ok(())
}

/// Whether `patch` (one file's section of a diff, or its header plus some of its hunks, as
/// the review screen cuts them) is made of pieces of that file's section in `diff`.
fn is_slice_of(diff: &str, patch: &str) -> bool {
    if !patch.starts_with("diff --git ") {
        return false;
    }
    let (header, rest) = match patch.find("\n@@ ") {
        Some(at) => patch.split_at(at + 1),
        None => (patch, ""),
    };
    let mut hunks = Vec::new();
    let mut rest = rest;
    while !rest.is_empty() {
        let end = rest.find("\n@@ ").map_or(rest.len(), |at| at + 1);
        hunks.push(&rest[..end]);
        rest = &rest[end..];
    }
    // The UI ends every slice with a newline; the last file of a patch may have none.
    let within = |text: &str, piece: &str| {
        text.contains(piece) || piece.strip_suffix('\n').is_some_and(|p| text.ends_with(p))
    };
    let head = header.strip_suffix('\n').unwrap_or(header);
    diff.match_indices(head)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || diff[..at].ends_with('\n'))
        .any(|at| {
            // The file's section: from its `diff --git` line to the next one.
            let section = &diff[at..];
            let end = section[1..]
                .find("\ndiff --git ")
                .map_or(section.len(), |e| e + 2);
            // The header must be whole lines of it, the hunks pieces of the rest. A header
            // that runs on into the next file's section isn't one.
            let Some(body) = section.get(head.len()..end) else {
                return false;
            };
            (body.is_empty() || body.starts_with('\n')) && hunks.iter().all(|h| within(body, h))
        })
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
/// Everything here is what the phone app may do already (commit, ship, delete an agent with
/// its worktree) or only reads; a phone device may revert only the agent's own changes.
pub(crate) const SERVED: Served = &[
    ("get_diff", Phone),
    ("turn_diff", Phone),
    ("list_checkpoints", Phone),
    ("preview_checkpoint", Phone),
    ("restore_checkpoint", Phone),
    ("secret_looking_files", Phone),
    ("commit_agent", Phone),
    ("merge_agent", Phone),
    ("ship_agent", Phone),
    ("discard_worktree", Phone),
    ("revert_patch", Phone),
    ("apply_patch", Phone),
    ("base_branch_status", Phone),
    ("base_drift", Phone),
    ("agents_with_unmerged_work", Phone),
    ("update_from_base", Phone),
    ("push_base_branch", Phone),
    ("push_agent_branch", Phone),
];

/// The served commands that may carry pictures (the large body limit). The patches here
/// are as large as a file's section of the diff, so they get the large limit too.
pub(crate) const UPLOADS: &[&str] = &["revert_patch", "apply_patch"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointArgs {
    agent_id: String,
    checkpoint_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitArgs {
    agent_id: String,
    message: String,
    exclude: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdsArgs {
    agent_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchArgs {
    agent_id: String,
    patch: String,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function. Patches keep the
/// desktop's caps (8 MB for an agent's diff, 4 MB for a turn's), not the phone app's 1 MB:
/// the desktop view shows them the same way, and the answer is gzipped.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    // A full device may write any file (like the window); a phone one only takes back
    // what the agent changed, and puts back what it took.
    let checked = call.level != DeviceLevel::Full;
    match command {
        "get_diff" => {
            let a: AgentArg = args(a)?;
            to_json(get_diff(&core, &a.agent_id).await?)
        }
        "turn_diff" => {
            let a: CheckpointArgs = args(a)?;
            to_json(turn_diff(&core, &a.agent_id, &a.checkpoint_id).await?)
        }
        "list_checkpoints" => {
            let a: AgentArg = args(a)?;
            to_json(list_checkpoints(&core, &a.agent_id).await?)
        }
        "preview_checkpoint" => {
            let a: CheckpointArgs = args(a)?;
            to_json(preview_checkpoint(&core, &a.agent_id, &a.checkpoint_id).await?)
        }
        "restore_checkpoint" => {
            let a: CheckpointArgs = args(a)?;
            to_json(restore_checkpoint(&core, &a.agent_id, &a.checkpoint_id).await?)
        }
        "secret_looking_files" => {
            let a: AgentArg = args(a)?;
            to_json(secret_looking_files(&core, &a.agent_id).await?)
        }
        "commit_agent" => {
            let a: CommitArgs = args(a)?;
            to_json(commit_agent(&core, &a.agent_id, &a.message, a.exclude).await?)
        }
        "merge_agent" => {
            let a: AgentArg = args(a)?;
            to_json(merge_agent(&core, &a.agent_id).await?)
        }
        "ship_agent" => {
            let a: CommitArgs = args(a)?;
            to_json(ship_agent(&core, &a.agent_id, &a.message, a.exclude).await?)
        }
        "discard_worktree" => {
            let a: AgentArg = args(a)?;
            discard_worktree(&core, &a.agent_id).await?;
            Ok(UNIT)
        }
        "revert_patch" => {
            let a: PatchArgs = args(a)?;
            revert(&core, &a.agent_id, &a.patch, checked).await?;
            Ok(UNIT)
        }
        "apply_patch" => {
            let a: PatchArgs = args(a)?;
            reapply(&core, &a.agent_id, &a.patch, checked).await?;
            Ok(UNIT)
        }
        "base_branch_status" => {
            let a: AgentArg = args(a)?;
            to_json(base_branch_status(&core, &a.agent_id).await?)
        }
        "base_drift" => {
            let a: AgentArg = args(a)?;
            to_json(base_drift(&core, &a.agent_id).await?)
        }
        "agents_with_unmerged_work" => {
            let a: AgentIdsArgs = args(a)?;
            to_json(agents_with_unmerged_work(&core, &a.agent_ids).await?)
        }
        "update_from_base" => {
            let a: AgentArg = args(a)?;
            to_json(update_from_base(&core, &a.agent_id).await?)
        }
        "push_base_branch" => {
            let a: AgentArg = args(a)?;
            to_json(push_base_branch(&core, &a.agent_id).await?)
        }
        "push_agent_branch" => {
            let a: AgentArg = args(a)?;
            to_json(push_agent_branch(&core, &a.agent_id).await?)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_slices_of_the_diff_pass() {
        let a = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n";
        let h1 = "@@ -1,2 +1,2 @@\n-one\n+ONE\n two\n";
        let h2 = "@@ -9,2 +9,2 @@\n nine\n-ten\n+TEN\n";
        let b = "diff --git a/b.txt b/b.txt\nnew file mode 100644\n--- /dev/null\n+++ b/b.txt\n@@ -0,0 +1 @@\n+bee";
        let diff = format!("{a}{h1}{h2}{b}");
        // A whole file, a header with one hunk, the last file with the UI's newline added.
        assert!(is_slice_of(&diff, &format!("{a}{h1}{h2}")));
        assert!(is_slice_of(&diff, &format!("{a}{h2}")));
        assert!(is_slice_of(&diff, &format!("{b}\n")));
        assert!(is_slice_of(&diff, b));
        // Made-up content, another file's hunk, a header that only starts like one.
        assert!(!is_slice_of(
            &diff,
            &format!("{a}@@ -1 +1 @@\n-one\n+evil\n")
        ));
        assert!(!is_slice_of(&diff, &format!("{a}@@ -0,0 +1 @@\n+bee\n")));
        let longer = "diff --git a/a.txt b/a.txt";
        assert!(!is_slice_of(&diff, &format!("{longer}x\n{h1}")));
        assert!(!is_slice_of(&diff, h1), "not a git patch");
        assert!(!is_slice_of(
            &diff,
            "diff --git a/c b/c\nnew file mode 100644\n--- /dev/null\n+++ b/c\n@@ -0,0 +1 @@\n+x\n"
        ));
    }

    #[test]
    fn a_header_running_into_the_next_file_is_refused_not_a_panic() {
        // The first file has no hunks (a binary file), so a made-up patch can carry its
        // whole section plus the next file's header as one "header".
        let img = "diff --git a/img.png b/img.png\nnew file mode 100644\nindex 0000000..abc\n\
                   Binary files /dev/null and b/img.png differ\n";
        let b = "diff --git a/b.txt b/b.txt\nindex 1..2 100644\n--- a/b.txt\n+++ b/b.txt\n";
        let h = "@@ -1 +1 @@\n-bee\n+BEE\n";
        let diff = format!("{img}{b}{h}");
        assert!(is_slice_of(&diff, img), "the binary file alone is fine");
        assert!(is_slice_of(&diff, &format!("{b}{h}")));
        assert!(!is_slice_of(&diff, &format!("{img}{b}")));
        assert!(!is_slice_of(&diff, &format!("{img}{b}{h}")));
        assert!(!is_slice_of(&diff, &format!("{img}diff --git a/b.txt")));
    }

    #[cfg(unix)]
    mod http {
        use std::path::Path;
        use std::process::Command;
        use std::time::Duration;

        use kvistcode_core::{AgentStatus, CreateAgentRequest, Provider};
        use serde_json::{json, Value};

        use crate::invoke_tests::Running;
        use crate::DeviceLevel;

        fn git(dir: &Path, args: &[&str]) -> String {
            let out = Command::new("git")
                .args(["-c", "init.defaultBranch=main"])
                .args(args)
                .current_dir(dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        /// A project with one commit whose `main` tracks a local bare repository.
        fn project(root: &Path) -> std::path::PathBuf {
            let remote = root.join("remote.git");
            let project = root.join("project");
            std::fs::create_dir_all(&remote).unwrap();
            std::fs::create_dir_all(&project).unwrap();
            git(&remote, &["init", "-q", "--bare"]);
            git(&project, &["init", "-q"]);
            for (k, v) in [
                ("user.name", "Test"),
                ("user.email", "test@kvistcode.invalid"),
                ("commit.gpgsign", "false"),
                ("core.hooksPath", "/dev/null"),
            ] {
                git(&project, &["config", k, v]);
            }
            std::fs::write(project.join("a.txt"), "one\ntwo\n").unwrap();
            git(&project, &["add", "."]);
            git(&project, &["commit", "-q", "-m", "first"]);
            git(
                &project,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            git(&project, &["push", "-q", "-u", "origin", "main"]);
            project
        }

        async fn agent(s: &Running, project: &Path, prompt: &str) -> kvistcode_core::Agent {
            let account = s
                .core
                .accounts()
                .unwrap()
                .into_iter()
                .find(|a| a.provider == Provider::Grok)
                .unwrap();
            let agent = s
                .core
                .create_agent(CreateAgentRequest {
                    provider: Provider::Grok,
                    account_id: account.id,
                    project_path: project.to_string_lossy().into_owned(),
                    prompt: prompt.into(),
                    title: None,
                    worktree: true,
                    model: None,
                    group_id: None,
                    custom_agent_id: None,
                    permission_mode: None,
                    attachments: vec![],
                    config_choices: Default::default(),
                    base_ref: None,
                })
                .await
                .unwrap();
            idle(s, &agent.id).await
        }

        async fn idle(s: &Running, id: &str) -> kvistcode_core::Agent {
            for _ in 0..200 {
                let a = s.core.agent(id).unwrap();
                if a.status == AgentStatus::Idle {
                    return a;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("the agent never got idle");
        }

        fn ok(code: u16, body: &Value) {
            assert_eq!(code, 200, "{body}");
        }

        fn mock() {
            let mock = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../kvistcode-core/tests/mock_acp.py"
            );
            std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        }

        /// The whole review flow from a phone-level browser: diff, revert and its undo,
        /// secrets, commit, merge, pushes to a local bare remote, ship and discard.
        #[tokio::test(flavor = "multi_thread")]
        async fn the_review_flow_works_over_http() {
            mock();
            let s = Running::start().await;
            let project = project(&s.dir);
            let remote = s.dir.join("remote.git");
            let phone = s.device(DeviceLevel::Phone);
            let a = agent(&s, &project, "").await;
            let cwd = Path::new(&a.cwd).to_path_buf();
            let id = json!({ "agentId": a.id });

            std::fs::write(cwd.join("a.txt"), "ONE\ntwo\n").unwrap();
            std::fs::write(cwd.join("new.txt"), "fresh\n").unwrap();
            let (code, diff) = s.invoke("get_diff", &phone, id.clone()).await;
            ok(code, &diff);
            assert_eq!(diff["files"].as_array().unwrap().len(), 2, "{diff}");
            assert_eq!(diff["truncated"], false);
            let patch = diff["patch"].as_str().unwrap();
            let at = patch.find("diff --git a/new.txt").unwrap();
            let slice = patch[at..].to_string();

            // A phone device can't write content of its choosing through a "revert"...
            let forged = "diff --git a/evil.sh b/evil.sh\ndeleted file mode 100644\n--- a/evil.sh\n+++ /dev/null\n@@ -1 +0,0 @@\n-echo pwned\n";
            for command in ["revert_patch", "apply_patch"] {
                let (code, body) = s
                    .invoke(command, &phone, json!({ "agentId": a.id, "patch": forged }))
                    .await;
                assert_eq!(code, 400, "{command}: {body}");
            }
            assert!(!cwd.join("evil.sh").exists());
            // ...but takes back the agent's own change, and undoes that once.
            let args = json!({ "agentId": a.id, "patch": slice });
            let (code, body) = s.invoke("revert_patch", &phone, args.clone()).await;
            ok(code, &body);
            assert!(!cwd.join("new.txt").exists());
            let (code, body) = s.invoke("apply_patch", &phone, args.clone()).await;
            ok(code, &body);
            assert_eq!(
                std::fs::read_to_string(cwd.join("new.txt")).unwrap(),
                "fresh\n"
            );
            let (code, body) = s.invoke("apply_patch", &phone, args).await;
            assert_eq!(code, 400, "only once: {body}");

            // Secrets are listed before a commit; the commit leaves them out when asked.
            std::fs::write(cwd.join(".env"), "TOKEN=x\n").unwrap();
            let (code, secrets) = s.invoke("secret_looking_files", &phone, id.clone()).await;
            ok(code, &secrets);
            assert_eq!(secrets, json!([".env"]));
            let (code, commit) = s
                .invoke(
                    "commit_agent",
                    &phone,
                    json!({ "agentId": a.id, "message": "Change a", "exclude": [".env"] }),
                )
                .await;
            ok(code, &commit);
            assert!(commit["hash"].as_str().is_some_and(|h| !h.is_empty()));
            assert!(!commit["files"].as_array().unwrap().contains(&json!(".env")));
            std::fs::remove_file(cwd.join(".env")).unwrap();

            // Merge into main, which is then ahead of its upstream until pushed.
            let (code, status) = s.invoke("base_branch_status", &phone, id.clone()).await;
            ok(code, &status);
            assert_eq!(status["upstream"], "origin/main");
            assert_eq!(status["ahead"], 0);
            assert_eq!(s.core.agent(&a.id).unwrap().merged_at, None);
            let (code, merged) = s.invoke("merge_agent", &phone, id.clone()).await;
            ok(code, &merged);
            let first = s
                .core
                .agent(&a.id)
                .unwrap()
                .merged_at
                .expect("merged_at is set");
            let (_, status) = s.invoke("base_branch_status", &phone, id.clone()).await;
            assert!(status["ahead"].as_u64().unwrap() > 0, "{status}");
            let (code, status) = s.invoke("push_base_branch", &phone, id.clone()).await;
            ok(code, &status);
            assert_eq!(status["ahead"], 0, "{status}");
            assert_eq!(
                git(&remote, &["rev-parse", "main"]),
                git(&project, &["rev-parse", "main"])
            );
            assert!(git(&remote, &["log", "--format=%s", "main"]).contains("Change a"));
            let (code, pushed) = s.invoke("push_agent_branch", &phone, id.clone()).await;
            ok(code, &pushed);
            let branch = a.branch.clone().unwrap();
            assert!(git(&remote, &["branch", "--list", &branch]).contains(&branch));

            // Commit & merge in one go.
            std::fs::write(cwd.join("b.txt"), "bee\n").unwrap();
            let (code, ship) = s
                .invoke(
                    "ship_agent",
                    &phone,
                    json!({ "agentId": a.id, "message": "Add b" }),
                )
                .await;
            ok(code, &ship);
            assert!(
                ship["committed"].is_string() && ship["merged"].is_string(),
                "{ship}"
            );
            assert!(ship["error"].is_null(), "{ship}");
            assert!(s.core.agent(&a.id).unwrap().merged_at.unwrap() >= first);
            assert!(git(&project, &["log", "--format=%s", "main"]).contains("Add b"));

            // A diff over the phone app's cap comes whole, as in the desktop app.
            let big: String = (0..80_000)
                .map(|i| format!("line {i} of a big file\n"))
                .collect();
            std::fs::write(cwd.join("big.txt"), big).unwrap();
            let (code, diff) = s.invoke("get_diff", &phone, id.clone()).await;
            ok(code, &diff);
            assert_eq!(diff["truncated"], false);
            let patch = diff["patch"].as_str().unwrap();
            assert!(patch.len() > crate::MAX_REMOTE_PATCH);
            assert!(patch.contains("+line 79999 of a big file"));

            // Discarding throws the worktree away with the agent.
            let (code, body) = s.invoke("discard_worktree", &phone, id.clone()).await;
            ok(code, &body);
            assert!(s.core.agent(&a.id).is_err());
            assert!(!cwd.exists());
            s.stop().await;
        }

        /// Checkpoints from a phone-level browser: list, a turn's diff, preview, restore.
        #[tokio::test(flavor = "multi_thread")]
        async fn checkpoints_are_served() {
            mock();
            let s = Running::start().await;
            let project = project(&s.dir);
            let phone = s.device(DeviceLevel::Phone);
            // A turn that finishes by itself, so there is a checkpoint before it.
            let a = agent(&s, &project, "SUBAGENT").await;
            let cwd = Path::new(&a.cwd).to_path_buf();
            let id = json!({ "agentId": a.id });
            std::fs::write(cwd.join("a.txt"), "changed\n").unwrap();

            let (code, list) = s.invoke("list_checkpoints", &phone, id.clone()).await;
            ok(code, &list);
            assert_eq!(list["available"], true, "{list}");
            let cp = list["checkpoints"][0]["id"].as_str().unwrap().to_string();
            let args = json!({ "agentId": a.id, "checkpointId": cp });
            let (code, diff) = s.invoke("turn_diff", &phone, args.clone()).await;
            ok(code, &diff);
            assert!(
                diff["patch"].as_str().unwrap().contains("+changed"),
                "{diff}"
            );
            let (code, preview) = s.invoke("preview_checkpoint", &phone, args.clone()).await;
            ok(code, &preview);
            assert_eq!(preview["totalFiles"], 1, "{preview}");
            let (code, restored) = s.invoke("restore_checkpoint", &phone, args).await;
            ok(code, &restored);
            assert!(restored["safetyId"].is_string(), "{restored}");
            assert_eq!(
                std::fs::read_to_string(cwd.join("a.txt")).unwrap(),
                "one\ntwo\n"
            );
            s.stop().await;
        }

        /// Share links never; argument names as api.ts sends them; a full device may
        /// re-apply any patch, like the window.
        #[tokio::test(flavor = "multi_thread")]
        async fn levels_viewers_and_arguments() {
            mock();
            let s = Running::start().await;
            let project = project(&s.dir);
            let full = s.device(DeviceLevel::Full);
            let viewer = s.share();
            let a = agent(&s, &project, "").await;
            let cwd = Path::new(&a.cwd).to_path_buf();
            let (code, _) = s
                .invoke("get_diff", &viewer, json!({ "agentId": a.id }))
                .await;
            assert_eq!(code, 403, "a share link can't read the diff");
            let (code, _) = s
                .invoke("get_diff", &full, json!({ "agent_id": a.id }))
                .await;
            assert_eq!(code, 400, "camelCase arguments");
            let (code, body) = s
                .invoke("get_diff", &full, json!({ "agentId": "nope" }))
                .await;
            assert_eq!(code, 404, "{body}");
            let patch = "diff --git a/c.txt b/c.txt\nnew file mode 100644\n--- /dev/null\n+++ b/c.txt\n@@ -0,0 +1 @@\n+see\n";
            let (code, body) = s
                .invoke(
                    "apply_patch",
                    &full,
                    json!({ "agentId": a.id, "patch": patch }),
                )
                .await;
            ok(code, &body);
            assert_eq!(std::fs::read_to_string(cwd.join("c.txt")).unwrap(), "see\n");
            s.stop().await;
        }
    }
}
