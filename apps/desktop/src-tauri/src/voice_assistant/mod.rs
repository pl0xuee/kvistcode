//! Voice assistant: talk to Kvistcode through OpenAI's Realtime API or GPT-Live.
//!
//! The session, its tools and its cost are shared with the server
//! (`kvistcode_remote::voice::assistant`); this app brings this computer's microphone and
//! speakers ([`system_audio`]) and sends the events to the window. The key is read from the
//! OS keychain in Rust and never reaches the webview.

mod system_audio;

use std::sync::Arc;

use crate::AppHandle;
use kvistcode_core::Core;
use kvistcode_remote::pr_status::PrCache;
use kvistcode_remote::voice::assistant::{self, ActionLog, LogEntry, MonthUsage, VaEvent};
use tauri::{Emitter, Manager, State};

use crate::commands::CmdResult;
pub use kvistcode_remote::voice::assistant::{ScreenContext, VoiceAssistant};

/// `request`: what the user said after the wake phrase, asked as soon as the session is up.
#[tauri::command]
pub async fn va_start(
    app: AppHandle,
    core: State<'_, Core>,
    va: State<'_, VoiceAssistant>,
    pr: State<'_, PrCache>,
    request: Option<String>,
) -> CmdResult<()> {
    let input_device = core.settings().ok().and_then(|s| s.voice.input_device);
    let emit_app = app.clone();
    va.start(
        &core,
        request,
        Arc::new(move |event| {
            let _ = emit_app.emit(assistant::EVENT, event);
        }),
        Box::new(system_audio::SystemAudio { input_device }),
        pr.inner().clone(),
    )
}

#[tauri::command]
pub fn va_stop(va: State<'_, VoiceAssistant>) {
    va.stop();
}

/// Mute / unmute. Muting is the same state as "pause listening" and "go to sleep": the
/// connection and the microphone are closed until unmuted.
#[tauri::command]
pub fn va_set_muted(va: State<'_, VoiceAssistant>, muted: bool) {
    va.set_muted(muted);
}

/// The UI reports what is on screen (view, open agent, highlighted text).
#[tauri::command]
pub fn va_set_screen(va: State<'_, VoiceAssistant>, core: State<'_, Core>, screen: ScreenContext) {
    va.set_screen(&core, screen);
}

/// The user's answer to a confirmation card.
#[tauri::command]
pub fn va_confirm(va: State<'_, VoiceAssistant>, id: String, accept: bool) {
    va.confirm(id, accept);
}

/// What the user typed in the panel. `false`: no session is running.
#[tauri::command]
pub fn va_say(va: State<'_, VoiceAssistant>, text: String) -> bool {
    va.say(text)
}

/// Go on past the maximum session length.
#[tauri::command]
pub fn va_extend(va: State<'_, VoiceAssistant>) {
    va.extend();
}

/// Takes back something the assistant did.
#[tauri::command]
pub async fn va_undo(
    va: State<'_, VoiceAssistant>,
    core: State<'_, Core>,
    id: String,
) -> CmdResult<ActionLog> {
    va.undo(&core, &id).await
}

/// The conversation so far (kept in memory only).
#[tauri::command]
pub fn va_log(va: State<'_, VoiceAssistant>) -> Vec<LogEntry> {
    va.log()
}

/// What a window that missed the events needs to show the running session; empty: none.
#[tauri::command]
pub fn va_snapshot(va: State<'_, VoiceAssistant>) -> Vec<VaEvent> {
    va.snapshot()
}

#[tauri::command]
pub fn va_active(va: State<'_, VoiceAssistant>) -> bool {
    va.active()
}

/// Ends an active session and waits (at most 2 s) for its usage to be recorded.
pub async fn shutdown(app: &AppHandle) {
    if let Some(va) = app.try_state::<VoiceAssistant>() {
        va.shutdown().await;
    }
}

#[tauri::command]
pub async fn va_usage(core: State<'_, Core>) -> CmdResult<MonthUsage> {
    Ok(assistant::usage(&core))
}

#[tauri::command]
pub fn va_voices(model: Option<String>) -> Vec<&'static str> {
    assistant::voices(model.as_deref())
}
