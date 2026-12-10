//! Wake phrase: listens on this computer for the user's phrase ("Hey Kvistcode") and starts
//! the voice assistant, or wakes a paused one. Nothing leaves the computer: the microphone
//! is cut into utterances by loudness and each one is transcribed by the local dictation
//! model, then matched by sound (`kvistcode_core::wake`). Off by default. While the
//! assistant is listening or the user dictates, the microphone is theirs and this waits.
//! The detector and the model setup are shared with the server
//! (`kvistcode_remote::voice::wake`); this file owns the microphone and the thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use kvistcode_core::{voice, Core};
use kvistcode_remote::voice::wake::{
    desired, load_model, tidy, Config, Desired, Detector, Ear, WakeEvent,
};
pub use kvistcode_remote::voice::wake::{
    WakeState, WakeStatus, PREFERRED_MODEL, STATUS_EVENT, WAKE_EVENT,
};
use parking_lot::Mutex;
use tauri::{Emitter, Manager, State};
use tracing::{info, warn};

use crate::dictation::{mic_error, Dictation};
use crate::state::Shell;
use crate::voice_assistant::VoiceAssistant;
use crate::AppHandle;

/// How often the microphone's audio is taken and looked at.
const TICK: Duration = Duration::from_millis(100);
/// Before opening the microphone again after it failed.
const MIC_RETRY: Duration = Duration::from_secs(10);
/// Audio kept while a transcription runs; more than this is dropped, not queued.
const MAX_BUFFER_SECS: usize = 20;

struct Running {
    config: Config,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    status: WakeStatus,
}

#[derive(Default)]
pub struct WakeWord {
    inner: Mutex<Inner>,
}

impl WakeWord {
    fn set_status(&self, app: &AppHandle, status: WakeStatus) {
        let mut inner = self.inner.lock();
        if inner.status != status {
            inner.status = status.clone();
            drop(inner);
            let _ = app.emit(STATUS_EVENT, status);
        }
    }

    /// From a listener thread: ignored once that thread has been replaced or stopped.
    fn publish(&self, app: &AppHandle, stop: &Arc<AtomicBool>, status: WakeStatus) {
        let mut inner = self.inner.lock();
        let current = inner
            .running
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(&r.stop, stop));
        if current && inner.status != status {
            inner.status = status.clone();
            drop(inner);
            let _ = app.emit(STATUS_EVENT, status);
        }
    }

    fn stop(&self) {
        if let Some(r) = self.inner.lock().running.take() {
            r.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Starts, restarts or stops the listener to match the settings and the installed models.
/// Called at startup, after settings are saved and after a model is downloaded or deleted.
pub fn apply(app: &AppHandle) {
    let (Some(ww), Some(core), Some(shell)) = (
        app.try_state::<WakeWord>(),
        app.try_state::<Core>(),
        app.try_state::<Shell>(),
    ) else {
        return;
    };
    let settings = match core.settings() {
        Ok(s) => s,
        Err(e) => {
            warn!("wake phrase: could not load settings: {e:#}");
            return;
        }
    };
    let phrase = tidy(&settings.voice_assistant.wake_phrase);
    let desired = desired(&settings, &shell.data_dir);
    let mut inner = ww.inner.lock();
    if let (Desired::Listen(cfg), Some(r)) = (&desired, inner.running.as_ref()) {
        if r.config == *cfg && !r.thread.is_finished() {
            return;
        }
    }
    // The old thread lets go of the microphone within a tick.
    if let Some(r) = inner.running.take() {
        r.stop.store(true, Ordering::Relaxed);
    }
    let status = match desired {
        Desired::Off => WakeStatus {
            phrase,
            ..Default::default()
        },
        Desired::NeedsModel => WakeStatus {
            state: WakeState::NeedsModel,
            phrase,
            model: Some(PREFERRED_MODEL.into()),
            message: None,
        },
        Desired::Listen(config) => {
            let status = WakeStatus {
                state: WakeState::Starting,
                phrase: config.phrase.clone(),
                model: Some(config.model.into()),
                message: None,
            };
            let stop = Arc::new(AtomicBool::new(false));
            let thread_app = app.clone();
            let thread_cfg = config.clone();
            let thread_stop = stop.clone();
            let data_dir = shell.data_dir.clone();
            match std::thread::Builder::new()
                .name("kvistcode-wake".into())
                .spawn(move || listen(thread_app, thread_cfg, data_dir, thread_stop))
            {
                Ok(thread) => {
                    inner.running = Some(Running {
                        config,
                        stop,
                        thread,
                    });
                    status
                }
                Err(e) => WakeStatus {
                    state: WakeState::Error,
                    message: Some(format!("Couldn't start listening: {e}")),
                    ..status
                },
            }
        }
    };
    drop(inner);
    ww.set_status(app, status);
}

/// Lets go of the microphone (on quit and before an update installs).
pub fn shutdown(app: &AppHandle) {
    if let Some(ww) = app.try_state::<WakeWord>() {
        ww.stop();
    }
}

#[tauri::command]
pub fn va_wake_status(ww: State<'_, WakeWord>) -> WakeStatus {
    ww.inner.lock().status.clone()
}

// ---- the listener ----------------------------------------------------------------

/// Why the listener should leave the microphone alone right now.
fn mic_busy(app: &AppHandle) -> Option<&'static str> {
    if app
        .try_state::<VoiceAssistant>()
        .is_some_and(|va| va.holds_mic())
    {
        return Some("Paused while the assistant is listening.");
    }
    if app
        .try_state::<Dictation>()
        .is_some_and(|d| d.is_recording())
    {
        return Some("Paused while you dictate.");
    }
    None
}
fn listen(app: AppHandle, cfg: Config, data_dir: std::path::PathBuf, stop: Arc<AtomicBool>) {
    let report = |state: WakeState, message: Option<String>| {
        if let Some(ww) = app.try_state::<WakeWord>() {
            ww.publish(
                &app,
                &stop,
                WakeStatus {
                    state,
                    phrase: cfg.phrase.clone(),
                    model: Some(cfg.model.into()),
                    message,
                },
            );
        }
    };
    let ctx = match load_model(&data_dir, cfg.model) {
        Ok(ctx) => ctx,
        Err(e) => {
            warn!("wake phrase: {e}");
            report(WakeState::Error, Some(e));
            return;
        }
    };
    let mut ear = match Ear::new(&ctx, &cfg) {
        Ok(ear) => ear,
        Err(e) => {
            report(WakeState::Error, Some(e));
            return;
        }
    };
    let mut live: Option<(Mic, Detector)> = None;
    let mut retry_at: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(why) = mic_busy(&app) {
            live = None;
            report(WakeState::Waiting, Some(why.into()));
            std::thread::sleep(TICK);
            continue;
        }
        if live.is_none() {
            if retry_at.is_some_and(|t| Instant::now() < t) {
                std::thread::sleep(TICK);
                continue;
            }
            match Mic::open(cfg.input_device.as_deref()) {
                Ok(mic) => {
                    let detector = Detector::new(mic.rate, &cfg.phrase);
                    live = Some((mic, detector));
                    retry_at = None;
                    report(WakeState::Listening, None);
                }
                Err(e) => {
                    warn!("wake phrase: {e}");
                    report(WakeState::Error, Some(e));
                    retry_at = Some(Instant::now() + MIC_RETRY);
                    continue;
                }
            }
        }
        std::thread::sleep(TICK);
        let Some((mic, detector)) = live.as_mut() else {
            continue;
        };
        let failure = mic.failure.lock().take();
        if let Some(e) = failure {
            warn!("wake phrase: microphone error: {e}");
            live = None;
            report(
                WakeState::Error,
                Some(mic_error("The microphone stopped", e)),
            );
            retry_at = Some(Instant::now() + MIC_RETRY);
            continue;
        }
        let samples = std::mem::take(&mut *mic.buf.lock());
        if let Some(heard) = detector.feed(&samples, &mut |audio| ear.hear(audio)) {
            trigger(&app, heard.request);
        }
    }
}

/// Starts the assistant (the window does, so it shows what is going on), or wakes the
/// paused one. What was said is never logged.
fn trigger(app: &AppHandle, request: Option<String>) {
    info!("wake phrase heard");
    if app
        .try_state::<VoiceAssistant>()
        .is_some_and(|va| va.wake(request.clone()))
    {
        return;
    }
    crate::window::reveal_main(app);
    if let Err(e) = app.emit(WAKE_EVENT, WakeEvent { request }) {
        warn!("could not send the wake phrase to the window: {e}");
    }
}

/// The microphone, as mono samples at its own rate. Opened and dropped on the listener
/// thread (a stream isn't Send everywhere).
struct Mic {
    _stream: cpal::Stream,
    buf: Arc<Mutex<Vec<f32>>>,
    failure: Arc<Mutex<Option<String>>>,
    rate: u32,
}

impl Mic {
    fn open(device_name: Option<&str>) -> Result<Mic, String> {
        let device = crate::dictation::pick_device(device_name)?;
        let config = device
            .default_input_config()
            .map_err(|e| mic_error("Couldn't read the microphone's settings", e))?;
        let (rate, channels) = (config.sample_rate(), config.channels() as usize);
        let buf = Arc::new(Mutex::new(Vec::new()));
        let failure = Arc::new(Mutex::new(None));
        let cap = rate as usize * MAX_BUFFER_SECS;
        let sink = {
            let buf = buf.clone();
            move |frames: &[f32]| {
                let mono = voice::downmix(frames, channels);
                let mut b = buf.lock();
                if b.len() + mono.len() <= cap {
                    b.extend_from_slice(&mono);
                }
            }
        };
        let on_err = {
            let failure = failure.clone();
            move |e: cpal::Error| {
                if !matches!(
                    e.kind(),
                    cpal::ErrorKind::Xrun
                        | cpal::ErrorKind::RealtimeDenied
                        | cpal::ErrorKind::DeviceChanged
                ) {
                    *failure.lock() = Some(e.to_string());
                }
            }
        };
        let cfg: cpal::StreamConfig = config.into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => build::<f32>(&device, cfg, sink, on_err),
            cpal::SampleFormat::I16 => build::<i16>(&device, cfg, sink, on_err),
            cpal::SampleFormat::U16 => build::<u16>(&device, cfg, sink, on_err),
            cpal::SampleFormat::I32 => build::<i32>(&device, cfg, sink, on_err),
            other => Err(format!("Unsupported microphone sample format: {other:?}")),
        }?;
        stream
            .play()
            .map_err(|e| mic_error("Couldn't start the microphone", e))?;
        Ok(Mic {
            _stream: stream,
            buf,
            failure,
            rate,
        })
    }
}

fn build<T>(
    device: &cpal::Device,
    cfg: cpal::StreamConfig,
    mut sink: impl FnMut(&[f32]) + Send + 'static,
    on_err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    device
        .build_input_stream(
            cfg,
            move |d: &[T], _| {
                let f: Vec<f32> = d.iter().map(|s| s.to_sample::<f32>()).collect();
                sink(&f);
            },
            on_err,
            None,
        )
        .map_err(|e| mic_error("Couldn't open the microphone", e))
}
