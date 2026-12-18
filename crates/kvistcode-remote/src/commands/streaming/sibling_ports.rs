//! Loopback ports other Kvistcode processes of this user listen on (the desktop app and a
//! headless server on the same computer), so neither offers the other as a dev server in the
//! Preview. Each process keeps one file per port, `<port>` holding its pid, in a per-user
//! folder; a file whose process is gone is ignored and cleared.

use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    #[cfg(unix)]
    {
        if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
            return PathBuf::from(run).join("kvistcode-ports");
        }
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        std::env::temp_dir().join(format!("kvistcode-ports-{uid}"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("kvistcode-ports")
    }
}

fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // 0 and negative pids name process groups, not one process.
        let pid = match libc::pid_t::try_from(pid) {
            Ok(p) if p > 0 => p,
            _ => return false,
        };
        // SAFETY: signal 0 only checks that the process exists.
        let found = unsafe { libc::kill(pid, 0) } == 0;
        found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        // No cheap check here; the owner removes its file when it stops listening.
        let _ = pid;
        true
    }
}

/// Records (or withdraws) that this process listens on `port`. Best effort.
/// Unit tests keep to the in-process list (they'd leave files behind otherwise).
pub(crate) fn announce(port: u16, listening: bool) {
    if cfg!(test) {
        return;
    }
    announce_in(&dir(), port, listening);
}

/// Whether another live Kvistcode process of this user listens on `port`.
pub(crate) fn taken_by_sibling(port: u16) -> bool {
    !cfg!(test) && taken_in(&dir(), port)
}

fn announce_in(dir: &Path, port: u16, listening: bool) {
    let file = dir.join(port.to_string());
    if listening {
        let _ = std::fs::create_dir_all(dir);
        // Clear what killed processes left behind, so the folder doesn't grow.
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if owner(&path).is_some_and(|pid| !alive(pid)) {
                let _ = std::fs::remove_file(&path);
            }
        }
        let _ = std::fs::write(&file, std::process::id().to_string());
    } else if owner(&file) == Some(std::process::id()) {
        let _ = std::fs::remove_file(&file);
    }
}

fn owner(file: &Path) -> Option<u32> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

fn taken_in(dir: &Path, port: u16) -> bool {
    let file = dir.join(port.to_string());
    match owner(&file) {
        Some(pid) if pid == std::process::id() => false,
        Some(pid) if alive(pid) => true,
        Some(_) => {
            let _ = std::fs::remove_file(&file);
            false
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_live_process_owns_the_port() {
        let dir = std::env::temp_dir().join(format!("kv-sibling-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Our own port is ours, not a sibling's (the in-process list covers it).
        announce_in(&dir, 47901, true);
        assert!(!taken_in(&dir, 47901));
        announce_in(&dir, 47901, false);
        assert!(!dir.join("47901").exists());

        // A live process: on unix, pid 1 always exists; elsewhere every recorded owner counts as live.
        std::fs::write(dir.join("47902"), "1").unwrap();
        assert!(taken_in(&dir, 47902));
        // Withdrawing a port another process owns leaves its file alone.
        announce_in(&dir, 47902, false);
        assert!(dir.join("47902").exists());

        // A dead process (pid far above any pid_max) is ignored and cleared.
        #[cfg(unix)]
        {
            std::fs::write(dir.join("47903"), "2147483000").unwrap();
            assert!(!taken_in(&dir, 47903));
            assert!(!dir.join("47903").exists());
        }
        assert!(!taken_in(&dir, 47904));

        // Announcing clears files of processes that are gone.
        #[cfg(unix)]
        {
            std::fs::write(dir.join("47905"), "2147483000").unwrap();
            announce_in(&dir, 47906, true);
            assert!(!dir.join("47905").exists());
            assert!(dir.join("47902").exists());
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
