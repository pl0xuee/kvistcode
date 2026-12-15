//! Voice dictation, the UI-agnostic half: the registry of speech-to-text models
//! Kvistcode can download (pinned size and SHA-256), the download itself, language
//! codes, and the audio helpers that turn microphone samples into what Whisper
//! wants (16 kHz mono f32). Capture and transcription live in the desktop shell.
//!
//! Privacy: audio is only ever held in memory; nothing here writes a recording to disk.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, bail, Context};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Whisper always works on 16 kHz mono audio.
pub const WHISPER_SAMPLE_RATE: u32 = 16_000;
/// A dictation is cut off after this long.
pub const MAX_RECORDING_SECS: u32 = 5 * 60;
/// The model offered first, and used until the user picks another.
pub const DEFAULT_MODEL: &str = "base.en";

const MODEL_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// A downloadable Whisper model (ggml format, from the whisper.cpp project).
#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// Exact file size in bytes; also how "is it installed" is checked.
    pub size_bytes: u64,
    /// Lower-case hex SHA-256 of the file (Hugging Face LFS oid).
    pub sha256: &'static str,
    /// Whether it understands languages other than English.
    pub multilingual: bool,
}

impl ModelSpec {
    pub fn file_name(&self) -> String {
        format!("ggml-{}.bin", self.id)
    }

    pub fn url(&self) -> String {
        format!("{MODEL_BASE_URL}/{}", self.file_name())
    }
}

pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "tiny.en",
        label: "Tiny (English)",
        description: "Fastest, least accurate",
        size_bytes: 77_704_715,
        sha256: "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
        multilingual: false,
    },
    ModelSpec {
        id: "base.en",
        label: "Base (English)",
        description: "Good balance of speed and accuracy",
        size_bytes: 147_964_211,
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
        multilingual: false,
    },
    ModelSpec {
        id: "small.en",
        label: "Small (English)",
        description: "More accurate, slower",
        size_bytes: 487_614_201,
        sha256: "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
        multilingual: false,
    },
    ModelSpec {
        id: "small",
        label: "Small (multilingual)",
        description: "Understands about 99 languages",
        size_bytes: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        multilingual: true,
    },
];

pub fn model_spec(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("voice").join("models")
}

pub fn model_path(data_dir: &Path, spec: &ModelSpec) -> PathBuf {
    models_dir(data_dir).join(spec.file_name())
}

/// Whether the model file is present (and the right size; the checksum was
/// verified when it was downloaded).
pub fn is_installed(data_dir: &Path, spec: &ModelSpec) -> bool {
    std::fs::metadata(model_path(data_dir, spec)).is_ok_and(|m| m.len() == spec.size_bytes)
}

/// Models whose full SHA-256 was re-checked in this app run.
static VERIFIED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Re-hashes the model file once per app run (the result is cached) so a file that was
/// swapped or corrupted on disk after download is never handed to Whisper. Blocking:
/// call from a blocking thread. A mismatching file is deleted so it can be re-downloaded.
pub fn verify_once(data_dir: &Path, spec: &ModelSpec) -> anyhow::Result<()> {
    let path = model_path(data_dir, spec);
    if VERIFIED.lock().is_ok_and(|v| v.contains(&path)) {
        return Ok(());
    }
    let mut f =
        std::fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = crate::toolchain::hex_lower(&hasher.finalize());
    if actual != spec.sha256 {
        drop(f);
        let _ = std::fs::remove_file(&path);
        bail!("The dictation model failed its integrity check and was removed. Download it again");
    }
    if let Ok(mut v) = VERIFIED.lock() {
        v.push(path);
    }
    Ok(())
}

pub fn delete_model(data_dir: &Path, spec: &ModelSpec) -> anyhow::Result<()> {
    match std::fs::remove_file(model_path(data_dir, spec)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).context("deleting the model file"),
    }
}

/// Error returned by `download_model` when the caller cancelled it.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Download cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Downloads `spec` into the models dir, reporting `(bytes_done, bytes_total)` as it
/// goes. The file is checked against the pinned SHA-256 and only then moved into
/// place; a mismatch or cancel leaves nothing behind. Blocking.
pub fn download_model(
    data_dir: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> anyhow::Result<()> {
    let dir = models_dir(data_dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    remove_stale_parts(&dir);
    let dest = model_path(data_dir, spec);
    let part = dir.join(format!(
        ".{}.{}.part",
        spec.file_name(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));

    let result = fetch_verified(spec, &part, cancel, &mut progress);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&part, &dest) {
        let _ = std::fs::remove_file(&part);
        return Err(e).with_context(|| format!("moving the model into {}", dest.display()));
    }
    Ok(())
}

/// A partial download untouched for this long was left by a run that ended mid-download.
const STALE_PART: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Deletes partial downloads that quitting (or a crash) mid-download left behind: they are
/// hidden, up to a gigabyte each, and nothing else ever removes them.
fn remove_stale_parts(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with('.') && name.ends_with(".part")) {
            continue;
        }
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= STALE_PART);
        if stale {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A download that receives nothing for this long has stalled and is given up.
const STALL: std::time::Duration = std::time::Duration::from_secs(60);

/// The HTTP client for model downloads. There is no limit on the whole download (a large
/// model on a slow line takes many minutes, and the user can cancel it): only a single
/// read that waits `stall` without any data ends it.
fn download_agent(stall: std::time::Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .tls_config(crate::toolchain::platform_tls())
            .timeout_connect(Some(std::time::Duration::from_secs(20)))
            .timeout_recv_response(Some(stall))
            .timeout_per_read(Some(stall))
            .user_agent(concat!("Kvistcode/", env!("CARGO_PKG_VERSION")))
            .build(),
    )
}

fn fetch_verified(
    spec: &ModelSpec,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<()> {
    fetch_from(
        &download_agent(STALL),
        &spec.url(),
        spec,
        part,
        cancel,
        progress,
    )
}

fn fetch_from(
    agent: &ureq::Agent,
    url: &str,
    spec: &ModelSpec,
    part: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<()> {
    let resp = agent
        .get(url)
        .call()
        .with_context(|| format!("downloading {}", spec.file_name()))?;
    let mut reader = resp.into_body().into_reader();
    let mut out =
        std::fs::File::create(part).with_context(|| format!("creating {}", part.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut last_report = std::time::Instant::now();
    progress(0, spec.size_bytes);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let n = reader.read(&mut buf).context("download interrupted")?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).context("writing the model file")?;
        done += n as u64;
        if done > spec.size_bytes {
            bail!(
                "{} is larger than expected; download aborted",
                spec.file_name()
            );
        }
        if last_report.elapsed() >= std::time::Duration::from_millis(150) {
            progress(done, spec.size_bytes);
            last_report = std::time::Instant::now();
        }
    }
    out.flush()?;
    drop(out);
    progress(done, spec.size_bytes);

    let actual = crate::toolchain::hex_lower(&hasher.finalize());
    if done != spec.size_bytes || actual != spec.sha256 {
        tracing::warn!(
            "speech model {} failed its checksum (expected {}, got {actual}, {done} of {} bytes)",
            spec.file_name(),
            spec.sha256,
            spec.size_bytes
        );
        bail!("The speech model didn't download correctly, so it was thrown away. Try again.");
    }
    Ok(())
}

/// Whether an error from `download_model` is a user cancel.
pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

// ---------- languages ----------

/// Languages offered for multilingual models (Whisper codes), besides "auto".
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ar", "Arabic"),
    ("zh", "Chinese"),
    ("nl", "Dutch"),
    ("fr", "French"),
    ("de", "German"),
    ("hi", "Hindi"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
];

/// Checks the dictation settings together: a known model, a known language, and a
/// non-English language only with a multilingual model.
pub fn validate_voice(model: &str, language: &str) -> Result<(), String> {
    let spec = model_spec(model)
        .ok_or_else(|| format!("Unknown dictation model \u{201c}{model}\u{201d}"))?;
    if language != "auto" && !LANGUAGES.iter().any(|(code, _)| *code == language) {
        return Err(format!(
            "Unknown dictation language \u{201c}{language}\u{201d}"
        ));
    }
    if !spec.multilingual && language != "auto" && language != "en" {
        return Err(format!(
            "The {} model only understands English; pick a multilingual model for other languages",
            spec.label
        ));
    }
    Ok(())
}

// ---------- audio helpers ----------

/// Averages interleaved frames of `channels` channels down to mono.
pub fn downmix(samples: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return samples.to_vec();
    }
    samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Converts mono audio at `from_rate` Hz to 16 kHz. Downsampling averages the input
/// span each output sample covers (a crude low-pass, plenty for speech); upsampling
/// interpolates linearly.
pub fn resample_to_16k(mono: &[f32], from_rate: u32) -> Vec<f32> {
    if from_rate == 0 || mono.is_empty() {
        return Vec::new();
    }
    if from_rate == WHISPER_SAMPLE_RATE {
        return mono.to_vec();
    }
    let ratio = from_rate as f64 / WHISPER_SAMPLE_RATE as f64;
    let out_len = (mono.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let start = i as f64 * ratio;
        if ratio > 1.0 {
            let end = (start + ratio).min(mono.len() as f64);
            let (a, b) = (start.floor() as usize, end.ceil() as usize);
            let mut sum = 0.0f64;
            let mut weight = 0.0f64;
            for (j, s) in mono[a..b.min(mono.len())].iter().enumerate() {
                let idx = (a + j) as f64;
                let w = (idx + 1.0).min(end) - idx.max(start);
                if w > 0.0 {
                    sum += *s as f64 * w;
                    weight += w;
                }
            }
            out.push(if weight > 0.0 {
                (sum / weight) as f32
            } else {
                0.0
            });
        } else {
            let a = start.floor() as usize;
            let frac = (start - a as f64) as f32;
            let s0 = mono[a];
            let s1 = *mono.get(a + 1).unwrap_or(&s0);
            out.push(s0 + (s1 - s0) * frac);
        }
    }
    out
}

/// Loudness of a block of samples for the level meter, 0.0..=1.0 (RMS, boosted and
/// clamped so ordinary speech moves the meter).
pub fn meter_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    (rms * 6.0).clamp(0.0, 1.0)
}

/// What the frontend needs to know about a model.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub size_bytes: u64,
    pub multilingual: bool,
    pub installed: bool,
    pub is_default: bool,
}

pub fn model_infos(data_dir: &Path) -> Vec<ModelInfo> {
    MODELS
        .iter()
        .map(|m| ModelInfo {
            id: m.id,
            label: m.label,
            description: m.description,
            size_bytes: m.size_bytes,
            multilingual: m.multilingual,
            installed: is_installed(data_dir, m),
            is_default: m.id == DEFAULT_MODEL,
        })
        .collect()
}

/// Looks up a model or explains which ones exist.
pub fn require_model(id: &str) -> anyhow::Result<&'static ModelSpec> {
    model_spec(id).ok_or_else(|| anyhow!("Unknown dictation model \u{201c}{id}\u{201d}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_well_formed() {
        assert!(model_spec(DEFAULT_MODEL).is_some());
        for m in MODELS {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(m
                .sha256
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
            assert_eq!(
                m.url(),
                format!(
                    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{}.bin",
                    m.id
                )
            );
            // Multilingual models are the ones without ".en".
            assert_eq!(m.multilingual, !m.id.ends_with(".en"), "{}", m.id);
            assert!(m.size_bytes > 50_000_000 && m.size_bytes < 1_000_000_000);
        }
        let mut ids: Vec<_> = MODELS.iter().map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), MODELS.len());
    }

    #[test]
    fn installed_requires_the_exact_size() {
        let dir = crate::testutil::scratch("voice");
        let spec = model_spec("tiny.en").unwrap();
        assert!(!is_installed(&dir, spec));
        std::fs::create_dir_all(models_dir(&dir)).unwrap();
        std::fs::write(model_path(&dir, spec), b"truncated").unwrap();
        assert!(!is_installed(&dir, spec));
        delete_model(&dir, spec).unwrap();
        delete_model(&dir, spec).unwrap(); // already gone is fine
        assert!(!model_path(&dir, spec).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_downloads_left_by_an_earlier_run_are_removed() {
        let dir = crate::testutil::scratch("voice-parts");
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join(".ggml-small.bin.0123abcd.part");
        let fresh = dir.join(".ggml-small.bin.89abcdef.part");
        let model = dir.join("ggml-base.en.bin");
        for p in [&old, &fresh, &model] {
            std::fs::write(p, b"x").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for p in [&old, &model] {
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        remove_stale_parts(&dir);
        assert!(!old.exists(), "a quit mid-download left it");
        assert!(fresh.exists(), "may still be downloading");
        assert!(model.exists(), "only partial downloads go");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_settings_validation() {
        assert!(validate_voice("base.en", "auto").is_ok());
        assert!(validate_voice("base.en", "en").is_ok());
        assert!(validate_voice("base.en", "fr").is_err());
        assert!(validate_voice("small", "fr").is_ok());
        assert!(validate_voice("small", "xx").is_err());
        assert!(validate_voice("nope", "auto").is_err());
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[0.5, -0.5, 1.0, 0.0], 2), vec![0.0, 0.5]);
        assert_eq!(downmix(&[0.1, 0.2], 1), vec![0.1, 0.2]);
        // A trailing partial frame is dropped.
        assert_eq!(downmix(&[1.0, 1.0, 1.0], 2), vec![1.0]);
    }

    #[test]
    fn resample_lengths_and_values() {
        assert_eq!(resample_to_16k(&[0.1, 0.2], 16_000), vec![0.1, 0.2]);
        assert!(resample_to_16k(&[], 48_000).is_empty());
        // 48 kHz -> 16 kHz: a third as many samples; a constant stays constant.
        let out = resample_to_16k(&vec![0.25; 4_800], 48_000);
        assert_eq!(out.len(), 1_600);
        assert!(out.iter().all(|s| (s - 0.25).abs() < 1e-6));
        // 44.1 kHz isn't an integer ratio; length follows the ratio.
        let out = resample_to_16k(&vec![0.0; 44_100], 44_100);
        assert_eq!(out.len(), 16_000);
        // 8 kHz -> 16 kHz interpolates between neighbours.
        let out = resample_to_16k(&[0.0, 1.0, 0.0], 8_000);
        assert_eq!(out.len(), 6);
        assert!((out[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn resample_keeps_a_low_tone() {
        // A 440 Hz tone at 48 kHz survives downsampling with most of its energy.
        let src: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let out = resample_to_16k(&src, 48_000);
        assert_eq!(out.len(), 16_000);
        let rms = (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt();
        assert!(rms > 0.6, "rms {rms}");
    }

    #[test]
    fn meter_is_clamped() {
        assert_eq!(meter_level(&[]), 0.0);
        assert_eq!(meter_level(&[0.0; 10]), 0.0);
        assert_eq!(meter_level(&[1.0; 10]), 1.0);
        let quiet = meter_level(&[0.05; 10]);
        assert!(quiet > 0.0 && quiet < 1.0);
    }

    fn test_spec(body: &[u8]) -> ModelSpec {
        ModelSpec {
            id: "test",
            label: "Test",
            description: "",
            size_bytes: body.len() as u64,
            sha256: Box::leak(crate::toolchain::hex_lower(&Sha256::digest(body)).into_boxed_str()),
            multilingual: false,
        }
    }

    /// Answers one request on a local port with `body`, `piece` bytes at a time and `gap`
    /// apart. With `stall_at`, it stops sending after that many bytes until `done` is dropped.
    fn serve_slowly(
        body: Vec<u8>,
        piece: usize,
        gap: std::time::Duration,
        stall_at: Option<usize>,
    ) -> (
        String,
        std::sync::mpsc::Sender<()>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/ggml-test.bin", listener.local_addr().unwrap());
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && matches!(conn.read(&mut byte), Ok(1)) {
                head.push(byte[0]);
            }
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let mut sent = 0;
            for chunk in body.chunks(piece) {
                if stall_at.is_some_and(|at| sent >= at) {
                    let _ = wait.recv_timeout(std::time::Duration::from_secs(60));
                    return;
                }
                if conn.write_all(chunk).and_then(|()| conn.flush()).is_err() {
                    return;
                }
                sent += chunk.len();
                std::thread::sleep(gap);
            }
        });
        (url, done, server)
    }

    #[test]
    fn a_slow_download_keeps_going_while_data_arrives() {
        let body: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let spec = test_spec(&body);
        // 16 pieces 250 ms apart take about 4 s, twice the 2 s a single read may wait.
        let (url, _done, server) = serve_slowly(
            body.clone(),
            4 * 1024,
            std::time::Duration::from_millis(250),
            None,
        );
        let dir = crate::testutil::scratch("voice-slow");
        let part = dir.join(".ggml-test.bin.part");
        let mut last = (0, 0);
        fetch_from(
            &download_agent(std::time::Duration::from_secs(2)),
            &url,
            &spec,
            &part,
            &AtomicBool::new(false),
            &mut |done, total| last = (done, total),
        )
        .expect("a slow but steady download finishes");
        assert_eq!(std::fs::read(&part).unwrap(), body);
        assert_eq!(last, (body.len() as u64, body.len() as u64));
        server.join().unwrap();
    }

    #[test]
    fn a_download_that_stops_sending_gives_up() {
        let body: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let spec = test_spec(&body);
        let (url, done, server) =
            serve_slowly(body, 4 * 1024, std::time::Duration::ZERO, Some(16 * 1024));
        let dir = crate::testutil::scratch("voice-stall");
        let part = dir.join(".ggml-test.bin.part");
        let started = std::time::Instant::now();
        let err = fetch_from(
            &download_agent(std::time::Duration::from_millis(500)),
            &url,
            &spec,
            &part,
            &AtomicBool::new(false),
            &mut |_, _| {},
        )
        .expect_err("a stalled download fails");
        assert!(
            format!("{err:#}").contains("download interrupted"),
            "{err:#}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "the stall limit, not the server, ended it"
        );
        drop(done);
        server.join().unwrap();
    }
}
