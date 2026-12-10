//! `kvistcode-server --lan --https`: runs the built binary with LAN mode on loopback (the
//! `KVISTCODE_TEST_LAN_ADDRESS` hook) and talks to it over TLS, trusting only the certificate
//! it made. Same isolation as `server.rs`: scratch HOME, in-memory secrets, no session bus.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kvistcode-server-https-{name}-{}",
            std::process::id()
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

fn command(scratch: &Scratch) -> Command {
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
        .env("KVISTCODE_TEST_LAN_ADDRESS", "127.0.0.1")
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
    /// What it printed before "Press Ctrl+C".
    banner: String,
}

impl Server {
    fn start(scratch: &Scratch, port: u16) -> Server {
        let mut child = command(scratch)
            .args(["--lan", "--https", "--port", &port.to_string()])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("starting kvistcode-server");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut banner = String::new();
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                banner.push_str(&line);
                banner.push('\n');
                if line.contains("Press Ctrl+C") {
                    let _ = tx.send(banner.clone());
                }
            }
        });
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(banner) => Server { child, banner },
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server never finished starting");
            }
        }
    }

    fn stop(&mut self) {
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(self.child.id().to_string())
            .status();
        let started = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the server did not stop on SIGTERM"
            );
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

/// The certificate the server keeps in its data folder, DER.
fn certificate(scratch: &Scratch) -> Vec<u8> {
    let pem = std::fs::read_to_string(scratch.data().join("tls/cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    decode_base64(&b64)
}

fn decode_base64(s: &str) -> Vec<u8> {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | ABC.iter().position(|x| *x == c).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// Trusts exactly `cert` (and checks the host name against it, as a browser would).
fn https(cert: &[u8], timeout: Option<Duration>) -> ureq::Agent {
    use ureq::tls::{Certificate, RootCerts, TlsConfig};
    let roots = RootCerts::Specific(Arc::new(vec![Certificate::from_der(cert).to_owned()]));
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(timeout)
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .build(),
    )
}

fn read(mut res: ureq::http::Response<ureq::Body>) -> (u16, String) {
    (
        res.status().as_u16(),
        res.body_mut().read_to_string().unwrap_or_default(),
    )
}

/// The fingerprint line under the banner's "fingerprint" heading.
fn printed_fingerprint(text: &str) -> Option<String> {
    let mut lines = text.lines();
    lines.find(|l| l.contains("fingerprint (SHA-256)"))?;
    lines
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

#[test]
fn serves_https_with_its_own_certificate() {
    let scratch = Scratch::new("serve");
    let port = free_port();
    let base = format!("https://127.0.0.1:{port}");
    let mut server = Server::start(&scratch, port);
    assert!(
        server.banner.contains(&format!("Address: {base}")),
        "{}",
        server.banner
    );
    let fingerprint = printed_fingerprint(&server.banner).expect("a fingerprint in the banner");
    assert_eq!(fingerprint.len(), 95, "{fingerprint}");

    // `--pair` gives an https link and the same fingerprint.
    let out = command(&scratch).arg("--pair").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let link = text
        .lines()
        .find(|l| l.contains("#pair="))
        .expect("a pairing link")
        .trim()
        .to_string();
    assert!(link.starts_with(&format!("{base}/#pair=")), "{link}");
    assert_eq!(printed_fingerprint(&text).as_deref(), Some(&*fingerprint));

    // The key stays private; the certificate is the one the browser is told about.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(scratch.data().join("tls/key.pem"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let cert = certificate(&scratch);
    let agent = https(&cert, Some(Duration::from_secs(20)));

    // The page, pairing, the API, all over TLS.
    let (code, _) = read(agent.get(&format!("{base}/")).call().unwrap());
    assert_eq!(code, 200);
    let page = agent.get(&format!("{base}/")).call().unwrap();
    assert!(
        page.headers().get("strict-transport-security").is_none(),
        "no HSTS for a self-signed certificate"
    );
    let code_part = link.rsplit("#pair=").next().unwrap();
    let pair_body = json!({ "code": code_part, "deviceName": "Test browser" }).to_string();
    // A request from an http:// page of the same address is cross-origin now.
    let (code, _) = read(
        agent
            .post(&format!("{base}/api/pair"))
            .header("Content-Type", "application/json")
            .header("Origin", &format!("http://127.0.0.1:{port}"))
            .send(&pair_body)
            .unwrap(),
    );
    assert_eq!(code, 403, "an http origin is refused over https");
    let (code, body) = read(
        agent
            .post(&format!("{base}/api/pair"))
            .header("Content-Type", "application/json")
            .header("Origin", &base)
            .send(&pair_body)
            .unwrap(),
    );
    assert_eq!(code, 200, "{body}");
    let token = serde_json::from_str::<Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let auth = format!("Bearer {token}");
    let (code, body) = read(
        agent
            .get(&format!("{base}/api/session"))
            .header("Authorization", &auth)
            .call()
            .unwrap(),
    );
    assert_eq!(code, 200, "{body}");
    let session: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(session["tlsFingerprint"], json!(fingerprint));
    let (code, _) = read(
        agent
            .get(&format!("{base}/api/state"))
            .header("Authorization", &auth)
            .call()
            .unwrap(),
    );
    assert_eq!(code, 200);

    // The event stream works over TLS, and ends when the device is signed out.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    {
        let (cert, url, auth) = (cert.clone(), format!("{base}/api/events"), auth.clone());
        std::thread::spawn(move || {
            let res = https(&cert, None)
                .get(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap();
            let kind = res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let _ = tx.send(format!("{} {kind}", res.status().as_u16()));
            let mut rest = Vec::new();
            let _ = res.into_body().into_reader().read_to_end(&mut rest);
            let _ = tx.send("ended".into());
        });
    }
    let opened = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(opened.starts_with("200 text/event-stream"), "{opened}");
    let out = command(&scratch).arg("--unpair-all").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(20)).as_deref(),
        Ok("ended")
    );

    // Plain HTTP on the same port is sent to the HTTPS address.
    let plain = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .build(),
    );
    let res = plain
        .get(&format!("http://127.0.0.1:{port}/desktop/"))
        .call()
        .unwrap();
    assert_eq!(res.status().as_u16(), 302);
    assert_eq!(
        res.headers().get("location").unwrap(),
        &format!("{base}/desktop/")
    );

    // A certificate nobody vouched for is refused by a client that checks.
    let strict = ureq::Agent::new_with_defaults();
    assert!(strict.get(&format!("{base}/")).call().is_err());

    // A restart reuses the certificate, so a browser that accepted it doesn't warn again.
    server.stop();
    let server = Server::start(&scratch, port);
    assert_eq!(
        printed_fingerprint(&server.banner).as_deref(),
        Some(&*fingerprint)
    );
    assert_eq!(certificate(&scratch), cert);
}

#[test]
fn https_needs_lan() {
    let scratch = Scratch::new("flags");
    for flags in [&["--https"][..], &["--tailscale", "--https"]] {
        let out = command(&scratch).args(flags).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{flags:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--https"), "{err}");
    }
}
