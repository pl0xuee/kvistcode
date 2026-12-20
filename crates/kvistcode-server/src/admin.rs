//! How `kvistcode-server --pair` asks the running server for a pairing link.
//!
//! The running process owns the pairing codes (they live in its memory), so the command
//! has to ask it. The simplest safe channel is a Unix socket in the data folder: no network
//! port, nothing for a browser or another machine to reach, and only the folder's owner can
//! open it (the folder is `0700`, the socket `0600`). Connect, write one command line
//! (`pair`, `unpair-all`, `update`, `check-accounts` or `status`), read one JSON line back, done.
//! `pair` answers `{"url": ..., "expiresAt": ..., "fingerprint": <HTTPS certificate's> | null}`,
//! `unpair-all` answers `{"ok": true}`,
//! `update` answers `{"installed": "<version>" | null}` once it is downloaded and installed,
//! `check-accounts` answers `{"accounts": [{"provider", "name", "signedIn", "reason"}]}` once
//! every account was checked again, `status` answers kvistcode-remote's `ServerStatus`, and any
//! can answer `{"error": ...}`.

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

use kvistcode_core::{Core, Provider};
use kvistcode_remote::Remote;

#[cfg(unix)]
pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("admin.sock")
}

/// What `kvistcode-server` asks the running server for.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    /// A fresh pairing link.
    Pair,
    /// A fresh pairing link with full access (`--pair --full`).
    PairFull,
    /// Sign out every paired browser and phone.
    UnpairAll,
    /// Install the latest version and restart once idle.
    Update,
    /// The same, restarting right away (`--update --now`).
    UpdateNow,
    /// Check every account's sign-in again (after `--sign-in`).
    CheckAccounts,
    /// How the server is doing (`--status`).
    Status,
}

#[cfg(unix)]
impl Command {
    fn word(self) -> &'static str {
        match self {
            Command::Pair => "pair",
            Command::PairFull => "pair-full",
            Command::UnpairAll => "unpair-all",
            Command::Update => "update",
            Command::UpdateNow => "update-now",
            Command::CheckAccounts => "check-accounts",
            Command::Status => "status",
        }
    }
}

/// The reply of one admin request (only ever built on Unix, where the socket exists).
#[cfg_attr(not(unix), allow(dead_code))]
pub struct PairingLink {
    pub url: String,
    pub expires_at: i64,
    /// The HTTPS certificate's SHA-256 fingerprint (`--https`).
    pub fingerprint: Option<String>,
}

/// One account as the running server sees it after `check-accounts`.
#[cfg_attr(not(unix), allow(dead_code))]
pub struct AccountCheck {
    pub provider: Option<Provider>,
    pub name: String,
    pub signed_in: bool,
    /// Why it isn't signed in, when the tool said.
    pub reason: Option<String>,
}

/// Creates the socket. Done before the HTTP port opens, so whoever sees the server answer can
/// run `--pair` at once: a request made before [`serve`] starts waits in the socket's queue.
#[cfg(unix)]
pub fn bind(data_dir: &Path) -> anyhow::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;

    let path = socket_path(data_dir);
    // The data folder lock is ours, so a socket still there is left over from a crash.
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)
        .map_err(|e| anyhow::anyhow!("couldn't create {}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Answers the requests on `listener` (from [`bind`]). `core` is `None` when the server was
/// started with --no-tool-updates (no sign-in checks).
#[cfg(unix)]
pub fn serve(
    listener: tokio::net::UnixListener,
    remote: Arc<Remote>,
    core: Option<Core>,
    updater: Option<Arc<crate::update::Updater>>,
) -> tokio::task::JoinHandle<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    tokio::spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(e) => {
                    // e.g. too many open files: back off and keep listening, or `--pair`
                    // and `--unpair-all` would stop working until a restart.
                    tracing::warn!("admin socket accept failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    continue;
                }
            };
            let remote = remote.clone();
            let core = core.clone();
            let updater = updater.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                let mut reader = BufReader::new(read.take(64));
                let got = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    reader.read_line(&mut line),
                )
                .await;
                if !matches!(got, Ok(Ok(_))) {
                    return;
                }
                let reply = match line.trim() {
                    word @ ("pair" | "pair-full") => {
                        match remote.pairing_link_for(if word == "pair-full" {
                            kvistcode_remote::DeviceLevel::Full
                        } else {
                            kvistcode_remote::DeviceLevel::Phone
                        }) {
                            Some((url, expires_at)) => serde_json::json!({
                                "url": url,
                                "expiresAt": expires_at,
                                "fingerprint": remote.tls_fingerprint(),
                            }),
                            None => serde_json::json!({
                                "error": "The server isn't ready to pair yet (is Tailscale still starting?). Try again in a moment."
                            }),
                        }
                    }
                    "unpair-all" => {
                        // Read-only share links too: this is the "I lost a device" switch.
                        for share in remote.status().shares {
                            remote.revoke_share(&share.id);
                        }
                        remote.unpair_all();
                        tracing::info!("every paired device was signed out (--unpair-all)");
                        serde_json::json!({ "ok": true })
                    }
                    word @ ("update" | "update-now") => match updater {
                        None => serde_json::json!({
                            "error": "This server was started with --no-tool-updates, which turns updates off."
                        }),
                        Some(u) => {
                            let now = word == "update-now";
                            match tokio::task::spawn_blocking(move || u.install_blocking(now)).await
                            {
                                Ok(Ok(installed)) => serde_json::json!({ "installed": installed }),
                                Ok(Err(e)) => serde_json::json!({ "error": e }),
                                Err(_) => {
                                    serde_json::json!({ "error": "the update stopped unexpectedly" })
                                }
                            }
                        }
                    },
                    "check-accounts" => match core {
                        None => serde_json::json!({
                            "error": "This server was started with --no-tool-updates, which turns sign-in checks off."
                        }),
                        Some(core) => {
                            crate::check_accounts(&core, true).await;
                            let accounts: Vec<_> = core
                                .accounts()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|a| {
                                    let signed_in = a.status.as_ref().is_some_and(|s| s.logged_in);
                                    let reason = a
                                        .status
                                        .as_ref()
                                        .and_then(|s| s.error.as_deref())
                                        .filter(|_| !signed_in)
                                        .map(|e| {
                                            kvistcode_core::redact::redact_secrets(e).into_owned()
                                        });
                                    serde_json::json!({
                                        "provider": a.provider,
                                        "name": a.name,
                                        "signedIn": signed_in,
                                        "reason": reason,
                                    })
                                })
                                .collect();
                            serde_json::json!({ "accounts": accounts })
                        }
                    },
                    "status" => {
                        let remote = remote.clone();
                        match tokio::task::spawn_blocking(move || remote.server_status()).await {
                            Ok(status) => serde_json::to_value(status).unwrap_or_default(),
                            Err(_) => {
                                serde_json::json!({ "error": "the status check stopped unexpectedly" })
                            }
                        }
                    }
                    _ => serde_json::json!({ "error": "unknown request" }),
                };
                let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
            });
        }
    })
}

/// Not available off Unix: the server runs, but a new link needs a restart.
#[cfg(not(unix))]
pub fn serve(
    _: &Path,
    _: Arc<Remote>,
    _: Option<Core>,
) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    anyhow::bail!("`--pair` isn't supported on this system")
}

/// Sends `command` to the server running on `data_dir` and returns its JSON answer.
#[cfg(unix)]
fn ask(data_dir: &Path, command: Command) -> Result<serde_json::Value, String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let path = socket_path(data_dir);
    let mut stream = UnixStream::connect(&path).map_err(|_| {
        format!(
            "no kvistcode-server is running on {}. Start it first (it prints a pairing link).",
            data_dir.display()
        )
    })?;
    // An update downloads first; account checks run the tools.
    let wait = match command {
        Command::Update | Command::UpdateNow => 15 * 60,
        Command::CheckAccounts => crate::CHECK_WAIT.as_secs() + 15,
        Command::Pair | Command::PairFull | Command::UnpairAll | Command::Status => 5,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(wait)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    stream
        .write_all(format!("{}\n", command.word()).as_bytes())
        .map_err(|e| format!("couldn't reach the server: {e}"))?;
    let mut line = String::new();
    stream
        .read_to_string(&mut line)
        .map_err(|e| format!("the server didn't answer: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|_| "the server sent an answer that isn't understood".to_string())?;
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_string());
    }
    Ok(v)
}

/// Asks the server running on `data_dir` for a pairing link.
#[cfg(unix)]
pub fn request(data_dir: &Path, full: bool) -> Result<PairingLink, String> {
    let v = ask(
        data_dir,
        if full {
            Command::PairFull
        } else {
            Command::Pair
        },
    )?;
    match (v["url"].as_str(), v["expiresAt"].as_i64()) {
        (Some(url), Some(expires_at)) => Ok(PairingLink {
            url: url.to_string(),
            expires_at,
            fingerprint: v["fingerprint"].as_str().map(str::to_string),
        }),
        _ => Err("the server sent an answer that isn't understood".into()),
    }
}

#[cfg(not(unix))]
pub fn request(_: &Path, _: bool) -> Result<PairingLink, String> {
    Err("`--pair` isn't supported on this system. Restart the server to get a new link.".into())
}

/// Signs out every device paired with the server running on `data_dir`.
#[cfg(unix)]
pub fn unpair_all(data_dir: &Path) -> Result<(), String> {
    ask(data_dir, Command::UnpairAll).map(|_| ())
}

/// Asks the server running on `data_dir` to update. `Err(None)`: no server is running there.
#[cfg(unix)]
pub fn update(data_dir: &Path, now: bool) -> Result<Option<String>, Option<String>> {
    if std::os::unix::net::UnixStream::connect(socket_path(data_dir)).is_err() {
        return Err(None);
    }
    let command = if now {
        Command::UpdateNow
    } else {
        Command::Update
    };
    let v = ask(data_dir, command).map_err(Some)?;
    Ok(v["installed"].as_str().map(str::to_string))
}

/// Whether a server is running on `data_dir`.
#[cfg(unix)]
pub fn is_running(data_dir: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket_path(data_dir)).is_ok()
}

/// How the server running on `data_dir` is doing, as text lines.
#[cfg(unix)]
pub fn status(data_dir: &Path) -> Result<String, String> {
    let v = ask(data_dir, Command::Status)?;
    let status: kvistcode_remote::server_status::ServerStatus = serde_json::from_value(v)
        .map_err(|_| "the server sent an answer that isn't understood".to_string())?;
    Ok(status.render(true, kvistcode_core::now_ms()))
}

#[cfg(not(unix))]
pub fn status(_: &Path) -> Result<String, String> {
    Err("`--status` isn't supported on this system; open the web app's Settings → About.".into())
}

/// Asks the server running on `data_dir` to check every account's sign-in again, and
/// returns what it found. `Err(None)`: no server is running there.
#[cfg(unix)]
pub fn check_accounts(data_dir: &Path) -> Result<Vec<AccountCheck>, Option<String>> {
    if std::os::unix::net::UnixStream::connect(socket_path(data_dir)).is_err() {
        return Err(None);
    }
    let v = ask(data_dir, Command::CheckAccounts).map_err(Some)?;
    let Some(accounts) = v["accounts"].as_array() else {
        return Err(Some(
            "the server sent an answer that isn't understood".into(),
        ));
    };
    Ok(accounts
        .iter()
        .map(|a| AccountCheck {
            provider: a["provider"].as_str().and_then(Provider::parse),
            name: a["name"].as_str().unwrap_or_default().to_string(),
            signed_in: a["signedIn"].as_bool().unwrap_or(false),
            reason: a["reason"].as_str().map(str::to_string),
        })
        .collect())
}

#[cfg(not(unix))]
pub fn check_accounts(_: &Path) -> Result<Vec<AccountCheck>, Option<String>> {
    Err(Some(
        "a running server can't be asked on this system; restart it to pick up the sign-in".into(),
    ))
}

#[cfg(not(unix))]
pub fn unpair_all(_: &Path) -> Result<(), String> {
    Err("`--unpair-all` isn't supported on this system. Stop the server and delete remote.json in its data folder.".into())
}
