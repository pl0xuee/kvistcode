//! The voice assistant's audio on this computer: cpal capture and rodio playback behind the
//! shared [`AudioDevices`] trait.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, StreamTrait};
use kvistcode_remote::voice::assistant::audio::{MicEncoder, SpeakerBuffer};
use kvistcode_remote::voice::assistant::protocol::SAMPLE_RATE;
use kvistcode_remote::voice::assistant::{AudioDevices, AudioIo};
use rodio::{ChannelCount, Player, SampleRate, Source};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tracing::warn;

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The real microphone and speakers.
pub struct SystemAudio {
    pub input_device: Option<String>,
}

impl AudioDevices for SystemAudio {
    fn open(&mut self) -> Result<AudioIo, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let guard = StopOnDrop(stop.clone());
        let (tx, rx) = unbounded_channel();
        start_mic(self.input_device.clone(), tx, stop.clone())?;
        let speaker = SpeakerBuffer::new();
        start_speaker(speaker.clone(), stop)?;
        Ok(AudioIo {
            mic: rx,
            speaker,
            _guard: Box::new(guard),
        })
    }
}

fn start_mic(
    device_name: Option<String>,
    tx: UnboundedSender<Vec<i16>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("kvistcode-va-mic".into())
        .spawn(move || {
            // The stream is created and dropped on this thread (it isn't Send everywhere).
            let setup = (|| {
                let device = crate::dictation::pick_device(device_name.as_deref())?;
                let config = device.default_input_config().map_err(|e| {
                    crate::dictation::mic_error("Couldn't read the microphone's settings", e)
                })?;
                let (rate, channels) = (config.sample_rate(), config.channels() as usize);
                let enc = MicEncoder::new(channels, rate, tx);
                let stop_on_err = stop.clone();
                let on_err = move |e: cpal::Error| {
                    if matches!(
                        e.kind(),
                        cpal::ErrorKind::Xrun
                            | cpal::ErrorKind::RealtimeDenied
                            | cpal::ErrorKind::DeviceChanged
                    ) {
                        return;
                    }
                    warn!("voice assistant microphone error: {e}");
                    stop_on_err.store(true, Ordering::SeqCst);
                };
                let cfg: cpal::StreamConfig = config.into();
                let stream = match config.sample_format() {
                    cpal::SampleFormat::F32 => build::<f32>(&device, cfg, enc, on_err),
                    cpal::SampleFormat::I16 => build::<i16>(&device, cfg, enc, on_err),
                    cpal::SampleFormat::U16 => build::<u16>(&device, cfg, enc, on_err),
                    cpal::SampleFormat::I32 => build::<i32>(&device, cfg, enc, on_err),
                    other => Err(format!("Unsupported microphone sample format: {other:?}")),
                }?;
                stream
                    .play()
                    .map_err(|e| crate::dictation::mic_error("Couldn't start the microphone", e))?;
                Ok::<_, String>(stream)
            })();
            match setup {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    while !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        })
        .map_err(|e| format!("Couldn't start audio capture: {e}"))?;
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "The microphone didn't respond.".to_string())?
}

fn build<T>(
    device: &cpal::Device,
    cfg: cpal::StreamConfig,
    mut enc: MicEncoder,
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
                enc.push(&f);
            },
            on_err,
            None,
        )
        .map_err(|e| crate::dictation::mic_error("Couldn't open the microphone", e))
}

/// Endless mono source fed from the [`SpeakerBuffer`]; ends when `stop` is set.
struct RingSource {
    buf: Arc<SpeakerBuffer>,
    chunk: Vec<f32>,
    pos: usize,
    stop: Arc<AtomicBool>,
}

impl Iterator for RingSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.pos >= self.chunk.len() {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            self.buf.pull(&mut self.chunk);
            self.pos = 0;
        }
        let s = self.chunk[self.pos];
        self.pos += 1;
        Some(s)
    }
}

impl Source for RingSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(1).expect("1 is non-zero")
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(SAMPLE_RATE).expect("rate is non-zero")
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn start_speaker(buf: Arc<SpeakerBuffer>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("kvistcode-va-speaker".into())
        .spawn(move || {
            // The output stream lives on this thread for the whole session.
            let output = match crate::sound::Output::open() {
                Ok(o) => o,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("No audio output available: {e}")));
                    return;
                }
            };
            let player = Player::connect_new(output.stream.mixer());
            player.append(RingSource {
                buf,
                chunk: vec![0.0; 480],
                pos: 480,
                stop: stop.clone(),
            });
            let _ = ready_tx.send(Ok(()));
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(60));
            }
            player.stop();
        })
        .map_err(|e| format!("Couldn't start audio playback: {e}"))?;
    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "The audio output didn't respond.".to_string())?
}
