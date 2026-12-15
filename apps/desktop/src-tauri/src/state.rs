//! Shell-side shared state (things the core doesn't own).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use kvistcode_core::{NavigateTarget, ProviderInfo};
use kvistcode_remote::commands::ProviderCache;
use parking_lot::Mutex;

pub struct Shell {
    pub data_dir: PathBuf,
    /// Last `providers::detect()` result (shared with the commands in `kvistcode_remote`).
    pub providers: ProviderCache,
    /// The global hotkey currently registered with the OS.
    pub hotkey: Mutex<Option<String>>,
    /// The voice assistant hotkey currently registered with the OS.
    pub va_hotkey: Mutex<Option<String>>,
    /// Where a cold start asked to go (`kvistcode --new-agent`), until the UI takes it.
    pub pending_nav: Mutex<Option<NavigateTarget>>,
    /// A cold start asked for the voice assistant (`kvistcode --voice-assistant`), until
    /// the UI takes it.
    pub pending_voice_assistant: AtomicBool,
}

impl Shell {
    pub fn new(data_dir: PathBuf) -> Self {
        Shell {
            providers: ProviderCache::new(data_dir.clone()),
            data_dir,
            hotkey: Mutex::new(None),
            va_hotkey: Mutex::new(None),
            pending_nav: Mutex::new(None),
            pending_voice_assistant: AtomicBool::new(false),
        }
    }

    /// Cached detection result, detecting on first use. Concurrent callers wait for
    /// the same detection instead of racing.
    pub async fn providers(&self) -> Vec<ProviderInfo> {
        self.providers.get().await
    }

    /// Re-runs detection (after installs, or when the user asks).
    pub async fn refresh_providers(&self) -> Vec<ProviderInfo> {
        self.providers.refresh().await
    }
}
