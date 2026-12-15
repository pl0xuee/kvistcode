//! Signing an account in from the browser, with no terminal on the server: the provider's
//! no-browser sign-in runs in a pseudo-terminal under the account's profile, the link (and
//! device code) it prints go to the page, which opens the link in a new tab and sends back
//! the code the provider's page shows. Afterwards the account is checked again.
//!
//! [`State`] is the flow itself (pure: what was printed, what the page sees), [`drive`] runs
//! one sign-in program against it, and [`start`] / [`status`] / [`send_code`] / [`cancel`]
//! are what the commands call. Codes typed in are written to the program and nowhere else:
//! never logged, and hidden from the output shown afterwards.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use kvistcode_core::signin::{self, Flow};
use kvistcode_core::{accounts, gemini, providers, Account, KvistcodeEvent, Provider};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use super::pty::{Pty, Spec};
use crate::Remote;

/// Every sign-in id starts with this.
pub(crate) const PREFIX: &str = "signin-";
/// What replaces a code the page sent, in the output shown afterwards.
const HIDDEN: &str = "\u{2022}\u{2022}\u{2022}\u{2022}";
/// The most output kept for the page (the newest part).
const LOG_MAX: usize = 24_000;
/// The most output kept for finding the link and code (the oldest part: they come first).
const SCAN_MAX: usize = 64_000;
/// Longest escape sequence held back for the rest (one that never ends goes through).
const ESCAPE_MAX: usize = 4096;
/// Longest code the page may send.
const MAX_CODE: usize = 4096;
/// How long a finished sign-in can still be read.
const KEEP_FINISHED: Duration = Duration::from_secs(10 * 60);
/// Longest a `status` call waits for something to change.
const STATUS_WAIT: Duration = Duration::from_secs(20);

/// How long things may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// The whole sign-in (Codex's device codes last 15 minutes).
    pub total: Duration,
    /// Antigravity CLI never exits by itself: once a code was sent and it has been quiet
    /// this long, it's stopped and the sign-in checked.
    pub quiet: Duration,
    /// ... or at the latest this long after the code was sent.
    pub after_code: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            total: Duration::from_secs(15 * 60),
            quiet: Duration::from_secs(8),
            after_code: Duration::from_secs(90),
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    /// Kvistcode's own copy of the tool is being installed first.
    Installing,
    /// The tool runs; no link yet.
    Starting,
    /// The link is there: the person signs in.
    Waiting,
    /// The tool has finished; the account is being checked.
    Verifying,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn finished(self) -> bool {
        matches!(self, Phase::Done | Phase::Failed | Phase::Cancelled)
    }
}

/// What the page shows.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub id: String,
    pub account_id: String,
    /// "Claude Code", "Codex", ...
    pub tool: String,
    /// `paste_code`, `device_code`, `gemini` or `other`.
    pub flow: &'static str,
    pub phase: Phase,
    /// The sign-in link to open.
    pub url: Option<String>,
    /// The code to type into the provider's page (device sign-in).
    pub device_code: Option<String>,
    /// The tool asks for the code the provider's page shows.
    pub asks_for_code: bool,
    /// A code was sent to the tool.
    pub code_sent: bool,
    /// What the tool printed (plain text, codes sent hidden).
    pub log: String,
    /// What happened, in a sentence (when finished or failing).
    pub message: Option<String>,
    /// After the check: whether the account is signed in now.
    pub signed_in: Option<bool>,
    /// The program that was started (folder variables only, never keys).
    pub command: String,
    /// Bumped on every change (see `status`).
    pub version: u64,
}

fn flow_name(flow: Flow) -> &'static str {
    match flow {
        Flow::PasteCode => "paste_code",
        Flow::DeviceCode => "device_code",
        Flow::Gemini => "gemini",
        Flow::Other => "other",
    }
}

/// The flow: what the tool printed and what the page sees.
pub(crate) struct State {
    view: View,
    flow: Flow,
    provider: Provider,
    /// How sure it is that `view.url` is the sign-in link (see `signin::find_for`): a
    /// better one printed later replaces it.
    url_rank: u8,
    /// Plain output from the start, for finding the link and code.
    scan: String,
    /// Codes sent so far: hidden from the output.
    sent: Vec<String>,
    /// Bytes of a character or escape sequence split between two reads.
    partial: Vec<u8>,
}

impl State {
    pub fn new(id: &str, account_id: &str, provider: Provider, command: String) -> Self {
        let flow = signin::flow(provider);
        State {
            view: View {
                id: id.to_string(),
                account_id: account_id.to_string(),
                tool: signin::tool_name(provider).to_string(),
                flow: flow_name(flow),
                phase: Phase::Starting,
                url: None,
                device_code: None,
                asks_for_code: matches!(flow, Flow::PasteCode | Flow::Gemini),
                code_sent: false,
                log: String::new(),
                message: None,
                signed_in: None,
                command,
                version: 0,
            },
            flow,
            provider,
            url_rank: 0,
            scan: String::new(),
            sent: Vec::new(),
            partial: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn phase(&self) -> Phase {
        self.view.phase
    }

    pub fn set_phase(&mut self, phase: Phase) {
        if !self.view.phase.finished() {
            self.view.phase = phase;
        }
    }

    pub fn set_command(&mut self, command: String) {
        self.view.command = command;
    }

    /// A line of Kvistcode's own (the install log).
    pub fn note(&mut self, line: &str) {
        self.append(&format!("{line}\n"));
    }

    /// Bytes the tool printed.
    pub fn output(&mut self, bytes: &[u8]) {
        self.partial.extend_from_slice(bytes);
        let mut valid = match std::str::from_utf8(&self.partial) {
            Ok(s) => s.len(),
            // A split character waits for the rest; anything else invalid is replaced.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => self.partial.len(),
        };
        // So does a split escape sequence: cut in two, its pieces would end up in the text.
        if let Ok(text) = std::str::from_utf8(&self.partial[..valid]) {
            if let Some(at) = signin::unfinished_escape(text).filter(|at| valid - at <= ESCAPE_MAX)
            {
                valid = at;
            }
        }
        let chunk: Vec<u8> = self.partial.drain(..valid).collect();
        let text = signin::plain_text(&String::from_utf8_lossy(&chunk));
        if text.is_empty() {
            return;
        }
        if self.scan.len() < SCAN_MAX {
            self.scan.push_str(&text);
            // A link or code is read once something follows it: the rest may still come.
            let ended = self.scan.rfind(char::is_whitespace).unwrap_or(0);
            let found = signin::find_for(self.provider, &self.scan[..ended]);
            if found.url.is_some() && (self.view.url.is_none() || found.url_rank > self.url_rank) {
                self.view.url = found.url;
                self.url_rank = found.url_rank;
            }
            if self.view.device_code.is_none() {
                self.view.device_code = found.device_code;
            }
            if signin::find(&self.scan).asks_for_code && self.flow != Flow::DeviceCode {
                self.view.asks_for_code = true;
            }
            if self.flow == Flow::DeviceCode && self.view.device_code.is_some() {
                self.view.asks_for_code = false;
            }
        }
        if self.view.url.is_some() && matches!(self.view.phase, Phase::Starting | Phase::Installing)
        {
            self.view.phase = Phase::Waiting;
        }
        self.append(&text);
    }

    fn append(&mut self, text: &str) {
        self.view.log.push_str(text);
        // A code's echo may come in pieces: hide it once it's all there.
        for code in &self.sent {
            if self.view.log.contains(code.as_str()) {
                self.view.log = self.view.log.replace(code.as_str(), HIDDEN);
            }
        }
        if self.view.log.len() > LOG_MAX {
            let mut cut = self.view.log.len() - LOG_MAX;
            while !self.view.log.is_char_boundary(cut) {
                cut += 1;
            }
            self.view.log.drain(..cut);
        }
    }

    /// The page sent `code` (now being typed into the tool).
    pub fn code_sent(&mut self, code: &str) {
        self.view.code_sent = true;
        if code.len() >= 4 && !self.sent.iter().any(|c| c == code) {
            self.sent.push(code.to_string());
        }
        self.append("");
    }

    /// Ends the flow (the first end wins).
    pub fn finish(&mut self, phase: Phase, signed_in: Option<bool>, message: Option<String>) {
        if self.view.phase.finished() {
            return;
        }
        self.view.phase = phase;
        self.view.signed_in = signed_in;
        self.view.message = message;
        // Nothing to type anything into any more.
        self.sent.clear();
    }

    fn bump(&mut self) -> u64 {
        self.view.version += 1;
        self.view.version
    }
}

/// What the page asks of a running sign-in.
#[derive(Debug)]
pub(crate) enum Control {
    Code(String),
    Cancel,
}

/// One sign-in: its state, a way to wait for changes, and its controls.
pub(crate) struct Session {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    control: mpsc::UnboundedSender<Control>,
    account_id: String,
    finished_at: Mutex<Option<Instant>>,
}

impl Session {
    pub fn new(state: State) -> (Arc<Session>, mpsc::UnboundedReceiver<Control>) {
        let (control, rx) = mpsc::unbounded_channel();
        let account_id = state.view.account_id.clone();
        let session = Arc::new(Session {
            state: Mutex::new(state),
            changed: watch::channel(0).0,
            control,
            account_id,
            finished_at: Mutex::new(None),
        });
        (session, rx)
    }

    /// Changes the state and tells whoever waits.
    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let (out, version) = {
            let mut state = self.state.lock();
            let out = f(&mut state);
            (out, state.bump())
        };
        self.changed.send_replace(version);
        out
    }

    pub fn view(&self) -> View {
        self.state.lock().view.clone()
    }

    fn running(&self) -> bool {
        !self.state.lock().phase().finished()
    }

    /// The view once its version is past `after` (or after `wait`, whichever comes first).
    pub async fn wait_past(&self, after: Option<u64>, wait: Duration) -> View {
        if let Some(after) = after {
            let mut rx = self.changed.subscribe();
            let _ = tokio::time::timeout(wait, rx.wait_for(|v| *v > after)).await;
        }
        self.view()
    }
}

/// How the program ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It exited by itself, with this code.
    Exited(Option<i32>),
    /// Antigravity CLI went quiet after the code was sent, and was stopped.
    Quiet,
    Cancelled,
    TimedOut,
}

/// What to run for a sign-in.
pub(crate) struct Plan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

/// Runs `plan` in a pseudo-terminal and feeds the session until it ends.
pub(crate) async fn drive(
    session: &Session,
    plan: Plan,
    limits: Limits,
    control: &mut mpsc::UnboundedReceiver<Control>,
) -> Result<Ended> {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (exit_tx, mut exit_rx) = mpsc::unbounded_channel::<Option<i32>>();
    let pty = Pty::spawn(
        Spec {
            program: plan.program,
            args: plan.args,
            env_remove: plan.env_remove,
            env: plan.env,
            cwd: None,
            // Wide, so a long link is never wrapped.
            cols: 400,
            rows: 50,
        },
        move |bytes| {
            let _ = out_tx.send(bytes.to_vec());
        },
        move |code| {
            let _ = exit_tx.send(code);
        },
    )?;
    let gemini = session.state.lock().flow == Flow::Gemini;
    let deadline = tokio::time::Instant::now() + limits.total;
    let mut last_output = Instant::now();
    let mut code_at: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let ended = loop {
        tokio::select! {
            Some(bytes) = out_rx.recv() => {
                last_output = Instant::now();
                session.update(|s| s.output(&bytes));
            }
            Some(code) = exit_rx.recv() => {
                // What it printed last, before the exit.
                while let Ok(bytes) = out_rx.try_recv() {
                    session.update(|s| s.output(&bytes));
                }
                break Ended::Exited(code);
            }
            Some(c) = control.recv() => match c {
                Control::Code(code) => {
                    let mut typed = code.clone().into_bytes();
                    typed.push(b'\r');
                    match pty.write(&typed) {
                        Ok(()) => {
                            code_at = Some(Instant::now());
                            session.update(|s| s.code_sent(&code));
                        }
                        Err(e) => warn!("couldn't type the sign-in code: {e}"),
                    }
                }
                Control::Cancel => break Ended::Cancelled,
            },
            () = tokio::time::sleep_until(deadline) => break Ended::TimedOut,
            _ = tick.tick() => {
                if let (true, Some(at)) = (gemini, code_at) {
                    if (at.elapsed() >= limits.quiet && last_output.elapsed() >= limits.quiet)
                        || at.elapsed() >= limits.after_code
                    {
                        break Ended::Quiet;
                    }
                }
            }
        }
    };
    if !matches!(ended, Ended::Exited(_)) {
        pty.kill();
        // Wait for it to go, so a retry doesn't race the old process.
        let _ = tokio::time::timeout(Duration::from_secs(6), exit_rx.recv()).await;
    }
    Ok(ended)
}

// ---- sign-ins in progress ------------------------------------------------------

static SESSIONS: LazyLock<Mutex<HashMap<String, Arc<Session>>>> = LazyLock::new(Default::default);

fn session(id: &str) -> Result<Arc<Session>> {
    SESSIONS
        .lock()
        .get(id)
        .cloned()
        .ok_or_else(|| anyhow!("That sign-in has ended. Start it again from Accounts."))
}

/// The folder variables, program and arguments, as a command line a person could run
/// (see `super::login_command_line`).
fn shown(account: &Account, plan: &Plan) -> String {
    let mut line = super::login_command_line(account, &plan.program, &plan.args);
    if plan.env.iter().any(|(k, _)| k == "NO_BROWSER") {
        line = format!("NO_BROWSER=true {line}");
    }
    line
}

/// The account's Gemini folder, as agents use it.
fn gemini_profile(account: &Account) -> PathBuf {
    if account.is_system {
        gemini::default_profile()
    } else {
        gemini::config_dir(account).unwrap_or_else(gemini::default_profile)
    }
}

/// What runs for `account`'s sign-in: the tool's no-browser sign-in, or its own login.
fn plan_for(account: &Account, data_dir: &std::path::Path) -> Result<Plan> {
    let name = signin::tool_name(account.provider);
    let (program, args, extra) = match signin::program(account.provider, data_dir).zip(
        signin::no_browser_args(account.provider, &gemini_profile(account)),
    ) {
        Some((program, (args, extra))) => (program, args, extra),
        None => {
            let (program, args) = accounts::login_command(account.provider, data_dir)
                .ok_or_else(|| {
                    anyhow!("Custom agents handle sign-in themselves; see the agent's own documentation.")
                })?;
            let program = providers::resolve_program(&program).ok_or_else(|| {
                anyhow!(
                    "{name} isn't installed. Install it from Settings → Providers, then try again."
                )
            })?;
            (program, args, Vec::new())
        }
    };
    let mut env = accounts::account_env(account);
    env.extend(extra);
    // Nothing may open on the server's own screen: the link goes to the page instead.
    env.push((
        "BROWSER".into(),
        if cfg!(windows) { "rem" } else { "false" }.into(),
    ));
    let mut env_remove = accounts::env_to_remove(account);
    env_remove.extend(["DISPLAY".to_string(), "WAYLAND_DISPLAY".to_string()]);
    Ok(Plan {
        program,
        args,
        env,
        env_remove,
    })
}

/// The sign-in running for `account_id` (no controls), or a new one, registered: under one
/// lock, so two requests at once never start two sign-ins for the same account.
fn running_or_new(
    account_id: &str,
    provider: Provider,
) -> (Arc<Session>, Option<mpsc::UnboundedReceiver<Control>>) {
    let mut sessions = SESSIONS.lock();
    if let Some(s) = sessions
        .values()
        .find(|s| s.account_id == account_id && s.running())
    {
        return (s.clone(), None);
    }
    let id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
    let (session, control) = Session::new(State::new(
        &id,
        account_id,
        provider,
        signin::tool_name(provider).to_string(),
    ));
    sessions.insert(id, session.clone());
    (session, Some(control))
}

/// Starts the sign-in for `account_id`, or returns the one already running for it (`true`).
pub(crate) async fn start(remote: &Arc<Remote>, account_id: &str) -> Result<(View, bool)> {
    let core = remote.core();
    let account = core.account(account_id)?;
    if matches!(account.provider, Provider::Custom | Provider::Local) {
        bail!("Custom agents handle sign-in themselves; see the agent's own documentation.");
    }
    let (session, control) = match running_or_new(account_id, account.provider) {
        (session, Some(control)) => (session, control),
        (running, None) => return Ok((running.view(), true)),
    };
    let id = session.view().id;
    info!(account = %account.id, signin = %id, "starting a sign-in from the web app");
    let remote = remote.clone();
    let s = session.clone();
    remote.handle.clone().spawn(async move {
        run(&remote, &s, account, control, Limits::default()).await;
        *s.finished_at.lock() = Some(Instant::now());
        info!(signin = %s.view().id, phase = ?s.view().phase, "sign-in from the web app ended");
        tokio::time::sleep(KEEP_FINISHED).await;
        SESSIONS.lock().remove(&s.view().id);
    });
    Ok((session.view(), false))
}

/// The whole sign-in: install if needed, run the tool, check the account.
async fn run(
    remote: &Arc<Remote>,
    session: &Session,
    account: Account,
    mut control: mpsc::UnboundedReceiver<Control>,
    limits: Limits,
) {
    let core = remote.core();
    let data_dir = core.data_dir().to_path_buf();
    let provider = account.provider;
    if signin::program(provider, &data_dir).is_none()
        // Cursor's own install script wants a terminal: Settings → Providers runs it.
        && provider != Provider::Cursor
    {
        session.update(|s| s.set_phase(Phase::Installing));
        let log_session = session_ref(session);
        let log: kvistcode_core::toolchain::Log = Arc::new(move |line: &str| {
            let line = kvistcode_core::redact::redact_secrets(line).into_owned();
            log_session(&line);
        });
        let installed = install_or_stop(
            signin::install_if_missing(provider, &data_dir, log),
            &mut control,
            INSTALL_LIMIT,
        )
        .await;
        let providers = remote.providers.refresh().await;
        core.emit(KvistcodeEvent::ProvidersChanged { providers });
        match installed {
            Installed::Done(Ok(_)) => {}
            Installed::Done(Err(e)) => {
                session.update(|s| s.finish(Phase::Failed, Some(false), Some(capitalize(&e))));
                return;
            }
            Installed::Cancelled => {
                session
                    .update(|s| s.finish(Phase::Cancelled, None, Some("Sign-in stopped.".into())));
                return;
            }
            Installed::TimedOut => {
                let msg = format!(
                    "Installing {} took too long and was stopped. Try again, or install it from Settings → Providers.",
                    signin::tool_name(provider)
                );
                session.update(|s| s.finish(Phase::Failed, Some(false), Some(msg)));
                return;
            }
        }
        session.update(|s| s.set_phase(Phase::Starting));
    }
    let plan = match plan_for(&account, &data_dir) {
        Ok(p) => p,
        Err(e) => {
            session.update(|s| s.finish(Phase::Failed, Some(false), Some(format!("{e:#}"))));
            return;
        }
    };
    if let Some(dir) = account.config_dir.as_deref().filter(|_| !account.is_system) {
        if let Err(e) = std::fs::create_dir_all(dir) {
            let msg = format!("Couldn't create the account's folder {dir}: {e}");
            session.update(|s| s.finish(Phase::Failed, Some(false), Some(msg)));
            return;
        }
    }
    session.update(|s| s.set_command(shown(&account, &plan)));
    let ended = match drive(session, plan, limits, &mut control).await {
        Ok(e) => e,
        Err(e) => {
            let msg = format!("Couldn't start {}: {e:#}", signin::tool_name(provider));
            session.update(|s| s.finish(Phase::Failed, Some(false), Some(msg)));
            return;
        }
    };
    finish(remote, session, &account, ended).await;
}

/// The longest an install before a sign-in may take.
const INSTALL_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How the install before a sign-in ended.
enum Installed<T> {
    Done(T),
    Cancelled,
    TimedOut,
}

/// Runs `install` until it ends, the user cancels, or `limit` passes (dropping it stops the
/// install). A code typed meanwhile has nothing to go to and is dropped.
async fn install_or_stop<T>(
    install: impl std::future::Future<Output = T>,
    control: &mut mpsc::UnboundedReceiver<Control>,
    limit: Duration,
) -> Installed<T> {
    tokio::pin!(install);
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            out = &mut install => return Installed::Done(out),
            c = control.recv() => match c {
                Some(Control::Cancel) | None => return Installed::Cancelled,
                Some(Control::Code(_)) => {}
            },
            () = &mut deadline => return Installed::TimedOut,
        }
    }
}

/// A cloneable "add this line" for the install log (the session outlives the install).
fn session_ref(session: &Session) -> impl Fn(&str) + Send + Sync + 'static {
    let id = session.view().id;
    move |line: &str| {
        if let Ok(s) = self::session(&id) {
            s.update(|st| st.note(line));
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// After the tool: check the sign-in took and say so.
async fn finish(remote: &Arc<Remote>, session: &Session, account: &Account, ended: Ended) {
    let tool = signin::tool_name(account.provider);
    let code = match ended {
        Ended::Cancelled => {
            session.update(|s| s.finish(Phase::Cancelled, None, Some("Sign-in stopped.".into())));
            return;
        }
        Ended::TimedOut => {
            let msg =
                "The sign-in took too long and was stopped. Start it again when you're ready.";
            session.update(|s| s.finish(Phase::Failed, Some(false), Some(msg.into())));
            return;
        }
        Ended::Quiet => None,
        Ended::Exited(code) => code,
    };
    session.update(|s| s.set_phase(Phase::Verifying));
    if account.provider == Provider::Gemini {
        let profile = gemini_profile(account);
        let check = if account.is_system {
            gemini::check_profile_usage(&profile).await
        } else {
            gemini::check_usage(account).await
        };
        if let Err(e) = signin::finish_gemini(&check, &profile) {
            session.update(|s| s.finish(Phase::Failed, Some(false), Some(capitalize(&e))));
            let _ = remote.core().check_account(&account.id).await;
            return;
        }
    }
    // Emits account_updated with the fresh status.
    let checked = remote.core().check_account(&account.id).await;
    let status = checked.as_ref().ok().and_then(|a| a.status.clone());
    let signed_in = status.as_ref().is_some_and(|s| s.logged_in);
    let exited_badly = !matches!(code, Some(0) | None);
    if signed_in {
        let detail = status
            .as_ref()
            .and_then(|s| s.email.clone().or_else(|| s.label.clone()));
        let msg = match detail {
            Some(d) => format!("Signed in to {tool} ({d})."),
            None => format!("Signed in to {tool}."),
        };
        session.update(|s| s.finish(Phase::Done, Some(true), Some(msg)));
    } else {
        let why = status.and_then(|s| s.error).map(|e| format!(": {e}"));
        let msg = if exited_badly {
            format!(
                "The sign-in to {tool} didn't finish (exit code {}){}",
                code.unwrap_or_default(),
                why.unwrap_or_else(|| ".".into())
            )
        } else {
            format!(
                "{} still shows as signed out{}",
                account.name,
                why.unwrap_or_else(|| ".".into())
            )
        };
        session.update(|s| s.finish(Phase::Failed, Some(false), Some(msg)));
    }
}

/// The sign-in's view once it changed past `after` (waits up to 20 s), or now.
pub(crate) async fn status(id: &str, after: Option<u64>) -> Result<View> {
    let s = session(id)?;
    Ok(s.wait_past(after, STATUS_WAIT).await)
}

/// Types the code the provider's page showed into the tool.
pub(crate) fn send_code(id: &str, code: &str) -> Result<()> {
    let code = code.trim();
    if code.is_empty() {
        bail!("Paste the code first.");
    }
    if code.len() > MAX_CODE || code.chars().any(char::is_control) {
        bail!("That doesn't look like a sign-in code.");
    }
    let s = session(id)?;
    if !s.running() {
        bail!("That sign-in has ended. Start it again from Accounts.");
    }
    s.control
        .send(Control::Code(code.to_string()))
        .map_err(|_| anyhow!("That sign-in has ended. Start it again from Accounts."))
}

/// Stops the sign-in.
pub(crate) fn cancel(id: &str) -> Result<()> {
    let s = session(id)?;
    let _ = s.control.send(Control::Cancel);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(provider: Provider) -> State {
        State::new("signin-1", "acc", provider, "claude auth login".into())
    }

    #[test]
    fn a_link_moves_the_flow_to_waiting_and_codes_are_hidden() {
        let mut s = state(Provider::Claude);
        assert_eq!(s.phase(), Phase::Starting);
        assert!(s.view().asks_for_code, "Claude asks for a code");
        s.output(b"Opening browser\r\nIf the browser didn't open, visit:\r\nhttps://claude.ai/oau");
        assert_eq!(s.phase(), Phase::Starting, "half a link isn't enough yet");
        s.output(b"th/authorize?x=1\r\n");
        assert_eq!(s.phase(), Phase::Waiting);
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://claude.ai/oauth/authorize?x=1"),
            "a link split over two reads is read whole"
        );
        let mut s = state(Provider::Claude);
        s.output(b"visit:\r\n\x1b]8;;https://claude.ai/oauth/authorize?x=1\x07https://claude.ai/oauth/authorize?x=1\x1b]8;;\x07\r\nPaste code here if prompted > ");
        assert_eq!(s.phase(), Phase::Waiting);
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://claude.ai/oauth/authorize?x=1")
        );
        s.code_sent("secret-code-123#state");
        s.output(b"secret-code");
        s.output(b"-123#state\r\nLogin successful\r\n");
        assert!(s.view().code_sent);
        assert!(
            !s.view().log.contains("secret-code-123"),
            "{}",
            s.view().log
        );
        assert!(s.view().log.contains(HIDDEN));
        assert!(s.view().log.contains("Login successful"));
    }

    #[test]
    fn device_codes_are_read_and_need_no_paste() {
        let mut s = state(Provider::Codex);
        s.output("1. Open this link\n   https://auth.openai.com/codex/device\n\n2. Enter this one-time code (expires in 15 minutes)\n   WXYZ-12345\n".as_bytes());
        let v = s.view();
        assert_eq!(v.flow, "device_code");
        assert_eq!(v.phase, Phase::Waiting);
        assert_eq!(v.device_code.as_deref(), Some("WXYZ-12345"));
        assert!(!v.asks_for_code);
    }

    #[test]
    fn split_characters_wait_for_the_rest_and_the_log_is_capped() {
        let mut s = state(Provider::Grok);
        let arrow = "→".as_bytes();
        s.output(&arrow[..1]);
        s.output(&arrow[1..]);
        assert_eq!(s.view().log, "→");
        for _ in 0..3000 {
            s.output(b"0123456789\n");
        }
        assert!(s.view().log.len() <= LOG_MAX);
    }

    #[test]
    fn a_real_sign_in_link_replaces_an_earlier_other_link() {
        let mut s = state(Provider::Grok);
        s.output(b"Update: https://github.com/o/t/releases/latest\n");
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://github.com/o/t/releases/latest"),
            "an unknown tool's only link is shown for now"
        );
        s.output(b"Open https://auth.example.com/device \n");
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://auth.example.com/device")
        );
        s.output(b"Docs: https://github.com/o/t/releases/latest\n");
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://auth.example.com/device"),
            "a worse link never replaces it"
        );
        // A tool whose sign-in site is known never shows another link at all.
        let mut s = state(Provider::Codex);
        s.output(b"Update available: https://github.com/openai/codex/releases/latest\n");
        assert_eq!(s.view().url, None);
        assert_eq!(s.phase(), Phase::Starting);
        s.output(b"1. Open https://auth.openai.com/codex/device\n");
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://auth.openai.com/codex/device")
        );
        assert_eq!(s.phase(), Phase::Waiting);
    }

    #[test]
    fn escape_sequences_split_between_reads_are_read_whole() {
        // Claude's OSC 8 link, cut right after its start.
        let mut s = state(Provider::Claude);
        s.output(b"visit:\r\n\x1b]");
        s.output(b"8;;https://claude.ai/oauth/authorize?x=1\x07https://claude.ai/oauth/authorize?x=1\x1b]8;;\x07\r\n");
        assert_eq!(
            s.view().url.as_deref(),
            Some("https://claude.ai/oauth/authorize?x=1")
        );
        assert!(!s.view().log.contains("8;;"), "{:?}", s.view().log);
        // Codex's coloured device code, cut inside the colour.
        let mut s = state(Provider::Codex);
        s.output(b"2. Enter this one-time code\n   \x1b[9");
        s.output(b"4mWXYZ-12345\x1b[0m\n");
        assert_eq!(s.view().device_code.as_deref(), Some("WXYZ-12345"));
        // One that never ends doesn't hold the output back for ever.
        let mut s = state(Provider::Grok);
        s.output(b"\x1b]0;");
        s.output(&[b'x'; ESCAPE_MAX + 10]);
        s.output(b"\nafter\n");
        assert!(s.view().log.contains("after"), "{:?}", s.view().log);
    }

    #[test]
    fn requests_at_once_start_one_sign_in_per_account() {
        // The gap is tiny: many rounds, each with threads spinning up to the same moment.
        for _ in 0..200 {
            let account = format!("acc-race-{}", uuid::Uuid::new_v4());
            let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    let (account, go) = (account.clone(), go.clone());
                    std::thread::spawn(move || {
                        while !go.load(std::sync::atomic::Ordering::Acquire) {
                            std::hint::spin_loop();
                        }
                        let (session, control) = running_or_new(&account, Provider::Codex);
                        (session.view().id, control.is_some())
                    })
                })
                .collect();
            go.store(true, std::sync::atomic::Ordering::Release);
            let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            SESSIONS.lock().retain(|_, s| s.account_id != account);
            assert_eq!(results.iter().filter(|(_, new)| *new).count(), 1);
            assert!(results.windows(2).all(|w| w[0].0 == w[1].0), "{results:?}");
        }
    }

    #[test]
    fn the_first_end_wins() {
        let mut s = state(Provider::Claude);
        s.finish(Phase::Cancelled, None, Some("Sign-in stopped.".into()));
        s.finish(Phase::Done, Some(true), None);
        s.set_phase(Phase::Waiting);
        assert_eq!(s.phase(), Phase::Cancelled);
        assert_eq!(s.view().signed_in, None);
    }

    #[tokio::test]
    async fn a_stuck_install_stops_on_cancel_or_after_the_limit() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(Control::Code("ignored".into())).unwrap();
        tx.send(Control::Cancel).unwrap();
        let out = install_or_stop(
            std::future::pending::<()>(),
            &mut rx,
            Duration::from_secs(60),
        );
        assert!(matches!(out.await, Installed::Cancelled));
        let out = install_or_stop(
            std::future::pending::<()>(),
            &mut rx,
            Duration::from_millis(20),
        );
        assert!(matches!(out.await, Installed::TimedOut));
        let out = install_or_stop(async { 7 }, &mut rx, Duration::from_secs(60));
        assert!(matches!(out.await, Installed::Done(7)));
    }

    #[cfg(unix)]
    mod fake_clis {
        use super::*;
        use std::path::Path;

        /// A temp folder with an executable script in it, removed on drop.
        struct Fake {
            dir: PathBuf,
            program: PathBuf,
        }

        impl Fake {
            fn new(script: &str) -> Fake {
                use std::os::unix::fs::PermissionsExt;
                let dir = std::env::temp_dir().join(format!(
                    "kvt-fake-signin-{}-{}",
                    std::process::id(),
                    uuid::Uuid::new_v4()
                ));
                std::fs::create_dir_all(&dir).unwrap();
                let program = dir.join("fake-cli");
                std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
                Fake { dir, program }
            }

            fn plan(&self) -> Plan {
                Plan {
                    program: self.program.clone(),
                    args: vec![],
                    env: vec![("OUT".into(), self.dir.to_string_lossy().into_owned())],
                    env_remove: vec![],
                }
            }

            fn dir(&self) -> &Path {
                &self.dir
            }
        }

        impl Drop for Fake {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.dir);
            }
        }

        fn quick() -> Limits {
            Limits {
                // Longer than `waiting` waits: a slow machine fails there, with what it saw.
                total: Duration::from_secs(120),
                quiet: Duration::from_millis(300),
                after_code: Duration::from_secs(5),
            }
        }

        /// Waits for the link (drive itself never finishes the phase: give up after a while).
        async fn waiting(session: &Session) -> View {
            let until = Instant::now() + Duration::from_secs(60);
            let mut v = session.view();
            while v.phase != Phase::Waiting {
                assert!(Instant::now() < until, "no link: {v:?}");
                v = session
                    .wait_past(Some(v.version), Duration::from_secs(5))
                    .await;
                assert!(!v.phase.finished(), "{v:?}");
            }
            v
        }

        /// Prints a link like `claude auth login`, reads a code, and exits 0 for the right one.
        const PASTE: &str = r#"printf 'Opening browser to sign in...\r\nIf the browser did not open, visit:\r\nhttps://claude.ai/oauth/authorize?state=abc\r\nPaste code here if prompted > '
read code
echo "$code" > "$OUT/got"
[ "$code" = "good-code" ] && { printf 'Login successful.\r\n'; exit 0; }
printf 'Invalid code\r\n'; exit 1"#;

        #[tokio::test]
        async fn paste_code_flow_types_the_code_and_reports_the_exit() {
            let fake = Fake::new(PASTE);
            let (session, mut control) = Session::new(State::new(
                "signin-t1",
                "acc",
                Provider::Claude,
                String::new(),
            ));
            let s = session.clone();
            let driver = tokio::spawn(async move {
                drive(&s, fake_plan(&fake), quick(), &mut control)
                    .await
                    .map(|e| (e, fake))
            });
            let v = waiting(&session).await;
            assert_eq!(
                v.url.as_deref(),
                Some("https://claude.ai/oauth/authorize?state=abc")
            );
            assert!(v.asks_for_code);
            session
                .control
                .send(Control::Code("good-code".into()))
                .unwrap();
            let (ended, fake) = driver.await.unwrap().unwrap();
            assert_eq!(ended, Ended::Exited(Some(0)));
            assert_eq!(
                std::fs::read_to_string(fake.dir().join("got"))
                    .unwrap()
                    .trim(),
                "good-code"
            );
            let v = session.view();
            assert!(v.code_sent);
            assert!(
                !v.log.contains("good-code"),
                "the code is hidden: {}",
                v.log
            );
            assert!(v.log.contains("Login successful"), "{}", v.log);
        }

        fn fake_plan(fake: &Fake) -> Plan {
            fake.plan()
        }

        #[tokio::test]
        async fn cancel_stops_the_program() {
            let fake = Fake::new(PASTE);
            let (session, mut control) = Session::new(State::new(
                "signin-t2",
                "acc",
                Provider::Claude,
                String::new(),
            ));
            let s = session.clone();
            let plan = fake.plan();
            let driver = tokio::spawn(async move { drive(&s, plan, quick(), &mut control).await });
            waiting(&session).await;
            session.control.send(Control::Cancel).unwrap();
            assert_eq!(driver.await.unwrap().unwrap(), Ended::Cancelled);
            assert!(!fake.dir().join("got").exists());
        }

        #[tokio::test]
        async fn a_sign_in_that_takes_too_long_is_stopped() {
            let fake = Fake::new("echo 'visit https://auth.example.com/device'; sleep 60");
            let (session, mut control) = Session::new(State::new(
                "signin-t3",
                "acc",
                Provider::Codex,
                String::new(),
            ));
            let limits = Limits {
                total: Duration::from_millis(800),
                ..quick()
            };
            let ended = drive(&session, fake.plan(), limits, &mut control)
                .await
                .unwrap();
            assert_eq!(ended, Ended::TimedOut);
        }

        #[tokio::test]
        async fn gemini_is_stopped_once_quiet_after_the_code() {
            // Like Antigravity CLI: prints a link, reads the code, then sits at its prompt.
            let fake = Fake::new(
                r#"printf 'Sign in: https://accounts.google.com/o/oauth2/auth?x=1\r\nEnter the authorization code: '
read code
printf '> '
sleep 60"#,
            );
            let (session, mut control) = Session::new(State::new(
                "signin-t4",
                "acc",
                Provider::Gemini,
                String::new(),
            ));
            let s = session.clone();
            let plan = fake.plan();
            let driver = tokio::spawn(async move { drive(&s, plan, quick(), &mut control).await });
            waiting(&session).await;
            session.control.send(Control::Code("4/abc".into())).unwrap();
            assert_eq!(driver.await.unwrap().unwrap(), Ended::Quiet);
        }

        #[tokio::test]
        async fn device_flow_exits_by_itself() {
            let fake = Fake::new(
                r#"printf '1. Open https://auth.openai.com/codex/device\n2. Enter this one-time code\n   ABCD-EFGH\n'
sleep 0.5
echo 'Successfully logged in'"#,
            );
            let (session, mut control) = Session::new(State::new(
                "signin-t5",
                "acc",
                Provider::Codex,
                String::new(),
            ));
            let ended = drive(&session, fake.plan(), quick(), &mut control)
                .await
                .unwrap();
            assert_eq!(ended, Ended::Exited(Some(0)));
            let v = session.view();
            assert_eq!(v.device_code.as_deref(), Some("ABCD-EFGH"));
            assert!(v.log.contains("Successfully logged in"));
        }
    }
}
