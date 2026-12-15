//! Voice dictation: microphone capture (cpal), local speech-to-text (whisper.cpp via
//! whisper-rs) and the model download commands. Audio stays in memory and on this
//! device: nothing is written to disk and nothing is sent anywhere. The speech model and
//! the downloads are shared with the server (`kvistcode_remote::voice::dictation`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::AppHandle;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use kvistcode_core::voice;
use kvistcode_core::Core;
use kvistcode_remote::voice::dictation::SpeechEngine;
pub use kvistcode_remote::voice::dictation::{Transcript, VoiceStatus};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{Emitter, Manager, State};

use crate::commands::CmdResult;
use crate::state::Shell;

struct Recording {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Result<Captured, String>>,
}

/// The recording slot. `Starting` is reserved before the (async) microphone open so a
/// second start is refused and a stop/cancel in that window is not lost.
#[derive(Default)]
enum Slot<T> {
    #[default]
    Idle,
    Starting(Arc<AtomicBool>),
    Active(T),
}

impl<T> Slot<T> {
    fn reserve(&mut self, stop: &Arc<AtomicBool>) -> Result<(), &'static str> {
        if matches!(self, Slot::Idle) {
            *self = Slot::Starting(stop.clone());
            Ok(())
        } else {
            Err("Already recording")
        }
    }

    /// Opening finished: becomes active unless it was cancelled meanwhile.
    fn activate(&mut self, stop: &Arc<AtomicBool>, rec: T) -> Result<(), T> {
        match self {
            Slot::Starting(s) if Arc::ptr_eq(s, stop) => {
                *self = Slot::Active(rec);
                Ok(())
            }
            _ => Err(rec),
        }
    }

    /// Opening failed: release our reservation (if still ours).
    fn release(&mut self, stop: &Arc<AtomicBool>) {
        if matches!(self, Slot::Starting(s) if Arc::ptr_eq(s, stop)) {
            *self = Slot::Idle;
        }
    }

    /// Stop/cancel: an in-flight open is told to stop; an active recording is returned.
    fn take(&mut self) -> Option<T> {
        match std::mem::replace(self, Slot::Idle) {
            Slot::Active(r) => Some(r),
            Slot::Starting(stop) => {
                stop.store(true, Ordering::Relaxed);
                None
            }
            Slot::Idle => None,
        }
    }

    /// The capture ended by itself (the microphone failed): frees the slot if it is still
    /// this recording's, opening or active (`stop_of` gives an active recording's flag).
    fn release_own(
        &mut self,
        stop: &Arc<AtomicBool>,
        stop_of: impl Fn(&T) -> &Arc<AtomicBool>,
    ) -> Option<T> {
        let ours = match self {
            Slot::Starting(s) => Arc::ptr_eq(s, stop),
            Slot::Active(r) => Arc::ptr_eq(stop_of(r), stop),
            Slot::Idle => false,
        };
        if !ours {
            return None;
        }
        match std::mem::replace(self, Slot::Idle) {
            Slot::Active(r) => Some(r),
            _ => None,
        }
    }

    #[cfg(test)]
    fn is_idle(&self) -> bool {
        matches!(self, Slot::Idle)
    }
}

struct Captured {
    mono: Vec<f32>,
    sample_rate: u32,
}

#[derive(Default)]
pub struct Dictation {
    recording: Mutex<Slot<Recording>>,
    engine: OnceLock<Arc<SpeechEngine>>,
}

impl Dictation {
    /// The microphone is opening or recording for dictation.
    pub fn is_recording(&self) -> bool {
        !matches!(*self.recording.lock(), Slot::Idle)
    }

    /// The speech model of this app's data folder (kept loaded between dictations).
    fn engine(&self, shell: &Shell) -> &Arc<SpeechEngine> {
        self.engine
            .get_or_init(|| SpeechEngine::shared(&shell.data_dir))
    }
}

// ---- payloads --------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDevice {
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LevelEvent {
    level: f32,
    elapsed_ms: u64,
}

// ---- status & devices ------------------------------------------------------------

#[tauri::command]
pub async fn voice_status(
    core: State<'_, Core>,
    shell: State<'_, Shell>,
    dict: State<'_, Dictation>,
) -> CmdResult<VoiceStatus> {
    dict.engine(&shell)
        .status(&core)
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn voice_list_devices() -> CmdResult<Vec<InputDevice>> {
    tauri::async_runtime::spawn_blocking(|| {
        let host = cpal::default_host();
        let default = host.default_input_device().and_then(|d| device_name(&d));
        let mut out: Vec<InputDevice> = Vec::new();
        for d in host.input_devices().map_err(|e| e.to_string())? {
            if let Some(name) = device_name(&d) {
                if !out.iter().any(|o| o.name == name) {
                    out.push(InputDevice {
                        is_default: default.as_deref() == Some(name.as_str()),
                        name,
                    });
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---- model download --------------------------------------------------------------

#[tauri::command]
pub async fn voice_download_model(
    app: AppHandle,
    shell: State<'_, Shell>,
    dict: State<'_, Dictation>,
    id: String,
) -> CmdResult<()> {
    let emit_app = app.clone();
    let outcome = dict
        .engine(&shell)
        .download(&id, move |event| {
            let _ = emit_app.emit("voice-download", event);
        })
        .await;
    if outcome.is_ok() {
        // The wake phrase may have been waiting for this model.
        crate::wake::apply(&app);
    }
    outcome
}

#[tauri::command]
pub fn voice_cancel_download(shell: State<'_, Shell>, dict: State<'_, Dictation>) {
    dict.engine(&shell).cancel_download();
}

#[tauri::command]
pub async fn voice_delete_model(
    app: AppHandle,
    shell: State<'_, Shell>,
    dict: State<'_, Dictation>,
    id: String,
) -> CmdResult<()> {
    dict.engine(&shell).delete(&id)?;
    // The wake phrase moves to another model, or says it needs one.
    crate::wake::apply(&app);
    Ok(())
}

// ---- recording -------------------------------------------------------------------

/// The device's human-readable name (what the Voice settings picker stores).
fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|x| x.name().to_string())
}

pub(crate) fn pick_device(name: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(name) = name {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(d) = devices.find(|d| device_name(d).as_deref() == Some(name)) {
                return Ok(d);
            }
        }
        tracing::warn!("dictation input device {name:?} not found; using the default");
    }
    host.default_input_device().ok_or_else(|| {
        "No microphone found. Connect one and check your system's sound settings.".to_string()
    })
}

pub(crate) fn mic_error(what: &str, e: impl std::fmt::Display) -> String {
    let hint = if cfg!(target_os = "macos") {
        " Check System Settings > Privacy & Security > Microphone."
    } else if cfg!(windows) {
        " Check Settings > Privacy & security > Microphone."
    } else {
        ""
    };
    format!("{what}: {e}.{hint}")
}

/// Appends mono frames to `buf` (capped) and tracks the peak level since last read.
struct Sink {
    buf: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicU32>,
    channels: usize,
    cap: usize,
}

impl Sink {
    fn push(&self, mut mono: Vec<f32>) {
        let level = voice::meter_level(&mono);
        // Keep the loudest block since the poller last looked.
        let mut cur = self.level.load(Ordering::Relaxed);
        while f32::from_bits(cur) < level {
            match self.level.compare_exchange_weak(
                cur,
                level.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => cur = v,
            }
        }
        let mut buf = self.buf.lock();
        let room = self.cap.saturating_sub(buf.len());
        mono.truncate(room);
        buf.extend_from_slice(&mono);
    }

    fn push_f32(&self, data: &[f32]) {
        self.push(voice::downmix(data, self.channels));
    }
}

fn run_capture(
    app: AppHandle,
    device_name: Option<String>,
    stop: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<Captured, String> {
    // The stream is created and dropped on this thread (it isn't Send everywhere).
    let setup = (|| {
        let device = pick_device(device_name.as_deref())?;
        let config = device
            .default_input_config()
            .map_err(|e| mic_error("Couldn't read the microphone's settings", e))?;
        let rate = config.sample_rate();
        let channels = config.channels() as usize;
        let cap = rate as usize * voice::MAX_RECORDING_SECS as usize;
        let buf = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 30)));
        let level = Arc::new(AtomicU32::new(0));
        let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let sink = Arc::new(Sink {
            buf: buf.clone(),
            level: level.clone(),
            channels,
            cap,
        });
        let err_slot = failure.clone();
        let err_stop = stop.clone();
        let on_err = move |e: cpal::Error| {
            // cpal 0.17+ also reports recoverable conditions here; only real
            // failures should end the recording (as with cpal 0.16).
            if matches!(
                e.kind(),
                cpal::ErrorKind::Xrun
                    | cpal::ErrorKind::RealtimeDenied
                    | cpal::ErrorKind::DeviceChanged
            ) {
                return;
            }
            *err_slot.lock() = Some(mic_error("The microphone stopped working", e));
            err_stop.store(true, Ordering::Relaxed);
        };
        let stream_config: cpal::StreamConfig = config.into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => {
                let s = sink.clone();
                device.build_input_stream(
                    stream_config,
                    move |d: &[f32], _| s.push_f32(d),
                    on_err,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let s = sink.clone();
                device.build_input_stream(
                    stream_config,
                    move |d: &[i16], _| {
                        let f: Vec<f32> = d.iter().map(|v| *v as f32 / 32768.0).collect();
                        s.push_f32(&f)
                    },
                    on_err,
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let s = sink.clone();
                device.build_input_stream(
                    stream_config,
                    move |d: &[u16], _| {
                        let f: Vec<f32> =
                            d.iter().map(|v| (*v as f32 - 32768.0) / 32768.0).collect();
                        s.push_f32(&f)
                    },
                    on_err,
                    None,
                )
            }
            cpal::SampleFormat::I32 => {
                let s = sink.clone();
                device.build_input_stream(
                    stream_config,
                    move |d: &[i32], _| {
                        let f: Vec<f32> = d.iter().map(|v| *v as f32 / 2_147_483_648.0).collect();
                        s.push_f32(&f)
                    },
                    on_err,
                    None,
                )
            }
            other => return Err(format!("Unsupported microphone sample format: {other:?}")),
        }
        .map_err(|e| mic_error("Couldn't open the microphone", e))?;
        stream
            .play()
            .map_err(|e| mic_error("Couldn't start the microphone", e))?;
        Ok((stream, buf, level, failure, rate, cap))
    })();

    let (stream, buf, level, failure, rate, cap) = match setup {
        Ok(v) => {
            let _ = ready.send(Ok(()));
            v
        }
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };

    let started = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(60));
        let lvl = f32::from_bits(level.swap(0, Ordering::Relaxed));
        let _ = app.emit(
            "voice-level",
            LevelEvent {
                level: lvl,
                elapsed_ms: started.elapsed().as_millis() as u64,
            },
        );
        if buf.lock().len() >= cap {
            // Hit the maximum: tell the UI and end the capture ourselves.
            let _ = app.emit("voice-limit", ());
            break;
        }
    }
    drop(stream);
    if let Some(e) = failure.lock().take() {
        // Unplugged or failed mid-recording: the UI still shows "recording", so tell it, and
        // free the slot so the wake phrase listens again even if no one calls stop.
        if let Some(dict) = app.try_state::<Dictation>() {
            // Dropping our own handle only detaches this thread.
            drop(dict.recording.lock().release_own(&stop, |r| &r.stop));
        }
        let _ = app.emit("voice-error", &e);
        return Err(e);
    }
    let mono = std::mem::take(&mut *buf.lock());
    Ok(Captured {
        mono,
        sample_rate: rate,
    })
}

#[tauri::command]
pub async fn voice_start(
    app: AppHandle,
    core: State<'_, Core>,
    shell: State<'_, Shell>,
    dict: State<'_, Dictation>,
) -> CmdResult<()> {
    let device = core
        .settings()
        .map_err(|e| format!("{e:#}"))?
        .voice
        .input_device;
    if dict.engine(&shell).is_transcribing() {
        return Err("Still transcribing the previous recording".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    dict.recording.lock().reserve(&stop)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = {
        let thread_stop = stop.clone();
        std::thread::Builder::new()
            .name("kvistcode-dictation-capture".into())
            .spawn(move || run_capture(app, device, thread_stop, tx))
            .map_err(|e| {
                dict.recording.lock().release(&stop);
                e.to_string()
            })?
    };
    // Wait for the microphone to open so permission/device errors surface right away.
    let opened = tauri::async_runtime::spawn_blocking(move || {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(res) => (res, false),
            Err(_) => (Err("Timed out opening the microphone".into()), true),
        }
    })
    .await
    .map_err(|e| e.to_string());
    let (opened, timed_out) = match opened {
        Ok(o) => o,
        Err(e) => {
            dict.recording.lock().release(&stop);
            stop.store(true, Ordering::Relaxed);
            return Err(e);
        }
    };
    if let Err(e) = opened {
        dict.recording.lock().release(&stop);
        stop.store(true, Ordering::Relaxed);
        // Never block on a hung OS audio driver after a timeout; for normal open errors, join off-runtime.
        if !timed_out {
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = thread.join();
            })
            .await;
        }
        return Err(e);
    }
    let rec = Recording {
        stop: stop.clone(),
        thread,
    };
    let activated = dict.recording.lock().activate(&stop, rec);
    if let Err(rec) = activated {
        // Stopped or cancelled while the microphone was opening.
        rec.stop.store(true, Ordering::Relaxed);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = rec.thread.join();
        })
        .await;
        return Err("Recording cancelled".into());
    }
    Ok(())
}

/// Stops a recording and returns what was captured (or the capture error).
async fn finish_recording(dict: &Dictation) -> CmdResult<Option<Captured>> {
    let taken = dict.recording.lock().take();
    let Some(rec) = taken else {
        return Ok(None);
    };
    rec.stop.store(true, Ordering::Relaxed);
    tauri::async_runtime::spawn_blocking(move || rec.thread.join())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| "The recorder crashed".to_string())?
        .map(Some)
}

#[tauri::command]
pub async fn voice_cancel(dict: State<'_, Dictation>) -> CmdResult<()> {
    let _ = finish_recording(&dict).await;
    Ok(())
}

// ---- transcription ---------------------------------------------------------------

#[tauri::command]
pub async fn voice_stop(
    core: State<'_, Core>,
    shell: State<'_, Shell>,
    dict: State<'_, Dictation>,
) -> CmdResult<Transcript> {
    let voice_settings = core.settings().map_err(|e| format!("{e:#}"))?.voice;
    let captured = finish_recording(&dict).await?;
    let Some(captured) = captured else {
        return Ok(Transcript::empty());
    };
    dict.engine(&shell)
        .transcribe(&voice_settings, captured.mono, captured.sample_rate)
        .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn slot_state_machine() {
        let stop = || Arc::new(AtomicBool::new(false));
        let mut slot: Slot<u8> = Slot::Idle;
        let a = stop();
        assert!(slot.reserve(&a).is_ok());
        // A second start while opening is refused.
        assert!(slot.reserve(&stop()).is_err());
        // Stop during Starting cancels the open and frees the slot.
        assert!(slot.take().is_none());
        assert!(a.load(Ordering::Relaxed));
        assert!(slot.is_idle());
        // The cancelled open finishing late must not claim the slot.
        assert_eq!(slot.activate(&a, 1), Err(1));
        // A new start is not hijacked by the old one either.
        let b = stop();
        slot.reserve(&b).unwrap();
        assert_eq!(slot.activate(&a, 2), Err(2));
        assert!(slot.activate(&b, 3).is_ok());
        assert_eq!(slot.take(), Some(3));
        // Failed open releases only its own reservation.
        let c = stop();
        slot.reserve(&c).unwrap();
        slot.release(&b);
        assert!(!slot.is_idle());
        slot.release(&c);
        assert!(slot.is_idle());
    }

    #[test]
    fn a_failed_capture_frees_only_its_own_slot() {
        let stop = || Arc::new(AtomicBool::new(false));
        let mut slot: Slot<Arc<AtomicBool>> = Slot::Idle;
        let (a, b) = (stop(), stop());
        // Failing while the open is still being confirmed.
        slot.reserve(&a).unwrap();
        assert!(slot.release_own(&a, |r| r).is_none());
        assert!(slot.is_idle());
        // Failing while recording hands the recording back.
        slot.reserve(&a).unwrap();
        slot.activate(&a, a.clone()).unwrap();
        assert!(slot
            .release_own(&a, |r| r)
            .is_some_and(|r| Arc::ptr_eq(&r, &a)));
        assert!(slot.is_idle());
        // An old capture never ends a newer recording.
        slot.reserve(&b).unwrap();
        slot.activate(&b, b.clone()).unwrap();
        assert!(slot.release_own(&a, |r| r).is_none());
        assert!(!slot.is_idle());
    }

    use super::*;

    /// Needs a sound server/device; enumerates only, never records.
    /// Run with `cargo test -p kvistcode-desktop -- --ignored --nocapture enumerates_input_devices`.
    #[test]
    #[ignore]
    fn enumerates_input_devices() {
        let host = cpal::default_host();
        let mut n = 0;
        for d in host.input_devices().unwrap() {
            println!("input device: {:?} id={:?}", device_name(&d), d.id().ok());
            n += 1;
        }
        println!(
            "default: {:?}",
            host.default_input_device().and_then(|d| device_name(&d))
        );
        assert!(n > 0, "no input devices enumerated");
    }
}
