//! A small pseudo-terminal for what the web app runs on the server: tool sign-ins (Claude
//! Code and Antigravity CLI want a terminal) and installs that may ask for the computer's
//! password. Output goes to a callback, input through a bounded queue, and stopping signals
//! the whole process group, so nothing is left running.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

/// Largest single write (a paste); bigger input is refused.
pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024;
/// How long each polite signal gets before the next, harsher one.
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_millis(1500);

/// What to run.
pub(crate) struct Spec {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Removed from the inherited environment before `env` is applied.
    pub env_remove: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
}

/// A running (or finished) process in a pseudo-terminal.
pub(crate) struct Pty {
    input: mpsc::SyncSender<Vec<u8>>,
    /// Its process group is signalled on stop (Windows kills it through `killer`).
    #[cfg(unix)]
    pid: Option<u32>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    exited: Arc<AtomicBool>,
    /// Kept open while the process runs: closing it hangs the terminal up.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
}

impl Pty {
    /// Starts `spec`. `on_output` gets everything it prints (from a reader thread);
    /// `on_exit` its exit code once it has exited and its output has been read.
    pub fn spawn(
        spec: Spec,
        mut on_output: impl FnMut(&[u8]) + Send + 'static,
        on_exit: impl FnOnce(Option<i32>) + Send + 'static,
    ) -> Result<Arc<Pty>> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows,
                cols: spec.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| anyhow!("opening a pseudo-terminal: {e}"))?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.env("TERM", "xterm-256color");
        for k in &spec.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        if let Some(cwd) = spec
            .cwd
            .clone()
            .or_else(kvistcode_core::providers::home_dir)
            .filter(|p| p.is_dir())
        {
            cmd.cwd(cwd);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("{e}"))
            .with_context(|| format!("starting {}", spec.program.display()))?;
        // Our copy of the other end would keep reads from ever ending.
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(|e| anyhow!("{e}"));
        let writer = pair.master.take_writer().map_err(|e| anyhow!("{e}"));
        let (mut reader, mut writer) = match (reader, writer) {
            (Ok(r), Ok(w)) => (r, w),
            (Err(e), _) | (_, Err(e)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let (input, queue) = mpsc::sync_channel::<Vec<u8>>(256);
        let exited = Arc::new(AtomicBool::new(false));
        let pty = Arc::new(Pty {
            input,
            #[cfg(unix)]
            pid: child.process_id(),
            killer: Mutex::new(child.clone_killer()),
            exited: exited.clone(),
            master: Mutex::new(Some(pair.master)),
        });
        // Writes block while the process doesn't read: never on the caller's thread.
        std::thread::Builder::new()
            .name("kvistcode-pty-write".into())
            .spawn(move || {
                for data in queue {
                    if writer
                        .write_all(&data)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        let (read_done, reading) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("kvistcode-pty-read".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => on_output(&buf[..n]),
                    }
                }
                let _ = read_done.send(());
            })?;
        let weak = Arc::downgrade(&pty);
        std::thread::Builder::new()
            .name("kvistcode-pty-wait".into())
            .spawn(move || {
                let code = child.wait().ok().map(|s| s.exit_code() as i32);
                exited.store(true, Ordering::SeqCst);
                // The last output first (something the process started may still hold the
                // terminal open: don't wait for it long).
                let _ = reading.recv_timeout(Duration::from_millis(800));
                if let Some(pty) = weak.upgrade() {
                    pty.master.lock().take();
                }
                on_exit(code);
            })?;
        Ok(pty)
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// Types `data` into the terminal.
    pub fn write(&self, data: &[u8]) -> Result<()> {
        if data.len() > MAX_INPUT_BYTES {
            anyhow::bail!("That's too much to type at once.");
        }
        if self.exited() {
            anyhow::bail!("It has already finished.");
        }
        self.input
            .try_send(data.to_vec())
            .map_err(|_| anyhow!("It isn't reading what's typed right now."))
    }

    /// Stops the process and whatever it started: a hang-up, then SIGTERM, then SIGKILL
    /// (on Windows, the process is killed). Returns at once; the exit callback still runs.
    pub fn kill(self: &Arc<Self>) {
        let pty = self.clone();
        let _ = std::thread::Builder::new()
            .name("kvistcode-pty-kill".into())
            .spawn(move || pty.terminate());
    }

    fn terminate(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.and_then(|p| i32::try_from(p).ok()) {
            for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGKILL] {
                if self.exited() {
                    return;
                }
                // The terminal's process leads its own process group.
                // SAFETY: plain kill(2) on a process group we started.
                unsafe {
                    libc::kill(-pid, signal);
                }
                let deadline = std::time::Instant::now() + KILL_GRACE;
                while !self.exited() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            return;
        }
        if !self.exited() {
            let _ = self.killer.lock().kill();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Spec {
        Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env_remove: vec![],
            env: vec![("GREETING".into(), "hello".into())],
            cwd: None,
            cols: 200,
            rows: 40,
        }
    }

    fn wait(rx: &mpsc::Receiver<Option<i32>>) -> Option<i32> {
        rx.recv_timeout(Duration::from_secs(20))
            .expect("the process exits")
    }

    #[test]
    fn runs_in_a_terminal_reads_input_and_reports_the_exit_code() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let o = out.clone();
        let pty = Pty::spawn(
            sh(r#"[ -t 0 ] && echo tty; echo "$GREETING"; read line; echo "got:$line"; exit 3"#),
            move |b| o.lock().extend_from_slice(b),
            move |code| tx.send(code).unwrap(),
        )
        .unwrap();
        pty.write(b"abc\r").unwrap();
        assert_eq!(wait(&rx), Some(3));
        let text = String::from_utf8_lossy(&out.lock()).into_owned();
        assert!(text.contains("tty"), "{text}");
        assert!(text.contains("hello"), "{text}");
        assert!(text.contains("got:abc"), "{text}");
        assert!(pty.exited());
        assert!(pty.write(b"x").is_err(), "nothing to type into");
    }

    #[test]
    fn kill_stops_the_process_and_what_it_started() {
        let (tx, rx) = mpsc::channel();
        let pty = Pty::spawn(
            sh("sleep 300 & sleep 300"),
            |_| {},
            move |code| tx.send(code).unwrap(),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        pty.kill();
        let _ = wait(&rx);
        assert!(pty.exited());
    }
}
