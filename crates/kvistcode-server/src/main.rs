//! `kvistcode-server`: Kvistcode without a window. Boots the same core the desktop app uses
//! (agents, queue, schedules, triggers), serves the phone app and the desktop app's own UI
//! from `kvistcode-remote`, and is paired and controlled from any browser, voice and preview
//! panes included. It sends the same background alerts as the desktop app (Slack, Discord,
//! webhooks, phone pushes). No tray, hotkeys, OS notifications or sounds: those belong to the
//! desktop shell.

mod admin;
mod args;
mod banner;
mod lock;
mod maintenance;
mod restart;
mod signin;
mod tls;
#[cfg(unix)]
mod update;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kvistcode_core::{Account, Core, EventSink, KvistcodeEvent};
use kvistcode_remote::Remote;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tracing::{info, warn};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Total time allowed for a clean shutdown before the process exits anyway.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(20);
/// How long stopping waits for alerts still being sent.
const ALERTS_DEADLINE: Duration = Duration::from_secs(10);
/// How often accounts that aren't signed in are checked again (a sign-in over SSH).
const RECHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// How long [`check_accounts`] waits for the tools to answer.
const CHECK_WAIT: Duration = Duration::from_secs(45);

fn main() {
    // Claude agents started by the server run their hooks with this binary (`current_exe`):
    // `filter-output` and `helper-model`. Handled before anything else starts.
    if let Some(code) = kvistcode_core::token_saver::run_hook_from_args(std::env::args().skip(1)) {
        std::process::exit(code);
    }
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("kvistcode-server: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{}", args::HELP);
        return;
    }
    if args.version {
        println!("kvistcode-server {VERSION}");
        return;
    }
    kvistcode_core::providers::set_headless(true);
    // The core reads the variable (it can't see these flags): no account probes after turns.
    // Sound here: no other thread exists yet.
    if args.no_tool_updates {
        std::env::set_var("KVISTCODE_NO_TOOL_UPDATES", "1");
    }
    let data_dir = match args.data_dir.clone().or_else(default_data_dir) {
        Some(d) => d,
        None => fail("couldn't find a data folder; pass --data-dir"),
    };

    if args.pair {
        match admin::request(&data_dir, args.full) {
            Ok(link) => {
                print!(
                    "{}",
                    banner::pairing(
                        &link.url,
                        link.expires_at,
                        args.data_dir.as_deref(),
                        args.full
                    )
                );
                if let Some(fingerprint) = &link.fingerprint {
                    print!("\n{}", banner::fingerprint(fingerprint));
                }
                if args.full {
                    println!("This link gives full access: pair only a device you trust.");
                }
            }
            Err(e) => fail(&e),
        }
        return;
    }
    if args.update {
        run_update(&data_dir, args.now);
        return;
    }
    if args.status {
        match admin::status(&data_dir) {
            Ok(text) => print!("{text}"),
            Err(e) => fail(&e),
        }
        return;
    }
    if args.rollback {
        run_rollback(&data_dir);
        return;
    }
    if args.unpair_all {
        match admin::unpair_all(&data_dir) {
            Ok(()) => println!(
                "Every paired browser and phone is signed out. Run `kvistcode-server --pair` for a new link."
            ),
            Err(e) => fail(&e),
        }
        return;
    }

    if let Err(e) = private_dir(&data_dir) {
        fail(&e);
    }
    // No lock and no database: the server is usually running on this folder meanwhile.
    if let Some(provider) = args.sign_in {
        // PATH as the server sets it up (before any thread exists, see below).
        if !args.no_tool_updates {
            kvistcode_core::providers::augment_path_cached(Some(&data_dir));
        }
        kvistcode_core::toolchain::add_managed_paths(&data_dir);
        kvistcode_core::providers::set_data_dir(&data_dir);
        std::process::exit(signin::run(provider, &data_dir, !args.no_tool_updates));
    }
    let _lock = match lock::DataDirLock::take(&data_dir) {
        Ok(l) => l,
        Err(e) => fail(&e),
    };

    // PATH is process-global and changing it is only sound before any other thread exists
    // (the runtime and the log writer start some), so it comes first, as in the desktop app.
    // (--no-tool-updates skips the login shell probe: it runs the user's shell profile.)
    let path_cached =
        !args.no_tool_updates && kvistcode_core::providers::augment_path_cached(Some(&data_dir));
    kvistcode_core::toolchain::add_managed_paths(&data_dir);
    if path_cached {
        kvistcode_core::providers::spawn_login_path_refresh(&data_dir);
    }

    let _log_guard = init_logging(&data_dir.join("logs"));
    info!(version = VERSION, data_dir = %data_dir.display(), "starting kvistcode-server");
    // A new version that failed to start twice in a row: back to the one it replaced.
    #[cfg(unix)]
    if let Some(failed) = restart::count_start(&data_dir) {
        warn!(%failed, "this version failed to start twice; going back to the previous one");
        match update::current_exe()
            .ok_or_else(|| "couldn't tell where kvistcode-server is installed".to_string())
            .and_then(|exe| update::roll_back(&exe))
        {
            Ok(previous) => {
                info!(%previous, "rolled back; starting it");
                restart::skip_version(&data_dir, &failed);
                restart::retry_resume(&data_dir);
                restart::end(&data_dir, restart::Stop::Rollback { failed });
                drop(_lock);
                drop(_log_guard);
                restart_in_place();
                fail("couldn't start the earlier version; start kvistcode-server again");
            }
            Err(e) => warn!("couldn't go back to the previous version: {e}"),
        }
    }
    let start = restart::begin(&data_dir);
    info!(why = %start.last_restart, "this start");

    // No OS keychain on most servers: keep secrets in a private file in the data folder.
    // (`KVISTCODE_SECRETS=memory` still wins; that is for tests.)
    if std::env::var_os("KVISTCODE_SECRETS").is_none_or(|v| v != "memory") {
        if let Err(e) = kvistcode_core::use_file_secrets(data_dir.join("secrets.json")) {
            fail(&format!("{e:#}"));
        }
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => fail(&format!("couldn't start the async runtime: {e}")),
    };
    let (code, restart) = match runtime.block_on(run(args, data_dir.clone(), start)) {
        Ok(restart) => {
            if restart {
                restart::end(&data_dir, restart::Stop::Update);
            } else {
                restart::end(&data_dir, restart::Stop::Stopped);
                // It started and stopped cleanly: an update to it is good.
                #[cfg(unix)]
                restart::proven(&data_dir);
            }
            (0, restart)
        }
        Err(e) => {
            eprintln!("kvistcode-server: {e:#}");
            (1, false)
        }
    };
    // Agent processes are already stopped; don't wait for stray runtime tasks.
    runtime.shutdown_timeout(Duration::from_secs(2));
    if restart {
        drop(_log_guard);
        restart_in_place();
    }
    std::process::exit(code);
}

/// `--update`: through the running server if there is one, else by replacing the file.
#[cfg(unix)]
fn run_update(data_dir: &Path, now: bool) {
    println!("Looking for a newer version...");
    match admin::update(data_dir, now) {
        Ok(Some(v)) if now => println!("Kvistcode {v} is installed. The server is restarting into it now."),
        Ok(Some(v)) => println!(
            "Kvistcode {v} is installed. The server restarts into it by itself once no agent is working (or now, with --update --now)."
        ),
        Ok(None) => println!("Kvistcode {VERSION} is the latest version."),
        Err(Some(e)) => fail(&e),
        Err(None) => {
            let Some(exe) = update::current_exe() else {
                fail("couldn't tell where kvistcode-server is installed");
            };
            match update::update_file(&exe) {
                Ok(Some(v)) => {
                    restart::mark_pending(data_dir, &v);
                    println!(
                        "Kvistcode {v} is installed. Start it again with `kvistcode-server` (or `systemctl --user restart kvistcode-server`)."
                    )
                }
                Ok(None) => println!("Kvistcode {VERSION} is the latest version."),
                Err(e) => fail(&e),
            }
        }
    }
}

#[cfg(not(unix))]
fn run_update(_: &Path, _: bool) {
    fail("--update isn't supported on this system; download the new version by hand");
}

/// `--rollback`: puts back the version the last update replaced.
#[cfg(unix)]
fn run_rollback(data_dir: &Path) {
    let Some(exe) = update::current_exe() else {
        fail("couldn't tell where kvistcode-server is installed");
    };
    match update::roll_back(&exe) {
        Ok(previous) => {
            // Not again by itself: an update to the same version would undo this.
            restart::skip_version(data_dir, VERSION);
            restart::proven(data_dir);
            let running = admin::is_running(data_dir);
            println!(
                "Kvistcode {previous} is back in place of {VERSION}. {}",
                if running {
                    "Restart the server to run it: `systemctl --user restart kvistcode-server`, or stop it and start `kvistcode-server` again."
                } else {
                    "Start it with `kvistcode-server` (or `systemctl --user start kvistcode-server`)."
                }
            );
        }
        Err(e) => fail(&e),
    }
}

#[cfg(not(unix))]
fn run_rollback(_: &Path) {
    fail("--rollback isn't supported on this system; download the earlier version by hand");
}

/// Runs the freshly installed binary in this process (same pid, same arguments).
fn restart_in_place() {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Some(exe) = update::current_exe() {
            let err = std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .exec();
            fail(&format!("couldn't restart into the new version: {err}"));
        }
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("kvistcode-server: {msg}");
    std::process::exit(1);
}

/// `kvistcode-server` in the user's data folder: never the desktop app's own folder, so the
/// two never share a database.
fn default_data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("kvistcode-server"))
}

struct ChannelSink(UnboundedSender<KvistcodeEvent>);

impl EventSink for ChannelSink {
    fn emit(&self, event: KvistcodeEvent) {
        // Only fails once the pump is gone (shutting down).
        let _ = self.0.send(event);
    }
}

/// Runs until stopped. `Ok(true)`: an update was installed; restart into it.
async fn run(args: args::Args, data_dir: PathBuf, start: restart::Start) -> anyhow::Result<bool> {
    let handle = tokio::runtime::Handle::current();
    let (tx, mut rx) = unbounded_channel::<KvistcodeEvent>();
    let sink: Arc<dyn EventSink> = Arc::new(ChannelSink(tx));
    // A new install: no database yet.
    let fresh = !data_dir.join("armada.db").exists();
    let core = Core::open(data_dir.clone(), sink)?;
    let remote = Remote::new(
        core.clone(),
        VERSION.to_string(),
        data_dir.clone(),
        handle.clone(),
    );
    remote.set_headless(true);
    remote.set_server_run(kvistcode_remote::server_status::ServerRun {
        started_at: start.started_at,
        last_restart: start.last_restart.clone(),
    });
    // `--https`: LAN access with the server's own certificate, kept in the data folder.
    remote.set_certificates(Some(Arc::new(tls::Store::new(&data_dir))));
    // Wakes the tool maintenance when an agent needs a tool that isn't installed yet.
    // (--no-tool-updates installs nothing.)
    let install_now = (!args.no_tool_updates).then(|| Arc::new(tokio::sync::Notify::new()));
    // Background alerts as the desktop sends them (webhooks and phone pushes; no window, so
    // no OS notifications or sounds).
    let attention = Arc::new(kvistcode_remote::attention::Engine::headless(core.clone()));
    {
        // Phone pushes open the agent in the browser, where the server is reached.
        let remote = remote.clone();
        attention.set_link_base(move || remote.public_url());
    }

    // Core events to connected browsers, merged like the desktop does for its window.
    // `stop_pump`: on shutdown the pump hands what is still queued to the alerts, then ends.
    let stop_pump = Arc::new(tokio::sync::Notify::new());
    let pump = {
        let remote = remote.clone();
        let install_now = install_now.clone();
        let dir = data_dir.clone();
        let attention = attention.clone();
        let stop = stop_pump.clone();
        tokio::spawn(async move {
            loop {
                let first = tokio::select! {
                    event = rx.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                    _ = stop.notified() => {
                        // An agent that just asked or finished still gets its alert.
                        while let Ok(event) = rx.try_recv() {
                            attention.on_event(&event);
                        }
                        break;
                    }
                };
                let mut batch = vec![first];
                while batch.len() < 512 {
                    match rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                for event in &batch {
                    attention.on_event(event);
                }
                if let Some(wake) = &install_now {
                    if batch.iter().any(|e| maintenance::should_wake(e, &dir)) {
                        wake.notify_one();
                    }
                }
                let streaming = batch.iter().any(|e| {
                    matches!(
                        e,
                        KvistcodeEvent::TextDelta { .. } | KvistcodeEvent::TerminalOutput { .. }
                    )
                });
                for event in kvistcode_remote::coalesce::coalesce(batch) {
                    remote.publish(&event);
                }
                if streaming {
                    tokio::time::sleep(Duration::from_millis(16)).await;
                }
            }
        })
    };

    kvistcode_remote::triggers::start(&core, &handle);

    // The flags decide how the server is reached on every start; the port falls back to the
    // saved one.
    let settings = core.update_settings(|s| {
        s.remote.enabled = true;
        s.remote.lan = args.lan;
        s.remote.tailscale = args.tailscale;
        s.remote.https = args.https;
        if let Some(port) = args.port {
            s.remote.port = port;
        }
        // Nobody may be at the server when it restarts (after an update, a reboot): new
        // installs pick up interrupted work by themselves. Existing ones keep their choice.
        if fresh {
            s.auto_resume = true;
        }
    })?;
    // The `--pair` socket first: a script that waits for the port can pair right away.
    #[cfg(unix)]
    let admin_socket = admin::bind(&data_dir)
        .map_err(|e| warn!("`kvistcode-server --pair` won't work: {e:#}"))
        .ok();
    remote.apply(&settings.remote).await;
    if let Some(error) = remote.status().error {
        #[cfg(unix)]
        let _ = std::fs::remove_file(admin::socket_path(&data_dir));
        remote.shutdown().await;
        anyhow::bail!("{error}");
    }
    // The loopback MCP server agents and tools on this machine can use (Settings → Projects,
    // opt-in), as in the desktop app.
    let local_mcp =
        kvistcode_remote::local_mcp_server::LocalMcpServer::new(core.clone(), data_dir.clone());
    local_mcp.apply(&settings.local_mcp).await;
    remote.set_local_mcp(local_mcp.clone());

    let mut background = vec![];
    // Re-pings approvals left waiting (stopped with the other background tasks).
    background.push(attention.spawn_escalation(&handle));
    {
        // The agents the last restart for an update cut off resume whatever `auto_resume` says.
        let cut_off = restart::take_resume(&data_dir);
        let (core, attention, dir) = (core.clone(), attention.clone(), data_dir.clone());
        let rolled_back_from = start.rolled_back_from.clone();
        background.push(tokio::spawn(async move {
            let watched = core.startup_resuming(&cut_off).await;
            if let Some(failed) = rolled_back_from {
                let body = format!(
                    "Kvistcode {failed} failed to start twice, so the server went back to {VERSION}. It won't install {failed} by itself again."
                );
                let attention = attention.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    attention.server_notice("Kvistcode update failed to start", &body, true)
                })
                .await;
            }
            if cut_off.is_empty() {
                return;
            }
            let mut resumed = 0;
            for (_, task) in watched {
                if task.await.unwrap_or(false) {
                    resumed += 1;
                }
            }
            restart::resume_done(&dir);
            let body = resumed_text(resumed, cut_off.len());
            info!("{body}");
            let _ = tokio::task::spawn_blocking(move || {
                attention.server_notice(
                    &format!("Kvistcode restarted for an update to {VERSION}"),
                    &body,
                    false,
                )
            })
            .await;
        }));
    }
    #[cfg(unix)]
    {
        // Served this long: the update that brought this version is good.
        let dir = data_dir.clone();
        background.push(tokio::spawn(async move {
            tokio::time::sleep(restart::PROVEN_AFTER).await;
            restart::proven(&dir);
        }));
    }
    if args.no_tool_updates {
        info!("--no-tool-updates: not installing tools or checking sign-ins");
    } else {
        // Every account at startup, then the ones that aren't signed in now and then, so a
        // sign-in done over SSH shows up. (Those don't run the usage checks.)
        let core = core.clone();
        background.push(tokio::spawn(async move {
            check_accounts(&core, true).await;
            loop {
                tokio::time::sleep(RECHECK_EVERY).await;
                check_accounts(&core, false).await;
            }
        }));
    }
    if let Some(wake) = install_now {
        background.push(maintenance::spawn(core.clone(), data_dir.clone(), wake));
        let (core, dir) = (core.clone(), data_dir.clone());
        background.push(tokio::spawn(async move {
            maintenance::refresh(&core, &dir).await
        }));
    }
    {
        // Follow network changes (new LAN address, Tailscale coming up).
        let remote = remote.clone();
        background.push(tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                remote.refresh().await;
            }
        }));
    }
    // Updates: checked every few hours and, unless --no-auto-update, installed when idle.
    // (--no-tool-updates turns them off: tests and sandboxes stay offline.)
    #[cfg(unix)]
    let updater = (!args.no_tool_updates).then(|| {
        let updater = update::Updater::new(core.clone(), !args.no_auto_update);
        remote.set_updater(Arc::new(update::WebHandle(updater.clone())));
        background.push(updater.spawn_background());
        updater
    });
    #[cfg(not(unix))]
    let _ = args.no_auto_update; // no self-update off Unix
    #[cfg(unix)]
    let restart = updater.as_ref().map(|u| u.restart.clone());
    #[cfg(not(unix))]
    let restart: Option<Arc<tokio::sync::Notify>> = None;
    let checks = (!args.no_tool_updates).then(|| core.clone());
    #[cfg(unix)]
    if let Some(listener) = admin_socket {
        background.push(admin::serve(listener, remote.clone(), checks, updater));
    }
    #[cfg(not(unix))]
    if let Err(e) = admin::serve(&data_dir, remote.clone(), checks) {
        warn!("`kvistcode-server --pair` won't work: {e:#}");
    }

    // Listening for Ctrl+C and SIGTERM first: a stop while the startup text still waits (up
    // to 20s for Tailscale) ends agents and cleans up like any other.
    let restarting = tokio::select! {
        biased;
        _ = wait_for_stop() => false,
        _ = async {
            print_startup(&remote, &args, &settings.remote.port).await;
            match &restart {
                Some(r) => r.notified().await,
                None => std::future::pending().await,
            }
        } => true,
    };
    info!(restarting, "stopping");
    if restarting {
        println!("Restarting into the new version: ending agents first.");
    } else {
        println!("Stopping: ending agents and closing the server.");
    }
    let stopped = tokio::time::timeout(SHUTDOWN_DEADLINE, async {
        for task in &background {
            task.abort();
        }
        stop_pump.notify_one();
        let _ = tokio::time::timeout(Duration::from_secs(2), pump).await;
        // Alerts already on their way (and those the rate limit holds back) finish meanwhile.
        let alerts = {
            let attention = attention.clone();
            tokio::task::spawn_blocking(move || attention.finish_sending(ALERTS_DEADLINE))
        };
        #[cfg(unix)]
        let _ = std::fs::remove_file(admin::socket_path(&data_dir));
        remote.shutdown().await;
        local_mcp.shutdown().await;
        // Browser terminals and previews: one short grace period, then a hard kill.
        let _ = tokio::task::spawn_blocking(kvistcode_remote::commands::streaming::shutdown).await;
        info!("shutting down agents");
        let interrupted_before = interrupted(&core);
        if tokio::time::timeout(Duration::from_secs(10), core.shutdown())
            .await
            .is_err()
        {
            warn!("core shutdown timed out");
        }
        if restarting {
            // The agents this restart cut off (an approval nobody answered, or --now) carry
            // on in the new version.
            let cut_off: Vec<String> = interrupted(&core)
                .into_iter()
                .filter(|id| !interrupted_before.contains(id))
                .collect();
            if !cut_off.is_empty() {
                info!(agents = cut_off.len(), "resuming these after the restart");
            }
            restart::save_resume(&data_dir, &cut_off);
        }
        if !matches!(alerts.await, Ok(true)) {
            warn!("some alerts were still being sent at exit");
        }
    })
    .await;
    if stopped.is_err() {
        warn!("shutdown took too long; exiting anyway");
    }
    // Anything still alive (a stuck handshake): end its whole process tree.
    let _ = tokio::task::spawn_blocking(kvistcode_core::kill_all_children).await;
    Ok(restarting)
}

/// Agents marked interrupted, archived ones aside.
fn interrupted(core: &Core) -> std::collections::HashSet<String> {
    core.agents()
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.status == kvistcode_core::AgentStatus::Interrupted && !a.archived)
        .map(|a| a.id)
        .collect()
}

/// The alert after a restart for an update: how many of the `total` cut-off agents resumed.
fn resumed_text(resumed: usize, total: usize) -> String {
    let agents = |n: usize| if n == 1 { "agent" } else { "agents" };
    if resumed == total {
        format!("{resumed} {} resumed.", agents(resumed))
    } else {
        format!(
            "{resumed} of {total} {} resumed. Open Kvistcode to continue the rest.",
            agents(total)
        )
    }
}

/// Checks the sign-in of every account (`all`) or of those [`needs_recheck`], each in its own
/// task, and returns once they are done or after [`CHECK_WAIT`].
async fn check_accounts(core: &Core, all: bool) {
    let checks: Vec<_> = core
        .accounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|a| all || needs_recheck(a))
        .map(|account| {
            let core = core.clone();
            tokio::spawn(async move {
                if let Err(e) = core.check_account(&account.id).await {
                    warn!(account = %account.id, "account check failed: {e:#}");
                }
            })
        })
        .collect();
    let _ = tokio::time::timeout(CHECK_WAIT, async {
        for check in checks {
            let _ = check.await;
        }
    })
    .await;
}

/// Not signed in, or never checked: cheap to ask again (signed-in ones would also fetch usage).
fn needs_recheck(account: &Account) -> bool {
    account.status.as_ref().is_none_or(|s| !s.logged_in)
}

async fn print_startup(remote: &Arc<Remote>, args: &args::Args, port: &u16) {
    // Over Tailscale the link only exists once Tailscale Serve is up.
    let mut link = remote.pairing_link();
    if link.is_none() && args.tailscale {
        println!("Waiting for Tailscale Serve to come up...");
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            remote.refresh().await;
            link = remote.pairing_link();
            if link.is_some() {
                break;
            }
        }
    }
    let status = remote.status();
    println!("Kvistcode server {VERSION} is running.");
    match status.url.as_deref() {
        Some(url) => println!("Address: {url}"),
        None => println!("Address: not available yet (port {port})"),
    }
    if let Some(fingerprint) = &status.tls_fingerprint {
        println!();
        print!("{}", banner::fingerprint(fingerprint));
    }
    if let Some(ts) = status.tailscale.as_ref().filter(|t| t.url.is_none()) {
        if let Some(message) = ts.message.as_deref().filter(|m| !m.is_empty()) {
            println!("Tailscale: {message}");
        }
        if let Some(command) = &ts.command {
            println!("  Try: {command}");
        }
    }
    println!();
    // Under systemd stdout goes to the journal, which others may read: the link (an owner
    // token for whoever uses it first) is only shown on a terminal.
    let terminal = std::io::IsTerminal::is_terminal(&std::io::stdout());
    match link.filter(|_| terminal) {
        Some((url, expires_at)) => print!(
            "{}",
            banner::pairing(&url, expires_at, args.data_dir.as_deref(), false)
        ),
        None if !terminal => print!("{}", banner::pair_hint(args.data_dir.as_deref())),
        None => {
            println!("No pairing link yet. Run `kvistcode-server --pair` in a moment to get one.")
        }
    }
    println!("\nPress Ctrl+C to stop.");
}

/// Returns on SIGINT, SIGTERM or SIGHUP (Ctrl+C elsewhere). SIGHUP only when it wasn't
/// ignored at startup: under `nohup` closing the terminal must not stop the server.
async fn wait_for_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let hup = if sighup_ignored() {
            Ok(None)
        } else {
            signal(SignalKind::hangup()).map(Some)
        };
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
            hup,
        ) else {
            warn!("could not install signal handlers");
            std::future::pending::<()>().await;
            return;
        };
        let hangup = async {
            match hup.as_mut() {
                Some(hup) => {
                    hup.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
            _ = hangup => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Whether SIGHUP is ignored (`SIG_IGN`, as `nohup` leaves it). Asked before any handler for
/// it is installed, so this is how the server was started.
#[cfg(unix)]
fn sighup_ignored() -> bool {
    // SAFETY: a query only (no new action); `old` is a valid, zeroed sigaction to fill in.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0
            && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Creates `dir` (and its parents) and makes sure only this user can open it: it holds the
/// database, secrets, pairing tokens and the admin socket. Refuses a folder someone else
/// owns, or one whose permissions can't be tightened, rather than run with it open.
fn private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
        let meta =
            std::fs::metadata(dir).map_err(|e| format!("couldn't read {}: {e}", dir.display()))?;
        let me = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
        if me.is_some_and(|uid| uid != meta.uid()) {
            return Err(format!(
                "{} belongs to another user. Pick a data folder you own with --data-dir.",
                dir.display()
            ));
        }
        if meta.mode() & 0o077 != 0 {
            eprintln!(
                "kvistcode-server: making {} private (only you can open it now)",
                dir.display()
            );
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("couldn't make {} private: {e}", dir.display()))?;
            let mode = std::fs::metadata(dir).map(|m| m.mode()).unwrap_or(0o777);
            if mode & 0o077 != 0 {
                return Err(format!(
                    "{} can't be made private (other users could read it). Pick another data folder with --data-dir.",
                    dir.display()
                ));
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))
}

/// Logs to stderr and to a private, size-capped file in `<data>/logs`. Agent output stays out
/// of the default level (see the desktop app's note on `KVISTCODE_LOG`).
fn init_logging(log_dir: &Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    use tracing_subscriber::{fmt, EnvFilter};

    let _ = std::fs::create_dir_all(log_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(log_dir, std::fs::Permissions::from_mode(0o700));
    }
    let (file_writer, guard) =
        match kvistcode_remote::log_writer::CappedLogWriter::new(log_dir.to_path_buf()) {
            Ok(file) => tracing_appender::non_blocking(file),
            Err(e) => {
                eprintln!("could not open the log file: {e}");
                tracing_appender::non_blocking(std::io::sink())
            }
        };
    let filter = EnvFilter::try_from_env("KVISTCODE_LOG").unwrap_or_else(|_| {
        EnvFilter::new(
            "info,kvistcode_core=debug,kvistcode_remote=debug,kvistcode::agent_stderr=warn,kvistcode::rpc=warn",
        )
    });
    // Colours only on a terminal: under systemd or `nohup` stderr is the journal or a file,
    // where the escape codes show up as clutter around every line.
    let ansi = colours(
        std::io::IsTerminal::is_terminal(&std::io::stderr()),
        std::env::var_os("NO_COLOR").as_deref(),
    );
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_ansi(ansi).with_writer(std::io::stderr))
        .with(fmt::layer().with_ansi(false).with_writer(file_writer))
        .try_init();
    Some(guard)
}

/// Whether the log on stderr gets colours: on a `terminal`, unless `NO_COLOR` is set to
/// anything but "" (https://no-color.org, as tracing's own default).
fn colours(terminal: bool, no_color: Option<&std::ffi::OsStr>) -> bool {
    terminal && no_color.is_none_or(|v| v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(status: serde_json::Value) -> Account {
        serde_json::from_value(serde_json::json!({
            "id": "acc", "provider": "gemini", "name": "Gemini", "color": "#000",
            "authKind": "default", "isSystem": true, "configDir": null, "createdAt": 0,
            "status": status,
        }))
        .unwrap()
    }

    #[test]
    fn only_accounts_that_arent_signed_in_are_checked_again() {
        let status = |logged_in: bool| {
            serde_json::json!({
                "loggedIn": logged_in, "label": null, "email": null, "plan": null,
                "checkedAt": 0, "error": null,
            })
        };
        assert!(needs_recheck(&account(serde_json::Value::Null)));
        assert!(needs_recheck(&account(status(false))));
        assert!(!needs_recheck(&account(status(true))));
    }

    #[test]
    fn log_colours_only_on_a_terminal_and_never_with_no_color() {
        use std::ffi::OsStr;
        assert!(colours(true, None));
        assert!(colours(true, Some(OsStr::new(""))));
        assert!(!colours(true, Some(OsStr::new("1"))));
        assert!(!colours(true, Some(OsStr::new("0"))));
        assert!(!colours(false, None));
        assert!(!colours(false, Some(OsStr::new("1"))));
    }

    #[test]
    fn the_restart_alert_counts_the_agents_that_resumed() {
        assert_eq!(resumed_text(1, 1), "1 agent resumed.");
        assert_eq!(resumed_text(3, 3), "3 agents resumed.");
        assert_eq!(
            resumed_text(1, 2),
            "1 of 2 agents resumed. Open Kvistcode to continue the rest."
        );
    }
}
