//! Started under `nohup`, the server keeps running when its terminal closes (SIGHUP).
//! Same sandbox as `server.rs`: scratch HOME, in-memory secrets, no session bus, no display.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn nohup_keeps_the_server_running_on_sighup() {
    let dir = std::env::temp_dir().join(format!("kvistcode-server-sighup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = Command::new("nohup")
        .arg(env!("CARGO_BIN_EXE_kvistcode-server"))
        .env_remove("BROWSER")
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
        .arg(dir.join("data"))
        .arg("--port")
        .arg(port.to_string())
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting kvistcode-server under nohup");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("Press Ctrl+C") {
                let _ = tx.send(());
            }
        }
    });
    let started = rx.recv_timeout(Duration::from_secs(60)).is_ok();
    let pid = child.id().to_string();
    let signal = |name: &str| {
        Command::new("kill")
            .arg(format!("-{name}"))
            .arg(&pid)
            .status()
            .unwrap()
    };
    if !started {
        signal("KILL");
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        panic!("the server never finished starting");
    }
    // Give it time to be waiting for signals, then hang up.
    std::thread::sleep(Duration::from_millis(500));
    assert!(signal("HUP").success());
    std::thread::sleep(Duration::from_secs(1));
    let alive = child.try_wait().unwrap().is_none();
    // Stop it either way, by pid (never by name).
    signal("TERM");
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if child.try_wait().unwrap().is_none() {
        signal("KILL");
        let _ = child.wait();
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(alive, "SIGHUP stopped a server started with nohup");
}
