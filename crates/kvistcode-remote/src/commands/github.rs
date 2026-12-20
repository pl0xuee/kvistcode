//! Chunk C: GitHub. Pull requests and their checks, reviews and merges, `gh` sign-in,
//! publishing a project, and issues.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use kvistcode_core::providers::expand_home;
use kvistcode_core::{AgentStatus, Core, KvistcodeEvent};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{watch, Notify};
use tracing::info;

use crate::github::{self, GithubStatus, PublishResult, RepoInfo};
use crate::github_work::{self, IssueList, IssueStart};
use crate::invoke::{args, not_served, to_json, AgentArg, Answer, Call, Served, UNIT};
use crate::invoke::{DeviceLevel, DeviceLevel::Full, DeviceLevel::Phone};
use crate::ops::lock_idle_agent;
use crate::pr_status::{self, PrCache, PrPrompt, PrStatus};
use crate::{git_review, ApiError};

// ---- pull requests --------------------------------------------------------------

/// PR + CI status for the agent's branch. Quiet by design: problems come back as
/// `state: "unknown"`, not as errors. Cached per agent (see `pr_status::PrCache`).
pub async fn pr_status(
    core: &Core,
    cache: &PrCache,
    agent_id: &str,
    force: Option<bool>,
) -> Result<PrStatus> {
    let agent = core.agent(agent_id)?;
    Ok(cache.status(&agent, force.unwrap_or(false)).await)
}

/// Branches the agent's pull request could target (its own base first).
pub async fn pr_base_branches(core: &Core, agent_id: &str) -> Result<Vec<String>> {
    let agent = core.agent(agent_id)?;
    github_work::base_branches(&agent).await
}

pub async fn create_pr(
    core: &Core,
    agent_id: &str,
    title: &str,
    body: &str,
    base: Option<&str>,
    draft: Option<bool>,
) -> Result<String> {
    let agent = core.agent(agent_id)?;
    git_review::create_pr(&agent, title, body, base, draft.unwrap_or(false)).await
}

/// Merges the agent's pull request on GitHub (`merge`, `squash` or `rebase`). `sha` is the head
/// commit the user reviewed; GitHub refuses the merge if the branch has moved on.
pub async fn pr_merge(
    core: &Core,
    cache: &PrCache,
    agent_id: &str,
    method: &str,
    sha: &str,
) -> Result<String> {
    let agent = core.agent(agent_id)?;
    let _guard = git_review::try_lock_agent(&agent.id)?;
    let done = github_work::merge_pr(cache, &agent, method, sha).await?;
    core.mark_merged(agent_id);
    // Look again now: the next poll must not show the PR as still open.
    cache.status(&agent, true).await;
    Ok(done)
}

/// Takes the agent's draft pull request out of draft.
pub async fn pr_mark_ready(core: &Core, cache: &PrCache, agent_id: &str) -> Result<()> {
    let agent = core.agent(agent_id)?;
    github_work::mark_ready(cache, &agent).await?;
    cache.status(&agent, true).await;
    Ok(())
}

/// The editable "Fix CI" prompt (failing checks + trimmed logs).
pub async fn pr_fix_ci_prompt(core: &Core, cache: &PrCache, agent_id: &str) -> Result<PrPrompt> {
    let agent = core.agent(agent_id)?;
    pr_status::build_fix_ci_prompt(cache, &agent).await
}

/// The editable "Address review comments" prompt.
pub async fn pr_review_prompt(
    core: &Core,
    cache: &PrCache,
    agent_id: &str,
    include_outside: Option<bool>,
) -> Result<PrPrompt> {
    let agent = core.agent(agent_id)?;
    pr_status::build_review_prompt(cache, &agent, include_outside.unwrap_or(false)).await
}

// ---- issues ---------------------------------------------------------------------

/// The project's open issues. `search` (GitHub syntax) is for lists that were cut short.
pub async fn github_issues(path: &str, search: Option<&str>) -> Result<IssueList> {
    github_work::list_issues(path, search).await
}

/// The title and prompt for starting an agent on an issue (read fresh from GitHub).
pub async fn github_issue_start(path: &str, number: u64) -> Result<IssueStart> {
    github_work::start_issue(path, number).await
}

// ---- sign-in and publishing -----------------------------------------------------

/// Whether `gh` is installed and signed in, and whether git can use that sign-in.
pub async fn github_status() -> Result<GithubStatus> {
    github::status().await
}

/// Lets git use `gh`'s GitHub login for HTTPS pushes (`gh auth setup-git`).
pub async fn github_setup_git() -> Result<GithubStatus> {
    github::setup_git().await?;
    github::status().await
}

/// What publishing `path` would start from: repository or not, commits, remotes, a name.
pub async fn github_repo_info(path: &str) -> Result<RepoInfo> {
    let path = expand_home(path);
    github::repo_info(&path).await
}

/// Creates a GitHub repository from the project folder (initialising git and making a
/// first commit if needed) and pushes it.
pub async fn github_publish(
    core: &Core,
    agent_id: &str,
    name: &str,
    private: bool,
    description: &str,
) -> Result<PublishResult> {
    let (_guard, agent) = lock_idle_agent(core, agent_id, "publishing")?;
    // The project folder, not an agent's worktree: the remote belongs to the repository.
    let project = expand_home(&agent.project_path);
    // Publishing may commit everything in that folder, so no other agent may be writing into it.
    let busy_neighbour = core.agents()?.into_iter().any(|other| {
        other.id != agent.id
            && !other.worktree
            && expand_home(&other.cwd) == project
            && matches!(
                other.status,
                AgentStatus::Working | AgentStatus::Starting | AgentStatus::NeedsPermission
            )
    });
    if busy_neighbour {
        bail!("Another agent is working in this project folder. Publishing would commit its unfinished changes; wait for it to finish or stop it first.");
    }
    github::publish(&project, name, private, description).await
}

// ---- GitHub sign-in without a terminal (the server) -------------------------------
//
// The desktop app runs `gh auth login --web` in a terminal window. A browser talking to a
// headless server has no terminal on that machine, so the server runs the same command with
// prompts off: gh then prints a one-time code and github.com/login/device instead of asking
// for Enter, and waits until the code is entered on GitHub. The browser shows the code, opens
// GitHub in a new tab, and waits (`github_login_wait`) until gh finishes; `github_login_cancel`
// stops it. One sign-in at a time per server.

/// How long the user has to enter the code. GitHub's device codes expire after 15 minutes;
/// gh gives up then too.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long gh may take to print the code (it asks GitHub for one first).
const CODE_WAIT: Duration = Duration::from_secs(30);
/// Longest single `github_login_wait`; the browser asks again.
const MAX_WAIT: Duration = Duration::from_secs(25);
/// Where the code is entered when gh's output names no github.com page.
const DEVICE_URL: &str = "https://github.com/login/device";

/// Where the server's GitHub sign-in is.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLogin {
    /// `idle` (none started), `starting` (waiting for gh's code), `waiting` (enter `code` at
    /// `url`), `done`, `failed` (see `error`) or `cancelled`.
    pub state: &'static str,
    pub code: Option<String>,
    pub url: Option<String>,
    pub error: Option<String>,
}

impl DeviceLogin {
    fn idle() -> Self {
        Self::with("idle")
    }

    fn with(state: &'static str) -> Self {
        DeviceLogin {
            state,
            code: None,
            url: None,
            error: None,
        }
    }

    fn running(&self) -> bool {
        matches!(self.state, "starting" | "waiting")
    }
}

struct LoginJob {
    state: watch::Sender<DeviceLogin>,
    cancel: Notify,
}

/// The current (or last) sign-in.
static LOGIN: Mutex<Option<Arc<LoginJob>>> = Mutex::new(None);

/// What one line of gh's output says: the one-time code, a github.com address.
fn parse_login_line(line: &str) -> (Option<String>, Option<String>) {
    let lower = line.to_ascii_lowercase();
    let code = lower.find("one-time code:").and_then(|at| {
        let rest = &line[at + "one-time code:".len()..];
        let token: String = rest
            .split_whitespace()
            .next()?
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        (4..=16).contains(&token.len()).then_some(token)
    });
    let url = line
        .split_whitespace()
        .find(|w| w.starts_with("https://github.com/"))
        .map(|w| w.trim_end_matches(['.', ',', ')']).to_string())
        .filter(|u| u.chars().all(|c| c.is_ascii_graphic()));
    (code, url)
}

/// The last lines gh printed that say what went wrong (not the code or the address).
fn failure_text(lines: &[String]) -> Option<String> {
    let useful: Vec<&str> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty()
                && !l.to_ascii_lowercase().contains("one-time code")
                && !l.contains(DEVICE_URL)
        })
        .collect();
    let tail = useful[useful.len().saturating_sub(3)..].join("\n");
    (!tail.is_empty()).then(|| kvistcode_core::redact::redact_secrets(&tail).into_owned())
}

/// Starts the sign-in with `exe` as gh (or joins the one running) and answers once its code
/// is known, it ended, or [`CODE_WAIT`] passed.
pub async fn start_device_login(exe: &Path) -> Result<DeviceLogin> {
    start_device_login_with(exe, LOGIN_TIMEOUT).await
}

async fn start_device_login_with(exe: &Path, timeout: Duration) -> Result<DeviceLogin> {
    let job = {
        let mut current = LOGIN.lock();
        match current.as_ref() {
            Some(job) if job.state.borrow().running() => job.clone(),
            _ => {
                let job = spawn_login(exe, timeout)?;
                *current = Some(job.clone());
                job
            }
        }
    };
    let mut rx = job.state.subscribe();
    let _ = tokio::time::timeout(CODE_WAIT, rx.wait_for(|s| s.state != "starting")).await;
    let now = rx.borrow().clone();
    Ok(now)
}

fn spawn_login(exe: &Path, timeout: Duration) -> Result<Arc<LoginJob>> {
    let mut cmd = tokio::process::Command::new(exe);
    kvistcode_core::childenv::sanitize_child_env(&mut cmd);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
    let cwd = kvistcode_core::providers::home_dir().unwrap_or_else(std::env::temp_dir);
    cmd.args(github::login_args())
        .current_dir(cwd)
        // No prompts: gh prints the code and the address instead of waiting for Enter.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("Couldn't start the GitHub CLI: {e}"))?;
    info!("starting GitHub sign-in (device code)");
    let (tx, _) = watch::channel(DeviceLogin::with("starting"));
    let job = Arc::new(LoginJob {
        state: tx,
        cancel: Notify::new(),
    });
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let readers = [
        child
            .stdout
            .take()
            .map(|s| read_lines(s, job.clone(), lines.clone())),
        child
            .stderr
            .take()
            .map(|s| read_lines(s, job.clone(), lines.clone())),
    ];
    let task_job = job.clone();
    tokio::spawn(async move {
        let job = task_job;
        let ended = tokio::select! {
            status = child.wait() => Some(status),
            _ = tokio::time::sleep(timeout) => None,
            _ = job.cancel.notified() => {
                let _ = child.kill().await;
                job.state.send_modify(|s| *s = DeviceLogin::with("cancelled"));
                info!("GitHub sign-in cancelled");
                return;
            }
        };
        let Some(status) = ended else {
            let _ = child.kill().await;
            let mut s = DeviceLogin::with("failed");
            s.error = Some("The sign-in timed out. Start it again and enter the code on GitHub within 15 minutes.".into());
            job.state.send_modify(|now| *now = s);
            info!("GitHub sign-in timed out");
            return;
        };
        // The rest of the output, so a failure can say why.
        for reader in readers.into_iter().flatten() {
            let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
        }
        let next = match status {
            Ok(st) if st.success() => DeviceLogin::with("done"),
            other => {
                let mut s = DeviceLogin::with("failed");
                s.error = Some(failure_text(&lines.lock()).unwrap_or_else(|| match other {
                    Ok(st) => format!("The GitHub CLI stopped ({st})."),
                    Err(e) => format!("The GitHub CLI stopped: {e}"),
                }));
                s
            }
        };
        info!(state = next.state, "GitHub sign-in ended");
        job.state.send_modify(|now| *now = next);
    });
    Ok(job)
}

/// Follows one of gh's output streams: the code and address move the sign-in to `waiting`.
fn read_lines(
    stream: impl AsyncRead + Unpin + Send + 'static,
    job: Arc<LoginJob>,
    lines: Arc<Mutex<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let (code, url) = parse_login_line(&line);
            if code.is_some() || url.is_some() {
                job.state.send_modify(|s| {
                    if !s.running() {
                        return;
                    }
                    if let Some(code) = code {
                        s.state = "waiting";
                        s.code = Some(code);
                    }
                    if let Some(url) = url {
                        s.url = Some(url);
                    }
                    if s.state == "waiting" && s.url.is_none() {
                        s.url = Some(DEVICE_URL.to_string());
                    }
                });
            }
            let mut all = lines.lock();
            all.push(line);
            if all.len() > 50 {
                all.remove(0);
            }
        }
    })
}

/// Answers once the sign-in is no longer running, or after `max` (the browser asks again).
/// While gh is still getting its code, also as soon as the code is there: `github_login`
/// gives up waiting for it after [`CODE_WAIT`], and the browser then needs it from here.
pub async fn wait_device_login(max: Duration) -> DeviceLogin {
    let Some(job) = LOGIN.lock().clone() else {
        return DeviceLogin::idle();
    };
    let mut rx = job.state.subscribe();
    let starting = rx.borrow().state == "starting";
    let _ = tokio::time::timeout(
        max.min(MAX_WAIT),
        rx.wait_for(|s| !s.running() || (starting && s.state != "starting")),
    )
    .await;
    let now = rx.borrow().clone();
    now
}

/// Stops a running sign-in (nothing when none runs).
pub async fn cancel_device_login() -> DeviceLogin {
    let Some(job) = LOGIN.lock().clone() else {
        return DeviceLogin::idle();
    };
    if !job.state.borrow().running() {
        return job.state.borrow().clone();
    }
    let mut rx = job.state.subscribe();
    job.cancel.notify_one();
    let _ = tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|s| !s.running())).await;
    let now = rx.borrow().clone();
    now
}

/// The server's gh, for the sign-in. Tests point it at a fake.
fn gh_program() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(fake) = tests::FAKE_GH.lock().clone() {
        return Ok(fake);
    }
    kvistcode_core::providers::resolve_program("gh")
        .ok_or_else(|| anyhow!("The GitHub CLI (gh) is not installed on the server. Get it from https://cli.github.com"))
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
/// Signing the server in to GitHub and changing git's global config need full access.
pub(crate) const SERVED: Served = &[
    ("pr_status", Phone),
    ("pr_base_branches", Phone),
    ("create_pr", Phone),
    ("pr_merge", Phone),
    ("pr_mark_ready", Phone),
    ("pr_fix_ci_prompt", Phone),
    ("pr_review_prompt", Phone),
    ("github_status", Phone),
    ("github_login", Full),
    ("github_login_wait", Full),
    ("github_login_cancel", Full),
    ("github_setup_git", Full),
    ("github_repo_info", Phone),
    ("github_publish", Phone),
    ("github_issues", Phone),
    ("github_issue_start", Phone),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &[];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrStatusArgs {
    agent_id: String,
    force: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatePrArgs {
    agent_id: String,
    title: String,
    body: String,
    base: Option<String>,
    draft: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeArgs {
    agent_id: String,
    method: String,
    sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPromptArgs {
    agent_id: String,
    include_outside: Option<bool>,
}

#[derive(Deserialize)]
struct PathArg {
    path: String,
}

#[derive(Deserialize)]
struct IssuesArgs {
    path: String,
    search: Option<String>,
}

#[derive(Deserialize)]
struct IssueStartArgs {
    path: String,
    number: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishArgs {
    agent_id: String,
    name: String,
    private: bool,
    description: String,
}

/// A folder a phone-level browser may point `gh`/git at: a project or agent folder this
/// server knows (an agent's project or working folder, a recent or sidebar project). Full
/// devices can run anything anyway.
fn check_folder(core: &Core, level: DeviceLevel, path: &str) -> Result<(), ApiError> {
    if level == Full {
        return Ok(());
    }
    let want = expand_home(path);
    let same = |p: &str| !p.is_empty() && expand_home(p) == want;
    let agents = core.agents().map_err(ApiError::from)?;
    let settings = core.settings().map_err(ApiError::from)?;
    let known = agents.iter().any(|a| same(&a.project_path) || same(&a.cwd))
        || settings.recent_projects.iter().any(|p| same(p))
        || settings.project_layout.order.iter().any(|p| same(p))
        || settings
            .project_layout
            .sections
            .iter()
            .any(|s| s.projects.iter().any(|p| same(p)));
    if known {
        Ok(())
    } else {
        Err(ApiError(
            axum::http::StatusCode::FORBIDDEN,
            "That folder isn't one of this server's projects.".into(),
        ))
    }
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    let cache = crate::phone::pr_cache();
    match command {
        "pr_status" => {
            let a: PrStatusArgs = args(a)?;
            to_json(pr_status(&core, cache, &a.agent_id, a.force).await?)
        }
        "pr_base_branches" => {
            let a: AgentArg = args(a)?;
            to_json(pr_base_branches(&core, &a.agent_id).await?)
        }
        "create_pr" => {
            let a: CreatePrArgs = args(a)?;
            let url = create_pr(
                &core,
                &a.agent_id,
                &a.title,
                &a.body,
                a.base.as_deref(),
                a.draft,
            )
            .await?;
            to_json(url)
        }
        "pr_merge" => {
            let a: MergeArgs = args(a)?;
            to_json(pr_merge(&core, cache, &a.agent_id, &a.method, &a.sha).await?)
        }
        "pr_mark_ready" => {
            let a: AgentArg = args(a)?;
            pr_mark_ready(&core, cache, &a.agent_id).await?;
            Ok(UNIT)
        }
        "pr_fix_ci_prompt" => {
            let a: AgentArg = args(a)?;
            to_json(pr_fix_ci_prompt(&core, cache, &a.agent_id).await?)
        }
        "pr_review_prompt" => {
            let a: ReviewPromptArgs = args(a)?;
            to_json(pr_review_prompt(&core, cache, &a.agent_id, a.include_outside).await?)
        }
        "github_status" => to_json(github_status().await?),
        "github_login" => to_json(start_device_login(&gh_program()?).await?),
        "github_login_wait" => to_json(wait_device_login(MAX_WAIT).await),
        "github_login_cancel" => to_json(cancel_device_login().await),
        "github_setup_git" => to_json(github_setup_git().await?),
        "github_repo_info" => {
            let a: PathArg = args(a)?;
            check_folder(&core, call.level, &a.path)?;
            to_json(github_repo_info(&a.path).await?)
        }
        "github_publish" => {
            let a: PublishArgs = args(a)?;
            to_json(github_publish(&core, &a.agent_id, &a.name, a.private, &a.description).await?)
        }
        "github_issues" => {
            let a: IssuesArgs = args(a)?;
            check_folder(&core, call.level, &a.path)?;
            to_json(github_issues(&a.path, a.search.as_deref()).await?)
        }
        "github_issue_start" => {
            let a: IssueStartArgs = args(a)?;
            check_folder(&core, call.level, &a.path)?;
            to_json(github_issue_start(&a.path, a.number).await?)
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
    use serde_json::json;

    use crate::invoke_tests::Running;

    /// The gh the sign-in runs in tests (never the real one).
    pub(super) static FAKE_GH: Mutex<Option<PathBuf>> = Mutex::new(None);
    /// The sign-in is one per process: its tests take turns.
    #[cfg(unix)]
    static LOGIN_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn reads_the_code_and_the_address_from_gh() {
        let (code, url) = parse_login_line("! First copy your one-time code: AB12-CD34");
        assert_eq!(code.as_deref(), Some("AB12-CD34"));
        assert_eq!(url, None);
        let (code, url) = parse_login_line(
            "Open this URL to continue in your web browser: https://github.com/login/device",
        );
        assert_eq!(code, None);
        assert_eq!(url.as_deref(), Some(DEVICE_URL));
        // Only github.com addresses, and codes of a sane size.
        assert_eq!(parse_login_line("see https://evil.example/login").1, None);
        assert_eq!(parse_login_line("one-time code: X").0, None);
        assert_eq!(parse_login_line("✓ Authentication complete."), (None, None));
    }

    #[test]
    fn failures_quote_what_gh_said_without_the_code() {
        let lines: Vec<String> = [
            "! First copy your one-time code: AB12-CD34",
            "Open this URL to continue in your web browser: https://github.com/login/device",
            "",
            "failed to authenticate via web browser: access_denied",
        ]
        .map(String::from)
        .to_vec();
        let text = failure_text(&lines).unwrap();
        assert_eq!(
            text,
            "failed to authenticate via web browser: access_denied"
        );
        assert_eq!(failure_text(&[]), None);
    }

    /// A fake gh in a temp dir: prints a code and an address, then runs `then` (shell).
    #[cfg(unix)]
    fn fake_gh(dir: &Path, then: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("gh");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n\
                 [ \"$1 $2\" = \"auth login\" ] || exit 9\n\
                 [ \"$GH_PROMPT_DISABLED\" = 1 ] || exit 8\n\
                 echo '! First copy your one-time code: AB12-CD34' >&2\n\
                 echo 'Open this URL to continue in your web browser: https://github.com/login/device' >&2\n\
                 {then}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_device_sign_in_shows_the_code_then_finishes_fails_or_is_cancelled() {
        let _turn = LOGIN_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("kvistcode-ghlogin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Signs in a moment after printing the code.
        let ok = fake_gh(
            &dir,
            "sleep 1; echo '✓ Authentication complete.' >&2; exit 0",
        );
        let first = start_device_login(&ok).await.unwrap();
        assert_eq!(first.state, "waiting", "{first:?}");
        assert_eq!(first.code.as_deref(), Some("AB12-CD34"));
        assert_eq!(first.url.as_deref(), Some(DEVICE_URL));
        // Asking again joins the running sign-in instead of starting another.
        let again = start_device_login(&ok).await.unwrap();
        assert_eq!(again.code, first.code);
        let mut end = wait_device_login(Duration::from_secs(10)).await;
        for _ in 0..3 {
            if !end.running() {
                break;
            }
            end = wait_device_login(Duration::from_secs(10)).await;
        }
        assert_eq!(end.state, "done", "{end:?}");

        // gh gives up: the reason comes back, not the code.
        let bad = fake_gh(
            &dir,
            "echo 'failed to authenticate via web browser: access_denied' >&2; exit 1",
        );
        start_device_login(&bad).await.unwrap();
        let end = wait_device_login(Duration::from_secs(10)).await;
        assert_eq!(end.state, "failed");
        let error = end.error.unwrap();
        assert!(error.contains("access_denied"), "{error}");
        assert!(!error.contains("AB12"), "{error}");

        // Cancelled while waiting for the code to be entered.
        let slow = fake_gh(&dir, "sleep 30; exit 0");
        assert_eq!(start_device_login(&slow).await.unwrap().state, "waiting");
        let end = cancel_device_login().await;
        assert_eq!(end.state, "cancelled");
        assert_eq!(
            wait_device_login(Duration::from_secs(1)).await.state,
            "cancelled"
        );

        // Times out.
        let job = start_device_login_with(&slow, Duration::from_millis(300))
            .await
            .unwrap();
        assert!(matches!(job.state, "waiting" | "failed"), "{job:?}");
        let end = wait_device_login(Duration::from_secs(10)).await;
        assert_eq!(end.state, "failed");
        assert!(end.error.unwrap().contains("timed out"));

        // gh that exits before printing a code.
        let silent = dir.join("silent");
        std::fs::write(
            &silent,
            "#!/bin/sh\necho 'error connecting to github.com' >&2\nexit 1\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&silent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let end = start_device_login(&silent).await.unwrap();
        assert_eq!(end.state, "failed");
        assert!(end.error.unwrap().contains("error connecting"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wait_that_starts_before_the_code_answers_with_it() {
        let _turn = LOGIN_TESTS.lock().await;
        let (tx, _) = watch::channel(DeviceLogin::with("starting"));
        let job = Arc::new(LoginJob {
            state: tx,
            cancel: Notify::new(),
        });
        *LOGIN.lock() = Some(job.clone());
        // gh took longer than `CODE_WAIT` for its code: the browser is waiting here.
        let waiting = tokio::spawn(wait_device_login(Duration::from_secs(20)));
        while job.state.receiver_count() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        job.state.send_modify(|s| {
            s.state = "waiting";
            s.code = Some("AB12-CD34".into());
        });
        let seen = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("answers with the code at once, not after the whole wait")
            .unwrap();
        assert_eq!(seen.state, "waiting");
        assert_eq!(seen.code.as_deref(), Some("AB12-CD34"));
        job.state
            .send_modify(|s| *s = DeviceLogin::with("cancelled"));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_sign_in_is_served_to_full_devices_only() {
        let _turn = LOGIN_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("kvistcode-ghlogin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        *FAKE_GH.lock() = Some(fake_gh(&dir, "sleep 1; exit 0"));
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        for command in [
            "github_login",
            "github_login_wait",
            "github_login_cancel",
            "github_setup_git",
        ] {
            let (code, _) = s.invoke(command, &phone, json!({})).await;
            assert_eq!(code, 403, "{command} needs full access");
        }
        let (code, body) = s.invoke("github_login", &full, json!({})).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["state"], "waiting");
        assert_eq!(body["code"], "AB12-CD34");
        assert_eq!(body["url"], DEVICE_URL);
        let mut state = Value::Null;
        for _ in 0..5 {
            let (code, body) = s.invoke("github_login_wait", &full, json!({})).await;
            assert_eq!(code, 200, "{body}");
            state = body["state"].clone();
            if state != "waiting" {
                break;
            }
        }
        assert_eq!(state, "done");
        *FAKE_GH.lock() = None;
        s.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pull_request_commands_are_served_to_phones_and_read_their_arguments() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        // No such agent: each reads its arguments, then fails on the agent, before any gh call.
        for (command, body) in [
            ("pr_status", json!({ "agentId": "nope", "force": true })),
            ("pr_base_branches", json!({ "agentId": "nope" })),
            (
                "create_pr",
                json!({ "agentId": "nope", "title": "t", "body": "b", "base": "main", "draft": true }),
            ),
            (
                "pr_merge",
                json!({ "agentId": "nope", "method": "squash", "sha": "a".repeat(40) }),
            ),
            ("pr_mark_ready", json!({ "agentId": "nope" })),
            ("pr_fix_ci_prompt", json!({ "agentId": "nope" })),
            (
                "pr_review_prompt",
                json!({ "agentId": "nope", "includeOutside": true }),
            ),
            (
                "github_publish",
                json!({ "agentId": "nope", "name": "r", "private": true, "description": "" }),
            ),
        ] {
            let (code, reply) = s.invoke(command, &phone, body).await;
            assert!(code == 404 || code == 400, "{command}: {code} {reply}");
            assert!(reply["error"].is_string(), "{command}: {reply}");
            let (code, _) = s.invoke(command, &phone, json!({})).await;
            assert_eq!(code, 400, "{command} needs its arguments");
        }
        // Viewers (share links) get nothing.
        let viewer = s.share();
        for command in ["pr_status", "github_status", "github_issues"] {
            let (code, _) = s
                .invoke(command, &viewer, json!({ "agentId": "a1", "path": "/" }))
                .await;
            assert_eq!(code, 403, "{command}");
        }
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn phones_may_point_gh_only_at_known_projects() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);
        let elsewhere = s.dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let path = elsewhere.to_string_lossy().to_string();
        for (command, body) in [
            ("github_repo_info", json!({ "path": path })),
            ("github_issues", json!({ "path": path, "search": "x" })),
            ("github_issue_start", json!({ "path": path, "number": 1 })),
        ] {
            let (code, reply) = s.invoke(command, &phone, body).await;
            assert_eq!(code, 403, "{command}: {reply}");
        }
        // A recent project is fine (repo info reads git only; this folder isn't a repository).
        s.core
            .update_settings(|st| st.recent_projects.push(path.clone()))
            .unwrap();
        let (code, reply) = s
            .invoke("github_repo_info", &phone, json!({ "path": path }))
            .await;
        assert_eq!(code, 200, "{reply}");
        assert_eq!(reply["isRepo"], false);
        // Full devices aren't limited; a missing folder is an error, not a crash.
        let (code, reply) = s
            .invoke(
                "github_repo_info",
                &full,
                json!({ "path": s.dir.join("missing").to_string_lossy() }),
            )
            .await;
        assert_eq!(code, 400, "{reply}");
        s.stop().await;
    }
}
