//! `kvistcode-server --sign-in <tool>`: signs this machine's user in to Claude Code, Codex
//! or Gemini (Antigravity CLI) right in the terminal, for a server without a browser. It runs
//! next to a running server, so it takes no data-folder lock and opens no database. Kvistcode's
//! own copy of the tool is installed first when it's missing, and afterwards the running
//! server is asked to check its accounts again.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;

use kvistcode_core::{gemini, signin, toolchain, Provider};

/// Runs the sign-in for the system account (the tool's own default folders) and returns
/// the exit code. `install`: install Kvistcode's own copy when it's missing.
pub fn run(provider: Provider, data_dir: &Path, install: bool) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kvistcode-server: couldn't start the async runtime: {e}");
            return 1;
        }
    };
    let dir = data_dir.to_path_buf();
    runtime.block_on(async move {
        if let Err(e) = sign_in(provider, &dir, install).await {
            eprintln!("kvistcode-server: {e}");
            return 1;
        }
        let _ = tokio::task::spawn_blocking(move || tell_the_server(provider, &dir)).await;
        0
    })
}

async fn sign_in(provider: Provider, data_dir: &Path, install: bool) -> Result<(), String> {
    let name = signin::tool_name(provider);
    if install && toolchain::needs_install(provider, data_dir) {
        println!("Installing Kvistcode's own copy of {name}...");
        let log: toolchain::Log = Arc::new(|line: &str| {
            if !line.trim().is_empty() {
                println!("{line}");
            }
        });
        if let Err(e) = toolchain::install(provider, data_dir, log).await {
            if signin::program(provider, data_dir).is_none() {
                return Err(format!("couldn't install {name}: {e:#}"));
            }
            // A copy on the system still does for signing in.
            eprintln!(
                "kvistcode-server: couldn't install {name} ({e:#}); using the one on this system."
            );
        }
        println!();
    }
    let Some(cli) = signin::program(provider, data_dir) else {
        return Err(if install {
            format!("{name} isn't installed.")
        } else {
            format!(
                "{name} isn't installed. Run this again without --no-tool-updates to install Kvistcode's own copy."
            )
        });
    };
    let profile = gemini::default_profile();
    let Some((args, env)) = signin::no_browser_args(provider, &profile) else {
        return Err(format!("--sign-in doesn't support {name}"));
    };
    let mut cmd = tokio::process::Command::new(&cli);
    cmd.args(args).envs(env);
    match provider {
        Provider::Claude => {
            println!("Signing in to Claude Code. Open the link it shows and follow the steps.\n");
            finish(interactive(cmd, name).await?, name)
        }
        Provider::Codex => {
            println!(
                "Signing in to Codex with your ChatGPT account. Open the link it shows and enter the code.\n"
            );
            finish(interactive(cmd, name).await?, name)
        }
        _ => sign_in_gemini(cmd, &profile).await,
    }
}

fn finish(status: ExitStatus, name: &str) -> Result<(), String> {
    if !status.success() {
        return Err(format!("the sign-in to {name} didn't finish ({status})."));
    }
    println!("\nSigned in to {name}.");
    Ok(())
}

/// Antigravity CLI has no login command: started with `NO_BROWSER=true` it prints a sign-in
/// link and waits for the code. It doesn't say when it's done (it just opens its prompt), so
/// a quick usage check afterwards tells whether the sign-in took, and only then is the
/// marker Kvistcode looks for written (see `signin::finish_gemini`).
async fn sign_in_gemini(cmd: tokio::process::Command, profile: &Path) -> Result<(), String> {
    println!("Signing in to Gemini with your Google account.");
    println!("Open the link Antigravity CLI shows, sign in, and paste the code back here.");
    println!("Once you see its prompt you're signed in: quit with Ctrl+C (twice if needed).\n");
    // How it exits says nothing (Ctrl+C is the way out); the check below decides.
    interactive(cmd, "Antigravity CLI").await?;
    println!("\nChecking the sign-in...");
    signin::finish_gemini(&gemini::check_profile_usage(profile).await, profile).map_err(|e| {
        if e.starts_with("the sign-in didn't take") {
            "the sign-in didn't take: Antigravity CLI still asks to sign in. Run `kvistcode-server --sign-in gemini` again.".into()
        } else {
            e
        }
    })?;
    println!("Signed in to Gemini.");
    Ok(())
}

/// Runs `cmd` in this terminal and waits for it. Ctrl+C is meant for the tool: this process
/// catches it meanwhile and lives on to finish up (catching, unlike ignoring, isn't inherited
/// by the tool). After the tool exits, Ctrl+C ends this process again.
async fn interactive(mut cmd: tokio::process::Command, name: &str) -> Result<ExitStatus, String> {
    let held = interrupts();
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = match cmd.spawn() {
        Ok(mut child) => child.wait().await,
        Err(e) => Err(e),
    }
    .map_err(|e| format!("couldn't run {name}: {e}"));
    drop(held);
    // A new listener only hears later presses, not the ones meant for the tool.
    if let Some(mut later) = interrupts() {
        tokio::spawn(async move {
            later.recv().await;
            std::process::exit(130);
        });
    }
    status
}

#[cfg(unix)]
fn interrupts() -> Option<tokio::signal::unix::Signal> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok()
}

#[cfg(not(unix))]
fn interrupts() -> Option<tokio::signal::windows::CtrlC> {
    tokio::signal::windows::ctrl_c().ok()
}

/// Asks a running server to check its accounts again, so the sign-in shows at once.
fn tell_the_server(provider: Provider, data_dir: &Path) {
    match crate::admin::check_accounts(data_dir) {
        Err(None) => println!("The server picks this up when it starts."),
        Err(Some(e)) => println!("Couldn't ask the running server to check again: {e}"),
        Ok(accounts) => {
            let mine: Vec<_> = accounts
                .iter()
                .filter(|a| a.provider == Some(provider))
                .collect();
            if mine.is_empty() {
                println!("The running server checked its accounts again.");
            }
            for a in mine {
                match (&a.reason, a.signed_in) {
                    (_, true) => println!("The running server shows {} as signed in.", a.name),
                    (Some(reason), false) => println!(
                        "The running server still shows {} as signed out: {reason}",
                        a.name
                    ),
                    (None, false) => {
                        println!("The running server still shows {} as signed out.", a.name)
                    }
                }
            }
        }
    }
}
