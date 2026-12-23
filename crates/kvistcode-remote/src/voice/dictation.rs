//! Voice dictation's speech side: the model download commands, local speech-to-text
//! (whisper.cpp via whisper-rs) and the model kept in memory between dictations. Capture is
//! the host's: the desktop app records this computer's microphone, the server gets the audio
//! from the browser. Audio stays in memory: nothing is written to disk and nothing is sent
//! anywhere.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kvistcode_core::voice::{self, ModelInfo};
use kvistcode_core::{Core, VoiceSettings};
use parking_lot::Mutex;
use serde::Serialize;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// The model is dropped from memory after this long without a dictation.
const MODEL_IDLE_UNLOAD: Duration = Duration::from_secs(10 * 60);
/// Recordings shorter than this are treated as accidental clicks.
pub const MIN_SAMPLES_16K: usize = voice::WHISPER_SAMPLE_RATE as usize * 3 / 10;
/// Set (to any text) to answer every transcription with that text instead of running the
/// model. For tests of the whole app (the server's browser check); never set in normal use.
pub const FAKE_SPEECH_ENV: &str = "KVISTCODE_FAKE_SPEECH";

/// Turns 16 kHz mono audio into text. The real one is whisper.cpp; tests use a fake.
pub trait SpeechBackend: Send + Sync {
    fn transcribe(
        &self,
        data_dir: &Path,
        spec: &'static voice::ModelSpec,
        audio: &[f32],
        language: Option<&str>,
    ) -> Result<String, String>;
}

/// Answers every transcription with the same text (see [`FAKE_SPEECH_ENV`]).
pub struct FakeSpeech(pub String);

impl SpeechBackend for FakeSpeech {
    fn transcribe(
        &self,
        _: &Path,
        _: &'static voice::ModelSpec,
        _: &[f32],
        _: Option<&str>,
    ) -> Result<String, String> {
        Ok(self.0.clone())
    }
}

/// The fake set by [`FAKE_SPEECH_ENV`], if any.
pub fn fake_from_env() -> Option<String> {
    std::env::var(FAKE_SPEECH_ENV)
        .ok()
        .filter(|t| !t.trim().is_empty())
}

struct Loaded {
    model_id: String,
    ctx: Arc<WhisperContext>,
    last_used: Instant,
}

/// whisper.cpp, with the model kept loaded until it idles.
#[derive(Default)]
struct Whisper {
    model: Arc<Mutex<Option<Loaded>>>,
    reaper_started: AtomicBool,
    busy: Arc<AtomicUsize>,
}

impl Whisper {
    fn context(
        &self,
        data_dir: &Path,
        spec: &'static voice::ModelSpec,
    ) -> Result<Arc<WhisperContext>, String> {
        if !self.reaper_started.swap(true, Ordering::Relaxed) {
            start_reaper(self.model.clone(), self.busy.clone());
        }
        let mut slot = self.model.lock();
        match slot.as_mut() {
            Some(l) if l.model_id == spec.id => {
                l.last_used = Instant::now();
                Ok(l.ctx.clone())
            }
            _ => {
                *slot = None;
                voice::verify_once(data_dir, spec).map_err(|e| format!("{e:#}"))?;
                let ctx = Arc::new(
                    WhisperContext::new_with_params(
                        voice::model_path(data_dir, spec),
                        WhisperContextParameters::default(),
                    )
                    .map_err(|e| format!("Couldn't load the speech model: {e}"))?,
                );
                *slot = Some(Loaded {
                    model_id: spec.id.to_string(),
                    ctx: ctx.clone(),
                    last_used: Instant::now(),
                });
                Ok(ctx)
            }
        }
    }

    fn unload(&self, model_id: &str) {
        let mut loaded = self.model.lock();
        if loaded.as_ref().is_some_and(|l| l.model_id == model_id) {
            *loaded = None;
        }
    }
}

impl SpeechBackend for Whisper {
    fn transcribe(
        &self,
        data_dir: &Path,
        spec: &'static voice::ModelSpec,
        audio: &[f32],
        language: Option<&str>,
    ) -> Result<String, String> {
        self.busy.fetch_add(1, Ordering::SeqCst);
        let result = self
            .context(data_dir, spec)
            .and_then(|ctx| transcribe(&ctx, audio, language));
        if let Some(l) = self.model.lock().as_mut() {
            l.last_used = Instant::now();
        }
        self.busy.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

fn start_reaper(model: Arc<Mutex<Option<Loaded>>>, busy: Arc<AtomicUsize>) {
    let _ = std::thread::Builder::new()
        .name("kvistcode-dictation-reaper".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(30));
            if busy.load(Ordering::Relaxed) > 0 {
                continue;
            }
            let mut slot = model.lock();
            if slot
                .as_ref()
                .is_some_and(|l| l.last_used.elapsed() >= MODEL_IDLE_UNLOAD)
            {
                *slot = None;
                tracing::info!("dictation model unloaded after idling");
            }
        });
}

pub fn clean_transcript(raw: &str) -> String {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    // Whisper marks non-speech as "[BLANK_AUDIO]", "(silence)", "[Music]" and the like.
    let bracketed = (text.starts_with('[') && text.ends_with(']'))
        || (text.starts_with('(') && text.ends_with(')'))
        || (text.starts_with('*') && text.ends_with('*'));
    if bracketed {
        String::new()
    } else {
        text
    }
}

pub fn transcribe(
    ctx: &WhisperContext,
    audio: &[f32],
    language: Option<&str>,
) -> Result<String, String> {
    let mut state = ctx
        .create_state()
        .map_err(|e| format!("Couldn't start the speech model: {e}"))?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    params.set_n_threads(threads as i32);
    params.set_language(Some(language.unwrap_or("auto")));
    params.set_translate(false);
    params.set_no_context(true);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    state
        .full(params, audio)
        .map_err(|e| format!("Transcription failed: {e}"))?;
    let mut text = String::new();
    for i in 0..state.full_n_segments() {
        if let Some(seg) = state.get_segment(i) {
            if let Ok(s) = seg.to_str_lossy() {
                text.push_str(&s);
            }
        }
    }
    Ok(clean_transcript(&text))
}

// ---- payloads --------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceStatus {
    pub models: Vec<ModelInfo>,
    pub languages: Vec<(&'static str, &'static str)>,
    pub max_recording_secs: u32,
    /// The model id picked in settings, and whether it is downloaded.
    pub model: String,
    pub ready: bool,
    pub downloading: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadEvent {
    pub id: String,
    pub done: u64,
    pub total: u64,
    /// "progress" | "done" | "error" | "cancelled"
    pub state: &'static str,
    pub error: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    pub text: String,
    pub auto_send: bool,
}

impl Transcript {
    pub fn empty() -> Self {
        Transcript {
            text: String::new(),
            auto_send: false,
        }
    }
}

// ---- the engine ------------------------------------------------------------------

/// The model downloading, if any, and its cancel flag.
type Download = Arc<Mutex<Option<(String, Arc<AtomicBool>)>>>;

/// The speech model of one data folder: downloads, deletes and transcriptions. One per
/// folder and process ([`SpeechEngine::shared`]), so the desktop window and its server use the
/// same loaded model and the same download.
pub struct SpeechEngine {
    data_dir: PathBuf,
    whisper: Arc<Whisper>,
    /// Replaces whisper.cpp (tests; [`FAKE_SPEECH_ENV`]).
    fake: Mutex<Option<Arc<dyn SpeechBackend>>>,
    download: Download,
    transcribing: Arc<AtomicUsize>,
}

/// One count in a busy counter, given back when dropped: also when the request waiting for
/// the work went away (the server drops it when a browser disconnects), since the work runs on.
struct Busy(Arc<AtomicUsize>);

impl Busy {
    fn hold(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Busy(counter.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Frees the download slot when its download ends, however it ends.
struct DownloadSlot {
    slot: Download,
    cancel: Arc<AtomicBool>,
}

impl Drop for DownloadSlot {
    fn drop(&mut self) {
        let mut slot = self.slot.lock();
        if slot
            .as_ref()
            .is_some_and(|(_, c)| Arc::ptr_eq(c, &self.cancel))
        {
            *slot = None;
        }
    }
}

static ENGINES: Mutex<Vec<(PathBuf, Weak<SpeechEngine>)>> = Mutex::new(Vec::new());

impl SpeechEngine {
    fn new(data_dir: PathBuf) -> Self {
        let fake = fake_from_env().map(|t| Arc::new(FakeSpeech(t)) as Arc<dyn SpeechBackend>);
        SpeechEngine {
            data_dir,
            whisper: Arc::default(),
            fake: Mutex::new(fake),
            download: Arc::default(),
            transcribing: Arc::default(),
        }
    }

    /// The engine for `data_dir`, made on first use.
    pub fn shared(data_dir: &Path) -> Arc<SpeechEngine> {
        let mut all = ENGINES.lock();
        all.retain(|(_, e)| e.strong_count() > 0);
        if let Some(e) = all
            .iter()
            .find(|(d, _)| d == data_dir)
            .and_then(|(_, e)| e.upgrade())
        {
            return e;
        }
        let engine = Arc::new(SpeechEngine::new(data_dir.to_path_buf()));
        all.push((data_dir.to_path_buf(), Arc::downgrade(&engine)));
        engine
    }

    /// Answers transcriptions with `backend` instead of whisper.cpp (tests).
    pub fn set_backend(&self, backend: Arc<dyn SpeechBackend>) {
        *self.fake.lock() = Some(backend);
    }

    /// The backend that replaces whisper.cpp, if one is set (the wake phrase uses it too).
    pub fn fake_backend(&self) -> Option<Arc<dyn SpeechBackend>> {
        self.fake.lock().clone()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn is_transcribing(&self) -> bool {
        self.transcribing.load(Ordering::Relaxed) > 0
    }

    pub fn downloading(&self) -> Option<String> {
        self.download.lock().as_ref().map(|(id, _)| id.clone())
    }

    pub fn status(&self, core: &Core) -> anyhow::Result<VoiceStatus> {
        let settings = core.settings()?;
        let models = voice::model_infos(&self.data_dir);
        let ready = models
            .iter()
            .any(|m| m.id == settings.voice.model && m.installed);
        Ok(VoiceStatus {
            models,
            languages: voice::LANGUAGES.to_vec(),
            max_recording_secs: voice::MAX_RECORDING_SECS,
            model: settings.voice.model,
            ready,
            downloading: self.downloading(),
        })
    }

    /// Downloads model `id`, reporting progress and then the outcome (`done`, `cancelled` or
    /// `error`) to `emit`. Resolves when it is over.
    pub async fn download(
        &self,
        id: &str,
        emit: impl Fn(DownloadEvent) + Send + Sync + 'static,
    ) -> Result<(), String> {
        self.download_with(id, emit, |dir, spec, cancel, progress| {
            voice::download_model(dir, spec, cancel, progress)
        })
        .await
    }

    /// [`Self::download`] with the blocking fetch given (tests).
    async fn download_with(
        &self,
        id: &str,
        emit: impl Fn(DownloadEvent) + Send + Sync + 'static,
        fetch: impl FnOnce(
                &Path,
                &'static voice::ModelSpec,
                &AtomicBool,
                &mut dyn FnMut(u64, u64),
            ) -> anyhow::Result<()>
            + Send
            + 'static,
    ) -> Result<(), String> {
        let spec = voice::require_model(id).map_err(|e| e.to_string())?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = self.download.lock();
            if slot.is_some() {
                return Err("A model is already downloading".into());
            }
            *slot = Some((id.to_string(), cancel.clone()));
        }
        let data_dir = self.data_dir.clone();
        let emit = Arc::new(emit);
        let progress = emit.clone();
        let emit_id = id.to_string();
        let taken = DownloadSlot {
            slot: self.download.clone(),
            cancel: cancel.clone(),
        };
        let result = tokio::task::spawn_blocking(move || {
            // Freed when the download ends, even if the request waiting for it went away.
            let _taken = taken;
            fetch(&data_dir, spec, &cancel, &mut |done, total| {
                progress(DownloadEvent {
                    id: emit_id.clone(),
                    done,
                    total,
                    state: "progress",
                    error: None,
                });
            })
        })
        .await;

        let outcome: Result<(), anyhow::Error> = match result {
            Ok(r) => r,
            Err(e) => Err(anyhow::anyhow!("{e}")),
        };
        let cancelled = outcome.as_ref().err().is_some_and(voice::is_cancelled);
        let (state, error) = match &outcome {
            Ok(()) => ("done", None),
            Err(_) if cancelled => ("cancelled", None),
            Err(e) => ("error", Some(format!("{e:#}"))),
        };
        emit(DownloadEvent {
            id: id.to_string(),
            done: if state == "done" { spec.size_bytes } else { 0 },
            total: spec.size_bytes,
            state,
            error,
        });
        outcome.map_err(|e| format!("{e:#}"))
    }

    pub fn cancel_download(&self) {
        if let Some((_, cancel)) = self.download.lock().as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let spec = voice::require_model(id).map_err(|e| e.to_string())?;
        if self.is_transcribing() {
            return Err("Wait for the current transcription to finish".into());
        }
        self.whisper.unload(id);
        voice::delete_model(&self.data_dir, spec).map_err(|e| format!("{e:#}"))
    }

    /// Transcribes a recording (mono at `sample_rate`) with the model and language picked in
    /// `settings`. Too short a recording is no text, not an error.
    pub async fn transcribe(
        &self,
        settings: &VoiceSettings,
        mono: Vec<f32>,
        sample_rate: u32,
    ) -> Result<Transcript, String> {
        let spec = voice::require_model(&settings.model).map_err(|e| e.to_string())?;
        if !voice::is_installed(&self.data_dir, spec) {
            return Err("The dictation model isn't downloaded yet".into());
        }
        let language = if !spec.multilingual {
            Some("en".to_string())
        } else if settings.language == "auto" {
            None
        } else {
            Some(settings.language.clone())
        };
        let backend: Arc<dyn SpeechBackend> = match self.fake.lock().clone() {
            Some(fake) => fake,
            None => self.whisper.clone(),
        };
        let data_dir = self.data_dir.clone();
        let busy = Busy::hold(&self.transcribing);
        let result = tokio::task::spawn_blocking(move || {
            // Given back when the work ends, even if the request waiting for it went away.
            let _busy = busy;
            let audio = voice::resample_to_16k(&mono, sample_rate);
            if audio.len() < MIN_SAMPLES_16K {
                return Ok(String::new());
            }
            backend.transcribe(&data_dir, spec, &audio, language.as_deref())
        })
        .await;
        let text = result.map_err(|e| e.to_string())??;
        Ok(Transcript {
            auto_send: settings.auto_send && !text.is_empty(),
            text,
        })
    }
}

/// Recordings in progress that a host collects itself (the server's, from browsers), by id.
/// Each is capped at the maximum dictation length.
#[derive(Default)]
pub struct Recordings {
    open: Mutex<HashMap<String, (Vec<f32>, Instant)>>,
}

/// At most this many recordings at once (one per browser dictating).
pub const MAX_OPEN_RECORDINGS: usize = 4;
/// A recording that got no audio for this long was abandoned (the page went away).
const ABANDONED_AFTER: Duration = Duration::from_secs(60);

impl Recordings {
    /// Starts a recording and returns its id.
    pub fn start(&self) -> Result<String, String> {
        let mut open = self.open.lock();
        open.retain(|_, (_, last)| last.elapsed() < ABANDONED_AFTER);
        if open.len() >= MAX_OPEN_RECORDINGS {
            return Err("Too many dictations at once. Try again in a moment.".into());
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        open.insert(id.clone(), (Vec::new(), Instant::now()));
        Ok(id)
    }

    /// Adds 16 kHz mono audio to recording `id`; `false` when there is no such recording.
    pub fn append(&self, id: &str, samples: &[f32]) -> bool {
        let mut open = self.open.lock();
        let Some((buf, last)) = open.get_mut(id) else {
            return false;
        };
        let cap = voice::WHISPER_SAMPLE_RATE as usize * voice::MAX_RECORDING_SECS as usize;
        let room = cap.saturating_sub(buf.len());
        buf.extend_from_slice(&samples[..samples.len().min(room)]);
        *last = Instant::now();
        true
    }

    /// Ends recording `id` and returns its audio (16 kHz mono).
    pub fn take(&self, id: &str) -> Option<Vec<f32>> {
        self.open.lock().remove(id).map(|(buf, _)| buf)
    }

    pub fn is_recording(&self) -> bool {
        // One left behind by a page that went away doesn't count (`start` drops it).
        let open = self.open.lock();
        open.values()
            .any(|(_, last)| last.elapsed() < ABANDONED_AFTER)
    }
}

/// Little-endian 16-bit PCM to samples in -1..1 (a trailing odd byte is dropped).
pub fn pcm16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_speech_markers_are_dropped() {
        assert_eq!(clean_transcript(" [BLANK_AUDIO] "), "");
        assert_eq!(clean_transcript("(silence)"), "");
        assert_eq!(clean_transcript("  hello \n world "), "hello world");
        assert_eq!(clean_transcript("Use [x] here"), "Use [x] here");
    }

    #[test]
    fn pcm_is_decoded_little_endian() {
        assert_eq!(
            pcm16_le_to_f32(&[0, 0, 0, 0x40, 0, 0x80, 7]),
            vec![0.0, 0.5, -1.0]
        );
    }

    #[test]
    fn recordings_are_capped_and_taken_once() {
        let r = Recordings::default();
        let id = r.start().unwrap();
        assert!(r.is_recording());
        assert!(r.append(&id, &[0.1; 10]));
        assert!(!r.append("nope", &[0.1; 10]));
        let cap = voice::WHISPER_SAMPLE_RATE as usize * voice::MAX_RECORDING_SECS as usize;
        assert!(r.append(&id, &vec![0.0; cap]));
        assert_eq!(r.take(&id).unwrap().len(), cap);
        assert!(r.take(&id).is_none());
        assert!(!r.is_recording());
        let ids: Vec<_> = (0..MAX_OPEN_RECORDINGS)
            .map(|_| r.start().unwrap())
            .collect();
        assert!(r.start().is_err());
        r.take(&ids[0]);
        assert!(r.start().is_ok());
    }

    #[test]
    fn a_recording_its_page_left_behind_no_longer_counts() {
        let r = Recordings::default();
        let id = r.start().unwrap();
        // (None only on a machine that has just booted.)
        let Some(old) = Instant::now().checked_sub(ABANDONED_AFTER) else {
            return;
        };
        r.open.lock().get_mut(&id).unwrap().1 = old;
        assert!(!r.is_recording());
        r.start().unwrap();
        assert!(r.is_recording());
    }

    #[test]
    fn engines_are_shared_per_folder() {
        let a = std::env::temp_dir().join(format!("kvt-voice-{}", uuid::Uuid::new_v4()));
        let b = a.join("other");
        let e1 = SpeechEngine::shared(&a);
        assert!(Arc::ptr_eq(&e1, &SpeechEngine::shared(&a)));
        assert!(!Arc::ptr_eq(&e1, &SpeechEngine::shared(&b)));
    }

    /// Waits up to five seconds for `done`.
    async fn eventually(done: impl Fn() -> bool) -> bool {
        for _ in 0..100 {
            if done() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        done()
    }

    /// A transcription that waits until it is let go.
    struct Held {
        entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl SpeechBackend for Held {
        fn transcribe(
            &self,
            _: &Path,
            _: &'static voice::ModelSpec,
            _: &[f32],
            _: Option<&str>,
        ) -> Result<String, String> {
            if let Some(tx) = self.entered.lock().take() {
                let _ = tx.send(());
            }
            let _ = self.go.lock().recv();
            Ok("late".into())
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcription_whose_request_went_away_still_ends() {
        let dir = std::env::temp_dir().join(format!("kvt-voice-{}", uuid::Uuid::new_v4()));
        let settings = VoiceSettings::default();
        let spec = voice::require_model(&settings.model).unwrap();
        let path = voice::model_path(&dir, spec);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path)
            .unwrap()
            .set_len(spec.size_bytes)
            .unwrap();
        let engine = Arc::new(SpeechEngine::new(dir.clone()));
        let (entered_tx, entered) = tokio::sync::oneshot::channel();
        let (go, go_rx) = std::sync::mpsc::channel();
        engine.set_backend(Arc::new(Held {
            entered: Mutex::new(Some(entered_tx)),
            go: Mutex::new(go_rx),
        }));

        // The server drops the request's future when the browser disconnects.
        let e = engine.clone();
        let request = tokio::spawn(async move {
            e.transcribe(&settings, vec![0.1; 16_000], voice::WHISPER_SAMPLE_RATE)
                .await
        });
        entered.await.unwrap();
        request.abort();
        let _ = request.await;
        // Still working: a new recording or a delete must wait.
        assert!(engine.is_transcribing());
        go.send(()).unwrap();
        assert!(
            eventually(|| !engine.is_transcribing()).await,
            "the engine is free again once the work ended"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_whose_request_went_away_frees_its_slot_when_it_ends() {
        let dir = std::env::temp_dir().join(format!("kvt-voice-{}", uuid::Uuid::new_v4()));
        let engine = Arc::new(SpeechEngine::new(dir.clone()));
        let id = voice::DEFAULT_MODEL.to_string();
        let (entered_tx, entered) = tokio::sync::oneshot::channel();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (e, model, seen) = (engine.clone(), id.clone(), cancelled.clone());
        let request = tokio::spawn(async move {
            e.download_with(
                &model,
                |_| {},
                move |_, _, cancel, _| {
                    let _ = entered_tx.send(());
                    let _ = go_rx.recv();
                    seen.store(cancel.load(Ordering::Relaxed), Ordering::Relaxed);
                    Err(voice::Cancelled.into())
                },
            )
            .await
        });
        entered.await.unwrap();
        request.abort();
        let _ = request.await;
        // Still downloading: it can still be cancelled, and no second download starts.
        assert_eq!(engine.downloading(), Some(id.clone()));
        engine.cancel_download();
        go.send(()).unwrap();
        assert!(
            eventually(|| engine.downloading().is_none()).await,
            "the slot is free again once the download ended"
        );
        assert!(cancelled.load(Ordering::Relaxed), "the cancel reached it");
        let again = engine.download_with(&id, |_| {}, |_, _, _, _| Ok(())).await;
        assert_eq!(again, Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Needs a model: KVISTCODE_TEST_WHISPER_MODEL=/path/ggml-tiny.en.bin and a 16 kHz
    /// mono 16-bit WAV in KVISTCODE_TEST_WAV. Run with `-- --ignored`.
    #[test]
    #[ignore]
    fn transcribes_a_wav() {
        let model = std::env::var("KVISTCODE_TEST_WHISPER_MODEL").expect("model path");
        let wav = std::fs::read(std::env::var("KVISTCODE_TEST_WAV").expect("wav path")).unwrap();
        let samples = pcm16_le_to_f32(&wav[44..]);
        let ctx =
            WhisperContext::new_with_params(&model, WhisperContextParameters::default()).unwrap();
        let text = transcribe(&ctx, &samples, Some("en")).unwrap();
        println!("TRANSCRIPT: {text}");
        assert!(!text.is_empty());
    }
}
