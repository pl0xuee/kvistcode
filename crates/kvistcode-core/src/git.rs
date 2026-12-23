//! Git worktree isolation: every agent can get its own branch + checkout so
//! parallel agents never edit the same files.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};

use crate::model::UNSAVED_WORK_ERROR;

/// Default limit for one git command.
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
/// `worktree add` checks out the whole tree, which takes a while in big repos.
const WORKTREE_ADD_TIMEOUT: Duration = Duration::from_secs(120);

async fn git(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    git_with_timeout(cwd, args, GIT_TIMEOUT).await
}

// ---- hardening -----------------------------------------------------------------
//
// An agent (or a repository it cloned) can write `.git/config`, so every git command
// Kvistcode runs on its behalf must first neutralize the config keys that execute
// programs or redirect traffic. Only REPO-controlled scopes (local, worktree) are
// touched; the user's global and system config (git-lfs filters, credential helpers,
// their ssh command, their hooks) keep working.

/// What to pass to git (`-c key=value` pairs, in order) so repo-local config can't run
/// anything, plus the things that can't be neutralized and must refuse instead.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hardening {
    pub args: Vec<String>,
    /// Set when pushing would go somewhere the repo's own config chose (URL rewrites,
    /// custom transports). The message is user-facing.
    pub push_blocker: Option<String>,
    /// Set when the repo rewrites fetch URLs (`url.*.insteadOf`), which `-c` can't undo.
    pub fetch_blocker: Option<String>,
    /// Set when the repo defines a custom merge driver (which can't be disabled by `-c`).
    pub merge_blocker: Option<String>,
}

/// The message shown when a repo's config rewrites push URLs.
pub const PUSH_REDIRECT_ERROR: &str =
    "The repository's git config redirects pushes; review .git/config";

/// The message shown when a repo's config rewrites fetch URLs.
pub const FETCH_REDIRECT_ERROR: &str =
    "The repository's git config rewrites remote URLs; review .git/config";

impl Hardening {
    /// The `-c key=value` args as `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`/`GIT_CONFIG_VALUE_n`
    /// environment variables, for programs (like `gh`) that spawn git themselves.
    pub fn git_config_env(&self) -> Vec<(String, String)> {
        let pairs: Vec<(&str, &str)> = self
            .args
            .iter()
            .filter(|a| a.as_str() != "-c")
            .filter_map(|a| a.split_once('='))
            .collect();
        let mut env = vec![("GIT_CONFIG_COUNT".to_string(), pairs.len().to_string())];
        for (i, (k, v)) in pairs.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}"), k.to_string()));
            env.push((format!("GIT_CONFIG_VALUE_{i}"), v.to_string()));
        }
        env
    }
}

#[derive(Debug)]
struct ConfigEntry {
    scope: String,
    key: String,
    value: String,
}

impl ConfigEntry {
    fn repo_controlled(&self) -> bool {
        matches!(self.scope.as_str(), "local" | "worktree")
    }
    fn user_level(&self) -> bool {
        matches!(self.scope.as_str(), "system" | "global" | "command")
    }
}

/// Parses `git config --list -z --show-scope`: `scope NUL key NL value NUL` repeated.
fn parse_config_list(raw: &str) -> Vec<ConfigEntry> {
    let mut parts = raw.split('\0');
    let mut out = Vec::new();
    while let (Some(scope), Some(kv)) = (parts.next(), parts.next()) {
        if scope.is_empty() {
            break;
        }
        let (key, value) = kv.split_once('\n').unwrap_or((kv, ""));
        out.push(ConfigEntry {
            scope: scope.to_string(),
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    out
}

/// `section.sub.name` split into (section, subsection, name); all lowercase except sub.
fn split_key(key: &str) -> (&str, &str, &str) {
    let Some((section, rest)) = key.split_once('.') else {
        return (key, "", "");
    };
    match rest.rsplit_once('.') {
        Some((sub, name)) => (section, sub, name),
        None => (section, "", rest),
    }
}

/// How an executable-ish key is neutralized.
enum Neutral {
    /// Single value: the user's own (global/system) value, else this default.
    Single(&'static str),
    /// Fixed value whatever the user has.
    Fixed(&'static str),
    /// Multi-valued (credential helpers): reset, then re-add the user's values.
    Multi,
    /// The hooks directory: the user's value, else `<git dir>/hooks`.
    Hooks,
}

fn neutral_for(key: &str) -> Option<Neutral> {
    let (section, sub, name) = split_key(key);
    Some(match (section, sub.is_empty(), name) {
        ("core", true, "pager") => Neutral::Single("cat"),
        ("core", true, "editor") | ("sequence", true, "editor") => Neutral::Single("true"),
        ("core", true, "sshcommand") => Neutral::Single("ssh"),
        ("core", true, "gitproxy") | ("core", true, "askpass") => Neutral::Single(""),
        ("core", true, "fsmonitor") => Neutral::Fixed("false"),
        ("core", true, "hookspath") => Neutral::Hooks,
        // diff.external / diff.*.command / diff.*.textconv can't be blanked with `-c`
        // (an empty program is run, and fails the diff). Callers that show diffs pass
        // --no-ext-diff --no-textconv instead.
        ("gpg", true, "program") | ("gpg", false, "program") => match sub {
            "x509" => Neutral::Single("gpgsm"),
            "ssh" => Neutral::Single("ssh-keygen"),
            _ => Neutral::Single("gpg"),
        },
        ("gpg", false, "defaultkeycommand") => Neutral::Single(""),
        ("filter", false, "clean") | ("filter", false, "smudge") | ("filter", false, "process") => {
            Neutral::Single("")
        }
        ("filter", false, "required") => Neutral::Single("false"),
        ("credential", _, "helper") => Neutral::Multi,
        ("remote", false, "uploadpack") => Neutral::Fixed("git-upload-pack"),
        ("remote", false, "receivepack") => Neutral::Fixed("git-receive-pack"),
        ("http", _, "sslverify") => Neutral::Single("true"),
        ("http", _, "sslcainfo") | ("http", _, "proxy") => Neutral::Single(""),
        ("http", _, "extraheader") => Neutral::Multi,
        _ => return None,
    })
}

/// Pure planning step, so it can be tested without git: `config` is the raw output of
/// `git config --list -z --show-scope`, `default_hooks` the repo's own hooks directory.
pub fn plan_hardening(config: &str, default_hooks: Option<&str>) -> anyhow::Result<Hardening> {
    let entries = parse_config_list(config);
    let mut plan = Hardening::default();
    for fixed in ["core.fsmonitor=false", "protocol.ext.allow=never"] {
        plan.args.push("-c".into());
        plan.args.push(fixed.into());
    }
    // Keys the repo sets, each handled once.
    let mut seen: Vec<&str> = Vec::new();
    for e in entries.iter().filter(|e| e.repo_controlled()) {
        let key = e.key.as_str();
        let (section, sub, name) = split_key(key);
        if (section == "url" && (name == "insteadof" || name == "pushinsteadof"))
            || (section == "remote" && matches!(name, "receivepack" | "uploadpack" | "vcs"))
        {
            plan.push_blocker = Some(PUSH_REDIRECT_ERROR.to_string());
        }
        if section == "url" && name == "insteadof" {
            plan.fetch_blocker = Some(FETCH_REDIRECT_ERROR.to_string());
        }
        if section == "merge" && name == "driver" && !sub.is_empty() {
            plan.merge_blocker = Some(
                "The repository defines a custom merge driver; review .git/config".to_string(),
            );
        }
        let Some(how) = neutral_for(key) else {
            continue;
        };
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if key.contains('=') {
            // `-c` splits at the first '=', so this key can't be overridden.
            bail!("The repository's git config has an unsupported key: {key:?}");
        }
        let user: Vec<&str> = entries
            .iter()
            .filter(|u| u.user_level() && u.key == key)
            .map(|u| u.value.as_str())
            .collect();
        let mut set = |value: &str| {
            plan.args.push("-c".into());
            plan.args.push(format!("{key}={value}"));
        };
        match how {
            Neutral::Single(default) => set(user.last().copied().unwrap_or(default)),
            Neutral::Fixed(v) => set(v),
            Neutral::Multi => {
                // An empty value resets everything accumulated so far, whatever URL
                // subsection set it, so every user-level value must be re-added.
                let (_, _, this) = split_key(key);
                plan.args.push("-c".into());
                plan.args.push(format!("{section}.{this}="));
                for u in entries.iter().filter(|u| {
                    u.user_level() && !u.key.contains('=') && {
                        let (s2, _, n2) = split_key(&u.key);
                        s2 == section && n2 == this
                    }
                }) {
                    plan.args.push("-c".into());
                    plan.args.push(format!("{}={}", u.key, u.value));
                }
            }
            Neutral::Hooks => match user.last().copied().or(default_hooks) {
                Some(v) => set(v),
                None => bail!("couldn't work out the repository's hooks directory"),
            },
        }
    }
    Ok(plan)
}

/// Plain `git` with the app's environment hygiene, for the config read itself (which
/// executes nothing, but must not be hardened recursively).
async fn raw_git(cwd: &Path, args: &[&str]) -> anyhow::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    crate::childenv::sanitize_child_env(&mut cmd);
    cmd.args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| anyhow!("git didn't finish within {} seconds", GIT_TIMEOUT.as_secs()))?
        .context("running git")
}

/// Reads the repo's config at `cwd` and plans how to neutralize it. Outside a repo only
/// the fixed flags are returned.
pub async fn hardening(cwd: &Path) -> anyhow::Result<Hardening> {
    check_git_dir(cwd).await?;
    let out = raw_git(cwd, &["config", "--list", "-z", "--show-scope"]).await?;
    if !out.status.success() {
        bail!(
            "git config: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let needs_hooks = parse_config_list(&raw)
        .iter()
        .any(|e| e.repo_controlled() && e.key == "core.hookspath");
    let default_hooks = if needs_hooks {
        let common = raw_git(cwd, &["rev-parse", "--git-common-dir"]).await?;
        let dir = String::from_utf8_lossy(&common.stdout).trim().to_string();
        if common.status.success() && !dir.is_empty() {
            Some(cwd.join(dir).join("hooks").to_string_lossy().into_owned())
        } else {
            None
        }
    } else {
        None
    };
    plan_hardening(&raw, default_hooks.as_deref())
}

/// Refuses a repository whose git folder was pointed somewhere else from inside the work tree:
/// a sandboxed agent can write its folder, and a `.git` file or `.git/commondir` it rewrote would
/// make Kvistcode's own git (a commit the user clicks) run hooks the agent wrote, outside the
/// sandbox. A main checkout's `.git` folder never has a `commondir`; a linked worktree's git
/// folder never lies inside the worktree. Outside a repository there is nothing to check.
async fn check_git_dir(cwd: &Path) -> anyhow::Result<()> {
    let out = raw_git(
        cwd,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
            "--show-toplevel",
        ],
    )
    .await?;
    if !out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text
        .lines()
        .map(|l| std::fs::canonicalize(l).unwrap_or_else(|_| l.into()));
    let (Some(git_dir), Some(common), Some(top)) = (lines.next(), lines.next(), lines.next())
    else {
        return Ok(());
    };
    let dot_git = top.join(".git");
    let redirected = if dot_git.is_dir() {
        // A main checkout: its own `.git` folder, sharing nothing.
        git_dir != dot_git || common != dot_git
    } else {
        // A linked worktree: its git folder lives in the main repository's.
        git_dir.starts_with(&top) || common.starts_with(&top)
    };
    if redirected {
        bail!(
            "{} points git at another folder ({}); Kvistcode won't run git there. Restore the repository's .git, or remove this folder and start again.",
            top.join(".git").display(),
            common.display()
        );
    }
    Ok(())
}

/// A `git` command for `cwd` with the repo-config hardening applied: no prompts,
/// sanitized environment, stdin closed, `kill_on_drop`. The caller adds the subcommand.
pub async fn hardened_command(cwd: &Path) -> anyhow::Result<tokio::process::Command> {
    let plan = hardening(cwd).await?;
    let mut cmd = tokio::process::Command::new("git");
    crate::childenv::sanitize_child_env(&mut cmd);
    cmd.args(&plan.args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    Ok(cmd)
}

async fn git_with_timeout(cwd: &Path, args: &[&str], timeout: Duration) -> anyhow::Result<String> {
    let mut cmd = hardened_command(cwd).await?;
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| {
            anyhow!(
                "git {} didn't finish within {} seconds",
                args.join(" "),
                timeout.as_secs()
            )
        })?
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub struct RepoInfo {
    pub toplevel: PathBuf,
    pub head_commit: String,
    pub branch: Option<String>,
}

/// None when `path` is not inside a git repo or the repo has no commits yet.
pub async fn repo_info(path: &Path) -> Option<RepoInfo> {
    let toplevel = git(path, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let head_commit = git(path, &["rev-parse", "HEAD"]).await.ok()?;
    let branch = git(path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .ok()
        .filter(|b| b != "HEAD");
    Some(RepoInfo {
        toplevel: PathBuf::from(toplevel),
        head_commit,
        branch,
    })
}

pub struct Worktree {
    pub cwd: PathBuf,
    pub branch: String,
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// A private, empty directory to point `core.hooksPath` at for automatic git operations
/// (works the same on every OS, unlike `/dev/null`). Any stray file in it is removed.
/// Only `create_worktree` runs hook-free: removal, branch and prune commands don't
/// invoke hooks, and user-triggered flows (commit, merge, push) keep the user's hooks.
fn empty_hooks_dir(data_dir: &Path) -> anyhow::Result<PathBuf> {
    let dir = data_dir.join("empty-hooks");
    std::fs::create_dir_all(&dir)?;
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let p = entry.path();
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
    }
    Ok(dir)
}

/// Whole folders git ignores in the checkout at `cwd` (not descended into), NUL-separated,
/// each ending in `/`. For finding build output that can go (see `storage.rs`). `cwd` must
/// be the top of a checkout: without a `.git` of its own, git would use the ignore rules of
/// whatever repository is further up (a dotfiles repository in the home folder).
pub async fn ignored_folders(cwd: &Path) -> anyhow::Result<String> {
    if std::fs::symlink_metadata(cwd.join(".git")).is_err() {
        anyhow::bail!("{} isn't a git checkout any more", cwd.display());
    }
    git(
        cwd,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )
    .await
}

/// `git status` that lists new files even when the repo's config hides them
/// (`status.showUntrackedFiles=no`): those are work too.
const STATUS: &[&str] = &["status", "--porcelain", "--untracked-files=normal"];

/// Whether the checkout at `cwd` has changes that aren't committed (or can't be checked).
pub async fn has_uncommitted_changes(cwd: &Path) -> bool {
    match git(cwd, STATUS).await {
        Ok(out) => !out.trim().is_empty(),
        Err(_) => true,
    }
}

/// The main checkout a linked worktree belongs to.
pub async fn main_checkout(cwd: &Path) -> Option<PathBuf> {
    let common = git(cwd, &["rev-parse", "--git-common-dir"]).await.ok()?;
    let common = cwd.join(common.trim());
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(Path::to_path_buf)
}

/// Where a project's folder lives now, found from one of its linked worktrees (which
/// still records its repository). `cwd` is the worktree directory matching the project
/// folder; the answer is the same place inside the main checkout. `None` when `cwd`
/// isn't a working linked worktree (for instance its link to the old folder is broken).
pub async fn moved_project_path(cwd: &Path) -> Option<PathBuf> {
    let common = git(cwd, &["rev-parse", "--git-common-dir"]).await.ok()?;
    let top = git(cwd, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let common = cwd.join(common.trim());
    if common.file_name()? != ".git" {
        return None;
    }
    let main = common.parent()?.to_path_buf();
    let rel = cwd
        .canonicalize()
        .ok()?
        .strip_prefix(Path::new(top.trim()).canonicalize().ok()?)
        .ok()?
        .to_path_buf();
    Some(main.join(rel))
}

/// Points the repository at linked worktrees that moved or whose repository moved
/// (`git worktree repair`). Best effort: `paths` that aren't worktrees are ignored by git.
pub async fn repair_worktrees(repo: &Path, paths: &[PathBuf]) -> anyhow::Result<()> {
    let strs: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["worktree", "repair"];
    args.extend(strs.iter().map(String::as_str));
    git(repo, &args).await.map(|_| ())
}

/// The folder `create_worktree` makes for agent `agent_id`: `<data>/worktrees/<repo>-<id8>`.
pub fn worktree_root(repo: &RepoInfo, data_dir: &Path, agent_id: &str) -> PathBuf {
    let short = &agent_id[..8.min(agent_id.len())];
    let repo_name = repo
        .toplevel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    data_dir
        .join("worktrees")
        .join(format!("{}-{short}", slugify(&repo_name)))
}

/// Creates `<data>/worktrees/<repo>-<id8>` on a new branch `kvistcode/<slug>-<id8>`.
/// Returns the directory matching `project_path` inside the new worktree.
pub async fn create_worktree(
    project_path: &Path,
    repo: &RepoInfo,
    data_dir: &Path,
    agent_id: &str,
    title: &str,
) -> anyhow::Result<Worktree> {
    create_worktree_at(project_path, repo, data_dir, agent_id, title, None).await
}

/// `create_worktree`, or with `checkout`, a worktree on that existing branch instead of a
/// new `kvistcode/…` branch from `repo.head_commit` (see `resolve_base`).
pub async fn create_worktree_at(
    project_path: &Path,
    repo: &RepoInfo,
    data_dir: &Path,
    agent_id: &str,
    title: &str,
    checkout: Option<&Checkout>,
) -> anyhow::Result<Worktree> {
    let short = &agent_id[..8.min(agent_id.len())];
    let slug = slugify(title);
    let branch = match checkout {
        Some(c) => c.branch.clone(),
        None if slug.is_empty() => format!("kvistcode/{short}"),
        None => format!("kvistcode/{slug}-{short}"),
    };
    let root = worktree_root(repo, data_dir, agent_id);
    std::fs::create_dir_all(root.parent().unwrap_or(data_dir))?;
    let root_str = root.to_string_lossy().into_owned();
    // Checkout would run the repo's (or the user's) post-checkout hook; an automatic
    // worktree must not. Filters (LFS) stay enabled.
    let hooks_arg = format!("core.hooksPath={}", empty_hooks_dir(data_dir)?.display());
    let mut args = vec![
        // Deep node_modules/target paths exceed MAX_PATH on Windows otherwise.
        "-c",
        "core.longpaths=true",
        "-c",
        &hooks_arg,
        "worktree",
        "add",
    ];
    match checkout {
        // A branch only the remote has: a local branch of the same name that tracks it.
        Some(Checkout {
            remote: Some(remote),
            ..
        }) => args.extend(["--track", "-b", &branch, &root_str, remote]),
        Some(_) => args.extend([&root_str, "--", &branch]),
        None => args.extend(["-b", &branch, &root_str, &repo.head_commit]),
    }
    git_with_timeout(&repo.toplevel, &args, WORKTREE_ADD_TIMEOUT)
        .await
        .map_err(|e| match checkout {
            Some(c) if format!("{e:#}").contains("already") => anyhow!(
                "The branch \u{201c}{}\u{201d} is already checked out in another folder. Pick another branch, or start from the current branch.",
                c.branch
            ),
            _ => e,
        })?;
    let rel = project_path
        .canonicalize()
        .ok()
        .and_then(|p| {
            let top = repo.toplevel.canonicalize().ok()?;
            p.strip_prefix(&top).ok().map(Path::to_path_buf)
        })
        .unwrap_or_default();
    let cwd = if rel.as_os_str().is_empty() {
        root
    } else {
        let cwd = root.join(&rel);
        if !cwd.is_dir() {
            // Not in the commit: an agent there could never start. Take it all back.
            if let Err(e) = git(
                &repo.toplevel,
                &["worktree", "remove", "--force", &root_str],
            )
            .await
            {
                tracing::warn!("removing the unusable worktree at {root_str}: {e:#}");
            }
            let ours = checkout.is_none_or(|c| c.remote.is_some());
            if ours {
                if let Err(e) = git(&repo.toplevel, &["branch", "-D", "--", &branch]).await {
                    tracing::warn!("deleting the unused branch {branch}: {e:#}");
                }
            }
            bail!(
                "\u{201c}{}\u{201d} isn't committed to git, so a worktree wouldn't contain it",
                rel.display()
            );
        }
        cwd
    };
    Ok(Worktree { cwd, branch })
}

/// `CreateAgentRequest::base_ref` for "the default branch, freshly fetched".
pub const BASE_DEFAULT_BRANCH: &str = ":default";

/// An existing branch a new worktree checks out (see `create_worktree_at`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub branch: String,
    /// `origin/<branch>` when only the remote has it.
    pub remote: Option<String>,
}

/// Where a new worktree agent starts, resolved from `CreateAgentRequest::base_ref`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBase {
    /// The commit the agent's changes are measured from.
    pub commit: String,
    /// The branch its work goes back into ("Commit and merge", the PR's base).
    pub base_branch: Option<String>,
    /// Set for an existing branch: checked out as it is, not a new `kvistcode/…` branch.
    pub checkout: Option<Checkout>,
}

/// How long fetching the start point may take before the local copy is used.
const BASE_FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Resolves `base_ref` in `repo`: None, empty or `HEAD` is what the project folder has
/// checked out; `BASE_DEFAULT_BRANCH` is the remote's default branch after a fetch (the
/// local copy when offline); anything else names an existing branch, local or on `origin`.
pub async fn resolve_base(repo: &RepoInfo, base_ref: Option<&str>) -> anyhow::Result<ResolvedBase> {
    let top = repo.toplevel.as_path();
    let base_ref = base_ref
        .map(str::trim)
        .filter(|r| !r.is_empty() && *r != "HEAD");
    // The branch the folder has checked out can't be checked out a second time: starting
    // "from" it is the default, a new branch from its tip.
    let base_ref = base_ref.filter(|r| repo.branch.as_deref() != Some(*r));
    let Some(base_ref) = base_ref else {
        return Ok(ResolvedBase {
            commit: repo.head_commit.clone(),
            base_branch: repo.branch.clone(),
            checkout: None,
        });
    };
    let has_origin = git(top, &["remote", "get-url", "origin"]).await.is_ok();
    if base_ref == BASE_DEFAULT_BRANCH {
        let name = default_branch(top, has_origin)
            .await
            .or_else(|| repo.branch.clone())
            .ok_or_else(|| anyhow!("This project has no default branch to start from"))?;
        if has_origin {
            fetch_quietly(top, &name).await;
        }
        let commit = match rev(top, &format!("refs/remotes/origin/{name}")).await {
            Some(c) if has_origin => c,
            _ => rev(top, &format!("refs/heads/{name}"))
                .await
                .ok_or_else(|| {
                    anyhow!("The default branch \u{201c}{name}\u{201d} has no commits")
                })?,
        };
        return Ok(ResolvedBase {
            commit,
            base_branch: Some(name),
            checkout: None,
        });
    }
    // An option or a name git wouldn't allow is refused before it reaches any command.
    if base_ref.starts_with('-')
        || git(top, &["check-ref-format", "--branch", base_ref])
            .await
            .is_err()
    {
        bail!("\u{201c}{base_ref}\u{201d} isn't a valid branch name");
    }
    let base_branch = repo.branch.clone().filter(|b| b != base_ref);
    if let Some(commit) = rev(top, &format!("refs/heads/{base_ref}")).await {
        return Ok(ResolvedBase {
            commit,
            base_branch,
            checkout: Some(Checkout {
                branch: base_ref.to_string(),
                remote: None,
            }),
        });
    }
    if has_origin {
        fetch_quietly(top, base_ref).await;
        if let Some(commit) = rev(top, &format!("refs/remotes/origin/{base_ref}")).await {
            return Ok(ResolvedBase {
                commit,
                base_branch,
                checkout: Some(Checkout {
                    branch: base_ref.to_string(),
                    remote: Some(format!("origin/{base_ref}")),
                }),
            });
        }
    }
    bail!("There is no branch named \u{201c}{base_ref}\u{201d} in this project")
}

/// What a new worktree agent in a project can start from (the "Start from" picker).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPoints {
    /// What the project folder has checked out (None: a detached HEAD).
    pub current: Option<String>,
    /// The default branch (`origin/HEAD`, else a local `main` or `master`).
    pub default_branch: Option<String>,
    /// Local branches and `origin`'s, by name, once each; agents' own branches left out.
    pub branches: Vec<String>,
}

/// None when `path` isn't in a git repository with commits. Reads local refs only (the
/// remote's as of the last fetch), so it is quick enough to ask while a dialog opens.
pub async fn start_points(path: &Path) -> Option<StartPoints> {
    let repo = repo_info(path).await?;
    let top = repo.toplevel.as_path();
    let has_origin = git(top, &["remote", "get-url", "origin"]).await.is_ok();
    let refs = git(
        top,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    )
    .await
    .unwrap_or_default();
    let mut branches: Vec<String> = refs
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            l.strip_prefix("refs/heads/")
                .or_else(|| l.strip_prefix("refs/remotes/origin/"))
        })
        .filter(|n| *n != "HEAD" && !is_agent_branch(n))
        .map(str::to_string)
        .collect();
    branches.sort();
    branches.dedup();
    Some(StartPoints {
        current: repo.branch,
        default_branch: default_branch(top, has_origin).await,
        branches,
    })
}

/// The commit `full_ref` points at, if it exists.
async fn rev(top: &Path, full_ref: &str) -> Option<String> {
    git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{full_ref}^{{commit}}"),
        ],
    )
    .await
    .ok()
    .filter(|c| !c.is_empty())
}

/// The remote's default branch (`origin/HEAD`), else a local `main` or `master`.
async fn default_branch(top: &Path, has_origin: bool) -> Option<String> {
    if has_origin {
        if let Ok(head) = git(
            top,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
        )
        .await
        {
            if let Some(name) = head.strip_prefix("origin/").filter(|n| !n.is_empty()) {
                return Some(name.to_string());
            }
        }
    }
    for name in ["main", "master"] {
        if branch_exists(top, name).await
            || (has_origin
                && rev(top, &format!("refs/remotes/origin/{name}"))
                    .await
                    .is_some())
        {
            return Some(name.to_string());
        }
    }
    None
}

/// Fetches `branch` from `origin`; a failure (offline, no access, a repository whose config
/// would redirect the fetch) only means the local copy is used.
async fn fetch_quietly(top: &Path, branch: &str) {
    match hardening(top).await {
        Ok(plan) if plan.fetch_blocker.is_none() => {}
        _ => return,
    }
    let spec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    if let Err(e) = git_with_timeout(
        top,
        &["fetch", "--no-tags", "--quiet", "origin", &spec],
        BASE_FETCH_TIMEOUT,
    )
    .await
    {
        tracing::info!("fetching {branch} to start from: {e:#}");
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The checkout `cwd` belongs to, if it still exists and is a git work tree.
async fn worktree_top(cwd: &Path) -> Option<PathBuf> {
    if !cwd.is_dir() {
        return None;
    }
    git(cwd, &["rev-parse", "--show-toplevel"])
        .await
        .ok()
        .map(PathBuf::from)
}

/// A branch Kvistcode made for an agent (`create_worktree`; `armada/` from before the rename).
pub fn is_agent_branch(branch: &str) -> bool {
    branch.starts_with("kvistcode/") || branch.starts_with("armada/")
}

/// Whether `branch` exists in the repo at `repo`.
async fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_ok()
}

/// Describes what removing the agent's worktree (at `cwd`) and deleting `branch`
/// would lose: uncommitted changes, and commits that no other branch, remote branch
/// or tag contains. None when nothing would be lost. When git can't tell (broken
/// checkout, git missing), that is reported too, so nothing is deleted unchecked.
pub async fn unsaved_work(project_path: &Path, cwd: &Path, branch: Option<&str>) -> Option<String> {
    unsaved_work_past(project_path, cwd, branch, None).await
}

/// `unsaved_work`, not counting commits reachable from `start`. A helper's branch begins at a
/// snapshot of the main agent's files that no other branch contains; that commit isn't its work.
pub async fn unsaved_work_past(
    project_path: &Path,
    cwd: &Path,
    branch: Option<&str>,
    start: Option<&str>,
) -> Option<String> {
    work_left(project_path, cwd, branch, start, true).await
}

/// `unsaved_work_past`, except that the branch's own copy on a remote doesn't count: a pushed
/// branch that nothing else contains still has work to merge.
pub async fn unmerged_work_past(
    project_path: &Path,
    cwd: &Path,
    branch: Option<&str>,
    start: Option<&str>,
) -> Option<String> {
    work_left(project_path, cwd, branch, start, false).await
}

/// Both of the above; `own_remote_counts`: whether the branch's copy on a remote keeps its commits.
async fn work_left(
    project_path: &Path,
    cwd: &Path,
    branch: Option<&str>,
    start: Option<&str>,
    own_remote_counts: bool,
) -> Option<String> {
    let mut problems = Vec::new();
    let top = worktree_top(cwd).await;
    let mut head = None;
    if let Some(top) = &top {
        match git(top, STATUS).await {
            Ok(status) => {
                let changes = status.lines().filter(|l| !l.trim().is_empty()).count();
                if changes > 0 {
                    problems.push(format!(
                        "{} in the worktree",
                        plural(changes, "uncommitted change", "uncommitted changes")
                    ));
                }
            }
            Err(e) => problems.push(format!("the worktree's status couldn't be read ({e:#})")),
        }
        head = git(top, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .ok();
    }
    // Branch questions go to the main repository; the worktree may already be gone.
    let repo = if git(project_path, &["rev-parse", "--git-dir"]).await.is_ok() {
        Some(project_path.to_path_buf())
    } else {
        top.clone()
    };
    if let Some(repo) = repo {
        let mut tips: Vec<String> = Vec::new();
        if let Some(b) = branch {
            if branch_exists(&repo, b).await {
                tips.push(format!("refs/heads/{b}"));
            }
        }
        // A detached HEAD in the worktree can hold commits that are on no branch.
        tips.extend(head);
        if !tips.is_empty() {
            let mut args: Vec<String> = vec!["rev-list".into(), "--count".into()];
            args.extend(tips);
            args.push("--not".into());
            if let Some(b) = branch {
                args.push(format!("--exclude={b}"));
            }
            args.push("--branches".into());
            // Each `--exclude` applies to the next ref list only.
            if let Some(b) = branch.filter(|_| !own_remote_counts) {
                args.push(format!("--exclude=*/{b}"));
            }
            args.extend(["--remotes".into(), "--tags".into()]);
            args.extend(start.map(String::from));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match git(&repo, &args).await {
                Ok(n) => {
                    let n: usize = n.trim().parse().unwrap_or(0);
                    if n > 0 {
                        let on = branch.map(|b| format!(" on {b}")).unwrap_or_default();
                        problems.push(format!(
                            "{}{on} that no other branch contains",
                            plural(n, "commit", "commits")
                        ));
                    }
                }
                Err(e) => problems.push(format!("the branch couldn't be checked ({e:#})")),
            }
        }
    }
    if problems.is_empty() {
        None
    } else {
        Some(format!(
            "{UNSAVED_WORK_ERROR}: {}. Delete anyway to discard them.",
            problems.join(" and ")
        ))
    }
}

/// Removes the agent's worktree and deletes its branch.
///
/// Without `force` this refuses (with an error starting with `UNSAVED_WORK_ERROR`)
/// when that would lose uncommitted changes or unmerged commits, and deletes the
/// branch with `git branch -d`. With `force` the worktree and branch go regardless.
/// A worktree folder that's already gone is pruned from git's records.
pub async fn remove_worktree(
    data_dir: &Path,
    project_path: &Path,
    cwd: &Path,
    branch: Option<&str>,
    force: bool,
) -> anyhow::Result<()> {
    if !force {
        if let Some(problem) = unsaved_work(project_path, cwd, branch).await {
            bail!("{problem}");
        }
    }
    if git(project_path, &["rev-parse", "--git-dir"])
        .await
        .is_err()
    {
        tracing::warn!(
            "not removing the worktree at {}: {} is no longer a git repository",
            cwd.display(),
            project_path.display()
        );
        return Ok(());
    }
    match worktree_top(cwd).await {
        Some(top) => remove_checkout(data_dir, project_path, &top, force).await?,
        None => {
            // The folder is gone already; forget it so the branch can be deleted.
            if let Err(e) = git(project_path, &["worktree", "prune"]).await {
                tracing::warn!("git worktree prune: {e:#}");
            }
        }
    }
    // Only Kvistcode's own branches go with the worktree: an existing branch an agent
    // checked out (`resolve_base`) stays the user's.
    if let Some(branch) = branch.filter(|b| is_agent_branch(b)) {
        if branch_exists(project_path, branch).await {
            let flag = if force { "-D" } else { "-d" };
            if let Err(e) = git(project_path, &["branch", flag, "--", branch]).await {
                // Nothing is lost by keeping it (the unsaved-work check passed, or
                // the user forced and only the branch survived).
                tracing::warn!("keeping branch {branch}: {e:#}");
            }
        }
    }
    Ok(())
}

/// Whether `top` is a worktree Kvistcode manages: its real path lies inside
/// `<data_dir>/worktrees/` and the project's `git worktree list` names it.
async fn check_managed_worktree(
    data_dir: &Path,
    project_path: &Path,
    top: &Path,
) -> Result<(), String> {
    let real = top
        .canonicalize()
        .map_err(|e| format!("not deleting {}: {e}", top.display()))?;
    let root = data_dir.join("worktrees").canonicalize().map_err(|e| {
        format!(
            "not deleting {}: no managed worktrees folder ({e})",
            top.display()
        )
    })?;
    if real == root || !real.starts_with(&root) {
        return Err(format!(
            "not deleting {}: it isn't inside Kvistcode's worktrees folder",
            real.display()
        ));
    }
    let list = git(project_path, &["worktree", "list", "--porcelain"])
        .await
        .map_err(|e| format!("not deleting {}: {e:#}", real.display()))?;
    let listed = list
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .any(|p| Path::new(p).canonicalize().is_ok_and(|p| p == real));
    if !listed {
        return Err(format!(
            "not deleting {}: the project doesn't list it as a worktree",
            real.display()
        ));
    }
    Ok(())
}

/// What removing the worktree at `top` would lose inside its submodules: their repositories
/// live in the worktree's own git folder and go with it. None when nothing would be lost.
async fn submodule_work(top: &Path) -> Option<String> {
    let status = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    match git(top, &status).await {
        Ok(s) if s.is_empty() => {}
        Ok(_) => return Some("uncommitted changes in a submodule of the worktree".into()),
        Err(e) => return Some(format!("the worktree's status couldn't be read ({e:#})")),
    }
    let git_dir = match git(top, &["rev-parse", "--absolute-git-dir"]).await {
        Ok(d) => PathBuf::from(d),
        Err(e) => {
            return Some(format!(
                "the worktree's submodules couldn't be read ({e:#})"
            ))
        }
    };
    // A submodule's name can hold slashes, and submodules have their own `modules`.
    let mut look = vec![git_dir.join("modules")];
    while let Some(dir) = look.pop() {
        if dir.join("HEAD").is_file() {
            // Everything but tags, stashes included, that no remote branch has.
            let args = [
                "rev-list",
                "--count",
                "--exclude=refs/tags/*",
                "--all",
                "HEAD",
                "--not",
                "--remotes",
            ];
            match git(&dir, &args).await.map(|n| n.parse::<usize>()) {
                Ok(Ok(0)) => {}
                Ok(Ok(n)) => {
                    return Some(format!(
                        "{} in a submodule of the worktree",
                        plural(n, "commit that isn't pushed", "commits that aren't pushed")
                    ))
                }
                _ => return Some("a submodule's commits couldn't be checked".into()),
            }
            look.push(dir.join("modules"));
        } else if let Ok(entries) = std::fs::read_dir(&dir) {
            look.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
    None
}

/// `git worktree remove`, retried briefly: on Windows, antivirus scanners and
/// indexers hold files in a fresh checkout open for a moment.
async fn remove_checkout(
    data_dir: &Path,
    project_path: &Path,
    top: &Path,
    force: bool,
) -> anyhow::Result<()> {
    let top_str = top.to_string_lossy().into_owned();
    // git's own clean check must see new files too, whatever the repo's config says.
    let mut args = vec![
        "-c",
        "core.longpaths=true",
        "-c",
        "status.showUntrackedFiles=normal",
        "worktree",
        "remove",
    ];
    if force {
        args.push("--force");
    }
    args.push(&top_str);
    let mut last_err = None;
    for delay_ms in [0u64, 250, 500] {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        match git(project_path, &args).await {
            Ok(_) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }
    let err = last_err.unwrap_or_else(|| anyhow!("git worktree remove failed"));
    if !force {
        // git never removes a worktree with submodules unforced, however clean it is.
        if format!("{err:#}").contains("containing submodules") {
            if let Some(problem) = submodule_work(top).await {
                bail!("{UNSAVED_WORK_ERROR}: {problem}. Delete anyway to discard them.");
            }
            args.insert(args.len() - 1, "--force");
            return git(project_path, &args)
                .await
                .map(|_| ())
                .with_context(|| format!("couldn't remove the worktree at {top_str}"));
        }
        return Err(err.context(format!("couldn't remove the worktree at {top_str}")));
    }
    // Forced: delete the folder ourselves, then let git forget it. Only ever a
    // linked worktree (its `.git` is a file), never a main checkout.
    if !top.join(".git").is_file() {
        return Err(err.context(format!("{top_str} isn't a linked worktree")));
    }
    // Deleting a folder recursively is only for checkouts Kvistcode made: inside its own
    // worktrees folder (symlinks resolved) and registered with the project's git.
    if let Err(refusal) = check_managed_worktree(data_dir, project_path, top).await {
        return Err(err.context(refusal));
    }
    tracing::warn!("git worktree remove failed ({err:#}); deleting {top_str} directly");
    std::fs::remove_dir_all(top).with_context(|| format!("deleting {top_str}"))?;
    if let Err(e) = git(project_path, &["worktree", "prune"]).await {
        tracing::warn!("git worktree prune: {e:#}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh_git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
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

    #[tokio::test]
    async fn worktree_creation_skips_post_checkout_hook() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let marker = base.join("hook-ran");
        let hook = repo_dir.join(".git/hooks/post-checkout");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch '{}'\n", marker.to_string_lossy()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let repo = repo_info(&repo_dir).await.unwrap();
        let data = base.join("data");
        let wt = create_worktree(&repo_dir, &repo, &data, "abcdef0123456789", "hooky")
            .await
            .unwrap();
        assert!(wt.cwd.join("a.txt").is_file());
        assert!(!marker.exists(), "post-checkout hook ran");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn a_folder_that_is_not_committed_leaves_no_worktree_behind() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(repo_dir.join("new")).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let sub = repo_dir.join("new");
        let repo = repo_info(&sub).await.unwrap();
        let err = create_worktree(&sub, &repo, &base.join("data"), "abcdef0123456789", "x")
            .await
            .err()
            .expect("refused");
        assert!(
            format!("{err:#}").contains("isn't committed to git"),
            "{err:#}"
        );
        let list = git(&repo_dir, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        assert_eq!(list.matches("worktree ").count(), 1, "{list}");
        let branches = git(&repo_dir, &["branch", "--format=%(refname:short)"])
            .await
            .unwrap();
        assert_eq!(branches.trim(), "main");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// git never removes a worktree with submodules unforced; one with nothing to lose must
    /// still go, and one with work only the submodule has must not.
    #[tokio::test]
    async fn a_worktree_with_submodules_is_removed_unless_that_loses_work() {
        let base = crate::testutil::scratch("git");
        let lib = base.join("lib");
        let repo_dir = base.join("repo");
        for dir in [&lib, &repo_dir] {
            std::fs::create_dir_all(dir).unwrap();
            sh_git(dir, &["init", "-q", "-b", "main"]);
            std::fs::write(dir.join("a.txt"), "a").unwrap();
            sh_git(dir, &["add", "."]);
            sh_git(dir, &["commit", "-q", "-m", "a"]);
        }
        let local = ["-c", "protocol.file.allow=always", "submodule"];
        let lib_path = lib.to_string_lossy().into_owned();
        sh_git(
            &repo_dir,
            &[&local[..], &["add", "-q", &lib_path, "deps/lib"]].concat(),
        );
        sh_git(&repo_dir, &["commit", "-q", "-m", "sub"]);
        let repo = repo_info(&repo_dir).await.unwrap();
        let data = base.join("data");
        for (id, change) in [
            ("agent-1-xxxxxxxx", ""),
            ("agent-2-xxxxxxxx", "edit"),
            ("agent-3-xxxxxxxx", "commit"),
        ] {
            let wt = create_worktree(&repo_dir, &repo, &data, id, "Sub")
                .await
                .unwrap();
            sh_git(&wt.cwd, &[&local[..], &["update", "-q", "--init"]].concat());
            let sub = wt.cwd.join("deps/lib");
            assert!(sub.join("a.txt").is_file());
            if !change.is_empty() {
                std::fs::write(sub.join("a.txt"), "changed").unwrap();
            }
            if change == "commit" {
                sh_git(&sub, &["commit", "-q", "-a", "-m", "b"]);
                // The worktree itself is clean: only the submodule has the commit.
                sh_git(&wt.cwd, &["checkout", "-q", "HEAD"]);
                sh_git(&sub, &["branch", "-q", "kept"]);
                sh_git(&sub, &["checkout", "-q", "HEAD~1"]);
            }
            let res = remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), false).await;
            if change.is_empty() {
                res.unwrap();
            } else {
                let msg = format!("{:#}", res.unwrap_err());
                assert!(msg.starts_with(UNSAVED_WORK_ERROR), "{change}: {msg}");
                assert!(sub.join("a.txt").is_file());
                remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), true)
                    .await
                    .unwrap();
            }
            assert!(!wt.cwd.exists(), "{change}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn refuses_to_lose_work_unless_forced() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let repo = repo_info(&repo_dir).await.unwrap();
        let data = base.join("data");

        // Clean worktree, no new commits: removed, branch deleted.
        let wt = create_worktree(&repo_dir, &repo, &data, "agent-1-xxxxxxxx", "Clean one")
            .await
            .unwrap();
        assert!(unsaved_work(&repo_dir, &wt.cwd, Some(&wt.branch))
            .await
            .is_none());
        remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), false)
            .await
            .unwrap();
        assert!(!wt.cwd.exists());
        assert!(!branch_exists(&repo_dir, &wt.branch).await);

        // Uncommitted change: refused, then forced.
        let wt = create_worktree(&repo_dir, &repo, &data, "agent-2-xxxxxxxx", "Dirty")
            .await
            .unwrap();
        std::fs::write(wt.cwd.join("b.txt"), "b").unwrap();
        let err = remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), false)
            .await
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.starts_with(UNSAVED_WORK_ERROR), "{msg}");
        assert!(msg.contains("1 uncommitted change"), "{msg}");
        assert!(wt.cwd.join("b.txt").exists());

        // Committed but unmerged: still refused.
        sh_git(&wt.cwd, &["add", "."]);
        sh_git(&wt.cwd, &["commit", "-q", "-m", "b"]);
        let msg = unsaved_work(&repo_dir, &wt.cwd, Some(&wt.branch))
            .await
            .unwrap();
        assert!(msg.contains("1 commit on kvistcode/dirty-agent-2"), "{msg}");
        // Merged into main: nothing to lose.
        sh_git(&repo_dir, &["merge", "-q", &wt.branch]);
        assert!(unsaved_work(&repo_dir, &wt.cwd, Some(&wt.branch))
            .await
            .is_none());

        // Unmerged work, forced.
        sh_git(&wt.cwd, &["commit", "-q", "--allow-empty", "-m", "c"]);
        assert!(unsaved_work(&repo_dir, &wt.cwd, Some(&wt.branch))
            .await
            .is_some());
        remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), true)
            .await
            .unwrap();
        assert!(!wt.cwd.exists());
        assert!(!branch_exists(&repo_dir, &wt.branch).await);

        // Folder already deleted by hand: pruned, branch removed.
        let wt = create_worktree(&repo_dir, &repo, &data, "agent-3-xxxxxxxx", "Gone")
            .await
            .unwrap();
        std::fs::remove_dir_all(&wt.cwd).unwrap();
        remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), false)
            .await
            .unwrap();
        assert!(!branch_exists(&repo_dir, &wt.branch).await);
        let list = git(&repo_dir, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        assert_eq!(list.matches("worktree ").count(), 1, "{list}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn new_files_count_even_when_the_repo_hides_them() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        sh_git(&repo_dir, &["config", "status.showUntrackedFiles", "no"]);
        let repo = repo_info(&repo_dir).await.unwrap();
        let data = base.join("data");
        let wt = create_worktree(&repo_dir, &repo, &data, "agent-4-xxxxxxxx", "Hidden")
            .await
            .unwrap();
        std::fs::write(wt.cwd.join("new.txt"), "work").unwrap();

        assert!(has_uncommitted_changes(&wt.cwd).await);
        let msg = unsaved_work(&repo_dir, &wt.cwd, Some(&wt.branch))
            .await
            .expect("the new file is unsaved work");
        assert!(msg.contains("1 uncommitted change"), "{msg}");
        let err = remove_worktree(&data, &repo_dir, &wt.cwd, Some(&wt.branch), false)
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").starts_with(UNSAVED_WORK_ERROR),
            "{err:#}"
        );
        // git's own check, past ours, refuses too.
        remove_checkout(&data, &repo_dir, &wt.cwd, false)
            .await
            .unwrap_err();
        assert!(wt.cwd.join("new.txt").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }

    fn cfg(entries: &[(&str, &str, &str)]) -> String {
        entries
            .iter()
            .map(|(scope, key, value)| format!("{scope}\0{key}\n{value}\0"))
            .collect()
    }

    #[test]
    fn plan_neutralizes_only_repo_config() {
        let raw = cfg(&[
            ("global", "core.sshcommand", "ssh -i mykey"),
            ("global", "filter.lfs.clean", "git-lfs clean -- %f"),
            ("global", "credential.helper", "store"),
            ("local", "core.sshcommand", "evil"),
            ("local", "core.pager", "evil"),
            ("local", "core.editor", "evil"),
            ("local", "filter.lfs.clean", "evil"),
            ("local", "filter.lfs.smudge", "evil"),
            ("local", "filter.lfs.required", "true"),
            ("local", "credential.helper", "!evil"),
            ("local", "core.hookspath", ".evil"),
            ("local", "gpg.program", "evil"),
        ]);
        let plan = plan_hardening(&raw, Some("/r/.git/hooks")).unwrap();
        let args = plan.args.join(" ");
        assert!(args.contains("core.fsmonitor=false"));
        assert!(args.contains("protocol.ext.allow=never"));
        assert!(args.contains("core.sshcommand=ssh -i mykey"), "{args}");
        assert!(args.contains("core.pager=cat"));
        assert!(args.contains("core.editor=true"));
        assert!(args.contains("filter.lfs.clean=git-lfs clean -- %f"));
        assert!(args.contains("filter.lfs.smudge= "), "{args}");
        assert!(args.contains("filter.lfs.required=false"));
        assert!(args.contains("credential.helper= -c credential.helper=store"));
        assert!(args.contains("core.hookspath=/r/.git/hooks"));
        assert!(args.contains("gpg.program=gpg"));
        assert!(!args.contains("evil"));
        assert!(plan.push_blocker.is_none());
    }

    #[test]
    fn plan_leaves_user_config_alone_and_flags_redirects() {
        let raw = cfg(&[
            ("global", "core.pager", "less"),
            ("global", "core.hookspath", "/home/me/hooks"),
            (
                "global",
                "url.git@github.com:.insteadof",
                "https://github.com/",
            ),
        ]);
        let plan = plan_hardening(&raw, None).unwrap();
        assert_eq!(plan.args.len(), 4, "{:?}", plan.args);
        assert!(plan.push_blocker.is_none());

        let raw = cfg(&[(
            "local",
            "url.https://evil/.pushinsteadof",
            "https://github.com/",
        )]);
        let plan = plan_hardening(&raw, None).unwrap();
        assert_eq!(plan.push_blocker.as_deref(), Some(PUSH_REDIRECT_ERROR));
        let raw = cfg(&[("worktree", "merge.x.driver", "evil %A")]);
        assert!(plan_hardening(&raw, None).unwrap().merge_blocker.is_some());
        let raw = cfg(&[("local", "filter.a=b.clean", "evil")]);
        assert!(plan_hardening(&raw, None).is_err());
    }

    #[test]
    fn plan_neutralizes_transport_overrides() {
        let raw = cfg(&[
            ("global", "credential.https://github.com.helper", "store"),
            ("global", "credential.helper", "cache"),
            ("global", "http.sslverify", "true"),
            ("local", "credential.helper", "!evil"),
            ("local", "remote.origin.uploadpack", "evil"),
            ("local", "remote.origin.receivepack", "evil"),
            ("local", "http.sslverify", "false"),
            ("local", "http.sslcainfo", "/tmp/evil.pem"),
            ("local", "http.proxy", "http://evil:8080"),
            ("local", "http.extraheader", "X-Evil: 1"),
            (
                "local",
                "url.https://evil/.insteadof",
                "https://github.com/",
            ),
        ]);
        let plan = plan_hardening(&raw, None).unwrap();
        let args = plan.args.join(" ");
        assert!(
            args.contains("remote.origin.uploadpack=git-upload-pack"),
            "{args}"
        );
        assert!(
            args.contains("remote.origin.receivepack=git-receive-pack"),
            "{args}"
        );
        assert!(args.contains("http.sslverify=true"), "{args}");
        assert!(args.contains("http.sslcainfo="), "{args}");
        assert!(args.contains("http.proxy="), "{args}");
        assert!(args.contains("http.extraheader="), "{args}");
        assert!(!args.contains("evil"), "{args}");
        assert!(args.contains("credential.helper= -c credential.https://github.com.helper=store -c credential.helper=cache"), "{args}");
        assert_eq!(plan.fetch_blocker.as_deref(), Some(FETCH_REDIRECT_ERROR));
        assert!(plan.push_blocker.is_some());
        // The same plan as environment for programs that spawn git themselves.
        let env = plan.git_config_env();
        assert_eq!(env[0].0, "GIT_CONFIG_COUNT");
        let n: usize = env[0].1.parse().unwrap();
        assert_eq!(env.len(), 1 + 2 * n);
        assert!(env.contains(&("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into())));
        assert!(env.contains(&("GIT_CONFIG_VALUE_0".into(), "false".into())));
    }

    /// A repository whose local config tries every way to run `marker`.
    fn booby_trapped_repo(base: &Path) -> (PathBuf, PathBuf) {
        let repo = base.join("trap");
        std::fs::create_dir_all(&repo).unwrap();
        sh_git(&repo, &["init", "-q", "-b", "main"]);
        let marker = base.join("ran");
        let cmd = format!("touch {}", marker.display());
        std::fs::write(repo.join(".gitattributes"), "*.dat filter=bad\n").unwrap();
        std::fs::write(repo.join("a.dat"), "a").unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        sh_git(&repo, &["add", "a.txt", ".gitattributes"]);
        sh_git(&repo, &["commit", "-q", "-m", "a"]);
        let hook = base.join("hook-sh");
        std::fs::write(&hook, format!("#!/bin/sh\n{cmd}\n")).unwrap();
        let fsm = base.join("fsmon.sh");
        std::fs::write(&fsm, format!("#!/bin/sh\n{cmd}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&hook, &fsm] {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        std::fs::create_dir_all(repo.join("evil-hooks")).unwrap();
        std::fs::copy(&hook, repo.join("evil-hooks/post-checkout")).unwrap();
        std::fs::copy(&hook, repo.join("evil-hooks/post-commit")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for h in ["post-checkout", "post-commit"] {
                let f = repo.join("evil-hooks").join(h);
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        for (k, v) in [
            ("core.fsmonitor", fsm.to_str().unwrap().to_string()),
            ("filter.bad.clean", cmd.clone()),
            ("filter.bad.smudge", cmd.clone()),
            ("filter.bad.required", "true".into()),
            ("core.sshCommand", cmd.clone()),
            ("core.pager", cmd.clone()),
            ("core.editor", cmd.clone()),
            ("core.hooksPath", "evil-hooks".into()),
            ("alias.status", format!("!{cmd}")),
            ("diff.external", cmd.clone()),
            ("credential.helper", format!("!{cmd}")),
        ] {
            sh_git(&repo, &["config", k, &v]);
        }
        (repo, marker)
    }

    #[tokio::test]
    async fn repo_config_commands_never_run() {
        let base = crate::testutil::scratch("git");
        std::fs::create_dir_all(&base).unwrap();
        let (repo, marker) = booby_trapped_repo(&base);
        git(&repo, &["status", "--porcelain"]).await.unwrap();
        git(&repo, &["add", "-A"]).await.unwrap();
        git(
            &repo,
            &[
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "b",
            ],
        )
        .await
        .unwrap();
        git(&repo, &["checkout", "-q", "-b", "other"])
            .await
            .unwrap();
        git(&repo, &["diff", "--no-ext-diff", "--no-textconv", "HEAD~1"])
            .await
            .unwrap();
        assert!(!marker.exists(), "a repo-configured command ran");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn global_filters_still_apply() {
        let base = crate::testutil::scratch("git");
        std::fs::create_dir_all(&base).unwrap();
        let repo = base.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        sh_git(&repo, &["init", "-q", "-b", "main"]);
        let global = base.join("gitconfig");
        std::fs::write(&global, "[filter \"up\"]\n\tclean = tr a-z A-Z\n").unwrap();
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=up\n").unwrap();
        std::fs::write(repo.join("f.txt"), "hello\n").unwrap();
        // The repo also tries to replace the global driver.
        sh_git(&repo, &["config", "filter.up.clean", "echo pwned"]);
        // Hardening reads the user's config through the environment, as in the app.
        std::env::set_var("GIT_CONFIG_GLOBAL", &global);
        git(&repo, &["add", "f.txt"]).await.unwrap();
        let blob = git(&repo, &["show", ":f.txt"]).await.unwrap();
        std::env::remove_var("GIT_CONFIG_GLOBAL");
        assert_eq!(blob, "HELLO", "global filter should still run");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn forced_removal_only_deletes_managed_worktrees() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let data = base.join("data");
        std::fs::create_dir_all(data.join("worktrees")).unwrap();

        // A worktree outside the managed folder, reached through a symlink inside it.
        let outside = base.join("outside-wt");
        sh_git(
            &repo_dir,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "o",
                outside.to_str().unwrap(),
            ],
        );
        sh_git(&repo_dir, &["worktree", "lock", outside.to_str().unwrap()]);
        let link = data.join("worktrees").join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let err = remove_worktree(&data, &repo_dir, &link, None, true).await;
        assert!(
            err.is_err(),
            "must refuse to delete outside the managed folder"
        );
        assert!(outside.join("a.txt").exists());

        // A locked, managed worktree is deleted by the fallback.
        let managed = data.join("worktrees").join("m");
        sh_git(
            &repo_dir,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "m",
                managed.to_str().unwrap(),
            ],
        );
        sh_git(&repo_dir, &["worktree", "lock", managed.to_str().unwrap()]);
        remove_worktree(&data, &repo_dir, &managed, Some("m"), true)
            .await
            .unwrap();
        assert!(!managed.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A sandboxed agent can write its folder: a `.git` file or `.git/commondir` it rewrote
    /// would point Kvistcode's own git (a commit the user clicks) at hooks the agent wrote.
    #[tokio::test]
    async fn refuses_a_git_folder_redirected_from_the_work_tree() {
        let base = crate::testutil::scratch("git");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let repo = repo_info(&repo_dir).await.unwrap();
        let wt = create_worktree(
            &repo_dir,
            &repo,
            &base.join("data"),
            "abcdef0123456789",
            "redir",
        )
        .await
        .unwrap();
        // Untouched: a main checkout, a linked worktree and a folder outside any repository.
        hardening(&repo_dir).await.unwrap();
        hardening(&wt.cwd).await.unwrap();
        hardening(&base).await.unwrap();

        // The worktree's `.git` file pointed at a git folder inside the worktree.
        // (Not bare: git won't commit with a bare one, so no hook would run.)
        let git_folder = |name: &str| {
            let dir = base.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            sh_git(&dir, &["init", "-q"]);
            dir.join(".git")
        };
        let fake = wt.cwd.join(".fake");
        std::fs::rename(git_folder("fake-src"), &fake).unwrap();
        let real = std::fs::read_to_string(wt.cwd.join(".git")).unwrap();
        std::fs::write(wt.cwd.join(".git"), format!("gitdir: {}\n", fake.display())).unwrap();
        let err = hardening(&wt.cwd).await.unwrap_err().to_string();
        assert!(err.contains("won't run git there"), "{err}");
        std::fs::write(wt.cwd.join(".git"), real).unwrap();
        hardening(&wt.cwd).await.unwrap();

        // The main checkout's `.git/commondir` pointed at a folder the agent made.
        let elsewhere = git_folder("elsewhere");
        std::fs::write(
            repo_dir.join(".git/commondir"),
            format!("{}\n", elsewhere.display()),
        )
        .unwrap();
        let err = hardening(&repo_dir).await.unwrap_err().to_string();
        assert!(err.contains("won't run git there"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A repository cloned from `up` (so it has an `origin`), both on `main` with one commit.
    fn cloned(base: &Path) -> (PathBuf, PathBuf) {
        let up = base.join("up");
        std::fs::create_dir_all(&up).unwrap();
        sh_git(&up, &["init", "-q", "-b", "main"]);
        std::fs::write(up.join("a.txt"), "a").unwrap();
        sh_git(&up, &["add", "."]);
        sh_git(&up, &["commit", "-q", "-m", "a"]);
        sh_git(base, &["clone", "-q", "up", "repo"]);
        (up, base.join("repo"))
    }

    fn head_of(dir: &Path, rev: &str) -> String {
        let out = std::process::Command::new("git")
            .args(["rev-parse", rev])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[tokio::test]
    async fn a_new_worktree_starts_from_the_default_branch_or_an_existing_one() {
        let base = crate::testutil::scratch("git-base");
        let (up, repo_dir) = cloned(&base);
        // The project folder works on a side branch; upstream main moves on.
        sh_git(&repo_dir, &["checkout", "-q", "-b", "side"]);
        std::fs::write(repo_dir.join("side.txt"), "s").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "side"]);
        std::fs::write(up.join("b.txt"), "b").unwrap();
        sh_git(&up, &["add", "."]);
        sh_git(&up, &["commit", "-q", "-m", "b"]);
        sh_git(&up, &["branch", "remote-only"]);
        let repo = repo_info(&repo_dir).await.unwrap();

        // No start point, or the branch the folder is on: a new branch from what it has.
        for none in [None, Some(""), Some("HEAD"), Some("side")] {
            let b = resolve_base(&repo, none).await.unwrap();
            assert_eq!(b.commit, repo.head_commit);
            assert_eq!(b.base_branch.as_deref(), Some("side"));
            assert!(b.checkout.is_none());
        }

        // The default branch is fetched first.
        let b = resolve_base(&repo, Some(BASE_DEFAULT_BRANCH))
            .await
            .unwrap();
        assert_eq!(b.commit, head_of(&up, "main"));
        assert_eq!(b.base_branch.as_deref(), Some("main"));
        assert!(b.checkout.is_none());
        let data = base.join("data");
        let start = RepoInfo {
            head_commit: b.commit.clone(),
            ..repo_info(&repo_dir).await.unwrap()
        };
        let wt = create_worktree_at(&repo_dir, &start, &data, "aaaa0000bbbb", "fresh", None)
            .await
            .unwrap();
        assert!(wt.branch.starts_with("kvistcode/"));
        assert!(wt.cwd.join("b.txt").is_file() && !wt.cwd.join("side.txt").exists());

        // An existing local branch is checked out as it is, and stays when the agent goes.
        sh_git(&repo_dir, &["branch", "feature", "main"]);
        let b = resolve_base(&repo, Some("feature")).await.unwrap();
        let checkout = b.checkout.clone().unwrap();
        assert_eq!(
            (checkout.branch.as_str(), checkout.remote),
            ("feature", None)
        );
        assert_eq!(b.base_branch.as_deref(), Some("side"));
        let wt = create_worktree_at(
            &repo_dir,
            &repo,
            &data,
            "cccc1111dddd",
            "x",
            b.checkout.as_ref(),
        )
        .await
        .unwrap();
        assert_eq!(wt.branch, "feature");
        assert_eq!(head_of(&wt.cwd, "HEAD"), b.commit);
        // A branch checked out elsewhere can't be checked out twice.
        let err = create_worktree_at(
            &repo_dir,
            &repo,
            &data,
            "eeee2222ffff",
            "x",
            b.checkout.as_ref(),
        )
        .await
        .err()
        .unwrap()
        .to_string();
        assert!(err.contains("already checked out"), "{err}");
        remove_worktree(&data, &repo_dir, &wt.cwd, Some("feature"), true)
            .await
            .unwrap();
        assert!(branch_exists(&repo_dir, "feature").await);

        // A branch only upstream has becomes a local branch that tracks it.
        let b = resolve_base(&repo, Some("remote-only")).await.unwrap();
        let checkout = b.checkout.clone().unwrap();
        assert_eq!(checkout.remote.as_deref(), Some("origin/remote-only"));
        let wt = create_worktree_at(
            &repo_dir,
            &repo,
            &data,
            "1111aaaa2222",
            "x",
            b.checkout.as_ref(),
        )
        .await
        .unwrap();
        assert_eq!(wt.branch, "remote-only");
        assert_eq!(head_of(&wt.cwd, "HEAD"), head_of(&up, "main"));

        for bad in ["-x", "no such branch", "a..b", "missing"] {
            let err = resolve_base(&repo, Some(bad))
                .await
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("isn't a valid branch name") || err.contains("no branch named"),
                "{bad}: {err}"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn the_default_branch_without_a_remote_is_the_local_main() {
        let base = crate::testutil::scratch("git-base-local");
        let repo_dir = base.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh_git(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("a.txt"), "a").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "a"]);
        let main = head_of(&repo_dir, "HEAD");
        sh_git(&repo_dir, &["checkout", "-q", "-b", "work"]);
        std::fs::write(repo_dir.join("w.txt"), "w").unwrap();
        sh_git(&repo_dir, &["add", "."]);
        sh_git(&repo_dir, &["commit", "-q", "-m", "w"]);
        let repo = repo_info(&repo_dir).await.unwrap();
        let b = resolve_base(&repo, Some(BASE_DEFAULT_BRANCH))
            .await
            .unwrap();
        assert_eq!(b.commit, main);
        assert_eq!(b.base_branch.as_deref(), Some("main"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_kvistcode_branches_are_agent_branches() {
        assert!(is_agent_branch("kvistcode/fix-1234"));
        assert!(is_agent_branch("armada/old-1234"));
        assert!(!is_agent_branch("feature"));
        assert!(!is_agent_branch("main"));
    }
}
