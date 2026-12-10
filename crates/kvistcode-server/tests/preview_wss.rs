//! A preview's websocket (a dev server's live reload) through `/preview/<cap>/` on the
//! `--lan --https` listener: the TLS connection must carry the upgrade through to the dev server.
//! Runs the built binary like `https.rs` (whose setup this copies): scratch HOME, in-memory
//! secrets, no session bus, LAN mode on loopback.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::{self, Connector, Message};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kvistcode-server-wss-{name}-{}",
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
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// The server, killed when dropped.
struct Server(Child);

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
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("Press Ctrl+C") {
                    let _ = tx.send(());
                }
            }
        });
        let server = Server(child);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("the server never finished starting");
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The certificate the server keeps in its data folder, DER.
fn certificate(scratch: &Scratch) -> Vec<u8> {
    let pem = std::fs::read_to_string(scratch.data().join("tls/cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in b64.bytes().filter(|c| *c != b'=') {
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
fn https(cert: &[u8]) -> ureq::Agent {
    use ureq::tls::{Certificate, RootCerts, TlsConfig};
    let roots = RootCerts::Specific(Arc::new(vec![Certificate::from_der(cert).to_owned()]));
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .build(),
    )
}

fn post(agent: &ureq::Agent, url: &str, origin: &str, auth: Option<&str>, body: Value) -> Value {
    let mut req = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Origin", origin);
    if let Some(a) = auth {
        req = req.header("Authorization", a);
    }
    let mut res = req.send(body.to_string()).unwrap();
    let status = res.status().as_u16();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    assert_eq!(status, 200, "{url}: {text}");
    serde_json::from_str(&text).unwrap()
}

/// A dev server's live-reload socket on loopback: echoes text messages.
fn echo_upstream() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().map_while(Result::ok) {
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(s) else {
                    return;
                };
                while let Ok(m) = ws.read() {
                    if m.is_text() && ws.send(m).is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

#[test]
fn preview_websockets_work_over_https() {
    let scratch = Scratch::new("hmr");
    let port = free_port();
    let base = format!("https://127.0.0.1:{port}");
    let _server = Server::start(&scratch, port);
    let cert = certificate(&scratch);
    let agent = https(&cert);

    // A browser paired with full access (previews run the dev server's pages through the server).
    let out = command(&scratch)
        .args(["--pair", "--full"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let code = text
        .lines()
        .find_map(|l| l.trim().rsplit_once("#pair=").map(|(_, c)| c.to_string()))
        .expect("a pairing link");
    let paired = post(
        &agent,
        &format!("{base}/api/pair"),
        &base,
        None,
        json!({ "code": code, "deviceName": "Test browser" }),
    );
    let auth = format!("Bearer {}", paired["token"].as_str().unwrap());

    let up = echo_upstream();
    let info = post(
        &agent,
        &format!("{base}/api/invoke/preview_proxy_start"),
        &base,
        Some(&auth),
        json!({ "agentId": "a1", "target": format!("http://127.0.0.1:{up}/") }),
    );
    let url = info["url"].as_str().unwrap();
    assert!(url.starts_with("/preview/"), "{url}");

    // The page's live-reload socket, as the browser opens it: wss:// on the server's address.
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(cert.clone()))
        .unwrap();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let (mut ws, res) = tungstenite::client_tls_with_config(
        format!("wss://127.0.0.1:{port}{url}hmr"),
        tcp,
        None,
        Some(Connector::Rustls(Arc::new(tls))),
    )
    .expect("the websocket upgrade over TLS");
    assert_eq!(res.status().as_u16(), 101);
    for word in ["ping", "reload"] {
        ws.send(Message::text(word)).unwrap();
        let echoed = ws.read().unwrap();
        assert_eq!(echoed.into_text().unwrap().as_str(), word);
    }
    let _ = ws.close(None);
}
