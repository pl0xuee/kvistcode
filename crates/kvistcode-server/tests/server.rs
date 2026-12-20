//! Runs the built `kvistcode-server` against a scratch data folder and talks to it over HTTP.
//! The server gets a scratch HOME, in-memory secrets, no session bus, no display and
//! `--no-tool-updates`, so it can't touch the real keychain, provider folders or desktop.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

static N: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kvistcode-server-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Scratch(dir)
    }
    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn server_command(scratch: &Scratch) -> Command {
    let home = scratch.0.join("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kvistcode-server"));
    cmd.env_remove("BROWSER")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("KVISTCODE_SECRETS", "memory")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .arg("--no-tool-updates")
        .arg("--data-dir")
        .arg(scratch.data());
    cmd
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

struct Server {
    child: Child,
    port: u16,
    /// A pairing link from `--pair`.
    link: String,
}

impl Server {
    fn start(scratch: &Scratch) -> Server {
        let port = free_port();
        let mut child = server_command(scratch)
            .arg("--port")
            .arg(port.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("starting kvistcode-server");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut printed_link = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                printed_link |= line.contains("#pair=");
                if line.contains("Press Ctrl+C") {
                    let _ = tx.send(printed_link);
                }
            }
        });
        let printed_link = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(printed) => printed,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server never finished starting");
            }
        };
        // Its output isn't a terminal (as under systemd, where it goes to the journal), so the
        // link, a one-time owner token, isn't printed; `--pair` gives one.
        assert!(
            !printed_link,
            "a pairing link went to a non-terminal stdout"
        );
        let out = pair_command(scratch);
        let text = String::from_utf8_lossy(&out.stdout);
        let Some(link) = text.lines().find(|l| l.contains("#pair=")) else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("--pair gave no link: {out:?}");
        };
        Server {
            child,
            port,
            link: link.trim().to_string(),
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Ask it to stop the way a service manager would, and wait for it.
    fn stop(&mut self) -> std::process::ExitStatus {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(self.child.id().to_string())
            .status();
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if started.elapsed() > Duration::from_secs(30) {
                let _ = self.child.kill();
                panic!("the server did not stop on SIGTERM");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn http() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build(),
    )
}

fn pair(base: &str, link: &str) -> (u16, String) {
    let code = link.rsplit("#pair=").next().unwrap();
    let body = serde_json::to_vec(&json!({ "code": code, "deviceName": "Test browser" })).unwrap();
    let mut res = http()
        .post(&format!("{base}/api/pair"))
        .header("Content-Type", "application/json")
        .send(&body[..])
        .unwrap();
    (
        res.status().as_u16(),
        res.body_mut().read_to_string().unwrap_or_default(),
    )
}

fn get(base: &str, path: &str, token: Option<&str>) -> (u16, String) {
    let agent = http();
    let mut req = agent.get(&format!("{base}{path}"));
    if let Some(t) = token {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    let mut res = req.call().unwrap();
    (
        res.status().as_u16(),
        res.body_mut().read_to_string().unwrap_or_default(),
    )
}

fn token_from(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap();
    v["token"].as_str().expect("a device token").to_string()
}

fn pair_command(scratch: &Scratch) -> std::process::Output {
    server_command(scratch)
        .arg("--pair")
        .output()
        .expect("running --pair")
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn pairs_a_browser_and_serves_state() {
    let scratch = Scratch::new();
    let mut server = Server::start(&scratch);
    let base = server.base();

    // The page itself is served without a token; the API is not.
    assert_eq!(get(&base, "/", None).0, 200);
    assert_eq!(get(&base, "/api/state", None).0, 401);

    // The printed link pairs once.
    let (code, body) = pair(&base, &server.link);
    assert_eq!(code, 200, "{body}");
    let token = token_from(&body);
    assert_eq!(
        pair(&base, &server.link).0,
        401,
        "a pairing link works once"
    );

    let (code, body) = get(&base, "/api/state", Some(&token));
    assert_eq!(code, 200, "{body}");
    let state: Value = serde_json::from_str(&body).unwrap();
    assert!(state.is_object());

    // The session says there is no desktop window behind this.
    let (code, body) = get(&base, "/api/session", Some(&token));
    assert_eq!(code, 200, "{body}");
    let session: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(session["headless"], json!(true));

    // The data folder and what is in it are private.
    assert_eq!(mode(&scratch.data()), 0o700);
    assert_eq!(mode(&scratch.data().join("remote.json")), 0o600);

    // SIGTERM is a clean stop that leaves nothing for the next start to trip over.
    let status = server.stop();
    assert!(status.success(), "{status:?}");
    assert!(!scratch.data().join("admin.sock").exists());
}

#[test]
fn pair_flag_gives_a_new_link_while_the_server_runs() {
    let scratch = Scratch::new();
    let server = Server::start(&scratch);
    let base = server.base();

    let out = pair_command(&scratch);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("expires in"), "{text}");
    let link = text
        .lines()
        .find(|l| l.contains("#pair="))
        .expect("a pairing link")
        .trim()
        .to_string();
    assert!(link.starts_with(&base), "{link} should point at {base}");

    let (code, body) = pair(&base, &link);
    assert_eq!(code, 200, "{body}");
    let token = token_from(&body);
    assert_eq!(get(&base, "/api/state", Some(&token)).0, 200);
}

#[test]
fn pair_flag_says_so_when_no_server_is_running() {
    let scratch = Scratch::new();
    let out = pair_command(&scratch);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("kvistcode-server"), "{err}");
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn a_second_server_on_the_same_data_folder_is_refused() {
    let scratch = Scratch::new();
    let _server = Server::start(&scratch);

    let out = server_command(&scratch)
        .arg("--port")
        .arg(free_port().to_string())
        .output()
        .expect("running a second server");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("already using"), "{err}");
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn unpair_all_signs_every_browser_out() {
    let scratch = Scratch::new();
    let server = Server::start(&scratch);
    let base = server.base();
    let (code, body) = pair(&base, &server.link);
    assert_eq!(code, 200, "{body}");
    let token = token_from(&body);
    assert_eq!(get(&base, "/api/state", Some(&token)).0, 200);

    let out = server_command(&scratch)
        .arg("--unpair-all")
        .output()
        .expect("running --unpair-all");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(get(&base, "/api/state", Some(&token)).0, 401);

    // A new link still pairs afterwards.
    let out = pair_command(&scratch);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    let link = text.lines().find(|l| l.contains("#pair=")).unwrap().trim();
    assert_eq!(pair(&base, link).0, 200);
}

#[test]
fn an_open_data_folder_is_made_private() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    std::fs::create_dir_all(scratch.data()).unwrap();
    std::fs::set_permissions(scratch.data(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let _server = Server::start(&scratch);
    assert_eq!(mode(&scratch.data()), 0o700);
}

#[test]
fn pair_works_as_soon_as_the_port_answers() {
    struct Killed(Child);
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    // Only our server's own HTTP answer counts: `free_port` hands the number back, so another
    // test's listener can hold it for a moment (then ours may fail to bind; try another port).
    fn answers_as_kvistcode(port: u16) -> bool {
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(2)))
                .build(),
        );
        agent
            .get(&format!("http://127.0.0.1:{port}/api/state"))
            .call()
            .is_ok_and(|r| r.status().as_u16() == 401)
    }
    let mut attempts = 0;
    let (scratch, port, _server) = loop {
        attempts += 1;
        assert!(attempts <= 5, "the server never got a free port");
        let scratch = Scratch::new();
        let port = free_port();
        let mut server = Killed(
            server_command(&scratch)
                .arg("--port")
                .arg(port.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("starting kvistcode-server"),
        );
        // A script that waits for the port, then pairs (no waiting for the startup text).
        let started = Instant::now();
        let exited = loop {
            if server.0.try_wait().unwrap().is_some() {
                break true;
            }
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
                && answers_as_kvistcode(port)
            {
                break false;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the port never opened"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        // Another server held the port: ours couldn't bind it and stops (the socket comes first,
        // so ours hasn't got that far if it's missing; give it time to fail).
        let waited = Instant::now();
        while !exited
            && !scratch.data().join("admin.sock").exists()
            && waited.elapsed() < Duration::from_secs(5)
            && server.0.try_wait().unwrap().is_none()
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if exited || server.0.try_wait().unwrap().is_some() {
            continue;
        }
        assert!(
            scratch.data().join("admin.sock").exists(),
            "the --pair socket opens before the port"
        );
        break (scratch, port, server);
    };
    let out = pair_command(&scratch);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    let link = text.lines().find(|l| l.contains("#pair=")).expect("a link");
    assert_eq!(
        pair(&format!("http://127.0.0.1:{port}"), link.trim()).0,
        200
    );
}

#[test]
fn a_taken_port_is_reported_plainly() {
    let scratch = Scratch::new();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let out = server_command(&scratch)
        .arg("--port")
        .arg(port.to_string())
        .output()
        .expect("running kvistcode-server");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Couldn't listen"), "{err}");
    // Not a terminal (the journal, nohup.out): no colour codes around the lines.
    assert!(!err.contains('\u{1b}'), "{err:?}");
    assert!(!err.contains("panicked"), "{err}");
}

/// Waits for `line` on `child`'s piped stdout; the reader keeps draining it afterwards.
fn wait_for_line(child: &mut Child, line: &'static str) -> bool {
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if l.contains(line) {
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60)).is_ok()
}

/// Sends SIGTERM to `child` (by pid) and waits up to `limit` for it to exit; kills it if it
/// doesn't.
fn terminate(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status();
    let started = Instant::now();
    while started.elapsed() < limit {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[test]
fn a_relative_data_folder_is_used_as_an_absolute_path() {
    let scratch = Scratch::new();
    // Started in the scratch folder with `--data-dir data` (the last --data-dir counts).
    let relative = |mut cmd: Command| {
        cmd.current_dir(&scratch.0).arg("--data-dir").arg("data");
        cmd
    };
    let mut child = relative(server_command(&scratch))
        .arg("--port")
        .arg(free_port().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting kvistcode-server");
    if !wait_for_line(&mut child, "Press Ctrl+C") {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the server never finished starting");
    }
    // Where the folder really is (the scratch path may run through a link, as on macOS).
    let data = std::fs::canonicalize(&scratch.0).unwrap().join("data");
    let out = relative(server_command(&scratch))
        .arg("--pair")
        .output()
        .expect("running --pair");
    let status = terminate(&mut child, Duration::from_secs(30));
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(&format!("--data-dir {}", data.display())),
        "{text}"
    );
    // The server itself uses it the same way: agents and terminals, which run in their
    // project folders, get paths that still lead to Kvistcode's own tools.
    assert!(status.is_some_and(|s| s.success()), "{status:?}");
    let mut log = String::new();
    for entry in std::fs::read_dir(scratch.data().join("logs")).unwrap() {
        log += &std::fs::read_to_string(entry.unwrap().path()).unwrap_or_default();
    }
    assert!(
        log.contains(&format!("data_dir={}", data.display())),
        "{log}"
    );
}

#[test]
fn a_stop_while_waiting_for_tailscale_is_a_clean_stop() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    // A stand-in `tailscale`, first on PATH, that is installed but not connected: the server
    // waits for Tailscale Serve to come up. The real one is never run.
    let bin = scratch.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("tailscale");
    std::fs::write(
        &fake,
        "#!/bin/sh\nif [ \"$1\" = status ]; then echo '{\"BackendState\":\"Stopped\"}'; exit 0; fi\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let mut child = server_command(&scratch)
        .env("PATH", path)
        .arg("--tailscale")
        .arg("--port")
        .arg(free_port().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting kvistcode-server");
    if !wait_for_line(&mut child, "Waiting for Tailscale Serve") {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the server never waited for Tailscale");
    }
    // Stopped (Ctrl+C, `systemctl stop`) during that wait of up to 20 s: a clean stop.
    let status = terminate(&mut child, Duration::from_secs(15));
    assert!(status.is_some_and(|s| s.success()), "{status:?}");
    assert!(!scratch.data().join("admin.sock").exists());
}

fn status_command(scratch: &Scratch) -> std::process::Output {
    server_command(scratch)
        .arg("--status")
        .output()
        .expect("running --status")
}

#[test]
fn status_says_how_the_server_started_and_a_new_install_resumes_work_by_itself() {
    let scratch = Scratch::new();
    let out = status_command(&scratch);
    assert!(!out.status.success(), "no server is running yet");
    assert!(String::from_utf8_lossy(&out.stderr).contains("no kvistcode-server is running"));

    let mut server = Server::start(&scratch);
    let out = status_command(&scratch);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    for line in [
        "Mode:         This computer only",
        &format!("Address:      http://127.0.0.1:{}", server.port),
        "Last start:   First start",
        "Updates:      off (--no-tool-updates)",
        "Devices:      0 with full access, 0 phones",
        "Agents:       0 working, 0 waiting for approval",
    ] {
        assert!(text.contains(line), "{line:?} in:\n{text}");
    }
    // A new install resumes interrupted work by itself (nobody may be there after a restart).
    let (_, body) = pair(&server.base(), &server.link);
    let token = token_from(&body);
    let mut res = http()
        .post(&format!("{}/api/invoke/get_state", server.base()))
        .header("Authorization", &format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(&b"{}"[..])
        .unwrap();
    let body = res.body_mut().read_to_string().unwrap();
    let state: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["settings"]["autoResume"], json!(true), "{body}");
    assert!(server.stop().success());

    let mut server = Server::start(&scratch);
    let text = String::from_utf8_lossy(&status_command(&scratch).stdout).into_owned();
    assert!(
        text.contains("Last start:   Started again after a stop"),
        "{text}"
    );
    assert!(
        text.contains("Devices:      0 with full access, 1 phone"),
        "{text}"
    );
    assert!(server.stop().success());
}
