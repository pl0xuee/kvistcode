//! `kvistcode-server --sign-in` against fake tools: a scratch HOME, data folder and Gemini
//! folder, a PATH with only the fakes and the system basics, in-memory secrets, no session
//! bus and `--no-tool-updates` (nothing is downloaded).
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static N: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kvistcode-signin-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        Scratch(dir)
    }
    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
    fn profile(&self) -> PathBuf {
        self.0.join("gemini-profile")
    }
    /// Where the fakes write down how they were run.
    fn record(&self) -> PathBuf {
        self.0.join("record.txt")
    }
    fn command(&self) -> Command {
        let home = self.0.join("home");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kvistcode-server"));
        cmd.env_clear()
            .env("HOME", &home)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.0.join("bin").display()),
            )
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("KVISTCODE_SECRETS", "memory")
            .env("KVISTCODE_GEMINI_PROFILE", self.profile())
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
            .env("RECORD", self.record())
            .arg("--no-tool-updates")
            .arg("--data-dir")
            .arg(self.data())
            .stdin(Stdio::null());
        cmd
    }
    fn sign_in(&self, tool: &str) -> Output {
        self.command()
            .arg("--sign-in")
            .arg(tool)
            .output()
            .expect("running --sign-in")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn claude_signs_in_in_the_terminal() {
    let s = Scratch::new();
    script(&s.0.join("bin/claude"), r#"echo "$@" > "$RECORD"; exit 0"#);
    let out = s.sign_in("claude");
    let all = text(&out);
    assert!(out.status.success(), "{all}");
    assert_eq!(
        std::fs::read_to_string(s.record()).unwrap().trim(),
        "auth login"
    );
    assert!(all.contains("Signed in to Claude Code"), "{all}");
    assert!(all.contains("picks this up when it starts"), "{all}");
    // No server ran: nothing holds the folder, and no database was made.
    assert!(!s.data().join("armada.db").exists());
}

#[test]
fn a_failed_sign_in_exits_with_an_error() {
    let s = Scratch::new();
    script(&s.0.join("bin/codex"), r#"echo "$@" > "$RECORD"; exit 3"#);
    let out = s.sign_in("codex");
    let all = text(&out);
    assert!(!out.status.success(), "{all}");
    assert_eq!(
        std::fs::read_to_string(s.record()).unwrap().trim(),
        "login --device-auth"
    );
    assert!(all.contains("didn't finish"), "{all}");
}

#[test]
fn a_missing_tool_is_reported() {
    let s = Scratch::new();
    let out = s.sign_in("claude");
    let all = text(&out);
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("isn't installed"), "{all}");
}

#[test]
fn gemini_is_marked_signed_in_only_once_it_works() {
    let s = Scratch::new();
    // Kvistcode's own Antigravity CLI.
    script(
        &s.data().join("runtime/agy/agy"),
        r#"echo "NO_BROWSER=$NO_BROWSER $@" > "$RECORD"; exit 130"#,
    );
    let marker = s.profile().join("antigravity-cli/kvistcode-authenticated");

    // Still signed out: the usage check gets a sign-in prompt.
    let usage = s.0.join("bin/usage-signed-out");
    script(
        &usage,
        "echo 'Authentication required. Please visit the URL to log in: x'; sleep 5",
    );
    let out = s
        .command()
        .env("KVISTCODE_GEMINI_USAGE_COMMAND", &usage)
        .args(["--sign-in", "gemini"])
        .output()
        .unwrap();
    let all = text(&out);
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("didn't take"), "{all}");
    assert!(!marker.exists());
    assert_eq!(
        std::fs::read_to_string(s.record()).unwrap().trim(),
        format!(
            "NO_BROWSER=true --app_data_dir antigravity-cli --gemini-dir {}",
            s.profile().display()
        )
    );

    // Signed in: the check answers.
    let usage = s.0.join("bin/usage-ok");
    script(&usage, "echo '{}'");
    let out = s
        .command()
        .env("KVISTCODE_GEMINI_USAGE_COMMAND", &usage)
        .args(["--sign-in", "gemini"])
        .output()
        .unwrap();
    let all = text(&out);
    assert!(out.status.success(), "{all}");
    assert!(all.contains("Signed in to Gemini"), "{all}");
    assert!(marker.is_file());
}

/// A server on the same folder: the sign-in runs next to it (no lock) and asks it to check
/// again. This one was started with --no-tool-updates, so it says sign-in checks are off.
#[test]
fn a_running_server_is_asked_to_check_again() {
    let s = Scratch::new();
    script(&s.0.join("bin/claude"), "exit 0");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Running(
        s.command()
            .arg("--port")
            .arg(port.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("Press Ctrl+C") {
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60))
        .expect("the server never finished starting");

    let out = s.sign_in("claude");
    let all = text(&out);
    assert!(out.status.success(), "{all}");
    assert!(all.contains("Signed in to Claude Code"), "{all}");
    assert!(all.contains("turns sign-in checks off"), "{all}");
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
