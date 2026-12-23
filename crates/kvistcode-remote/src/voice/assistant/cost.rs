//! Cost estimate and the monthly usage ledger.
//!
//! The estimate is computed from the token counts OpenAI reports in `response.done`; for
//! GPT-Live, from the session's minutes plus the tokens of the backend that runs the tools.
//! Prices are per 1M tokens, per model, as published in 2026-12 and WILL drift; the UI
//! labels the figure an estimate and the real bill is on the user's OpenAI account.
//! Update [`Prices::for_model`] when the price list changes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::live_protocol::{is_live_model, BackendUsage};
use super::protocol::TokenUsage;

/// The default model: about a third of the cost of [`BEST_MODEL`].
pub const DEFAULT_MODEL: &str = "gpt-realtime-2.1-mini";
/// OpenAI's strongest voice model.
pub const BEST_MODEL: &str = "gpt-realtime-2.1";

/// What a model charges per 1M tokens (and GPT-Live per minute).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prices {
    pub audio_in: f64,
    pub audio_out: f64,
    pub text_in: f64,
    pub text_out: f64,
    pub cached_audio_in: f64,
    pub cached_text_in: f64,
    /// GPT-Live's voice, which includes the transcripts. Zero for the Realtime models.
    pub per_min: f64,
}

impl Prices {
    /// GPT-Live, whose tokens are the backend model's (`live_protocol::BACKEND_MODEL`); the mini models; the 2025 `gpt-realtime` (deprecated); anything else, including
    /// a model id typed in Settings, at `gpt-realtime-2.1`'s prices, the highest.
    pub fn for_model(model: &str) -> Prices {
        if is_live_model(model) {
            Prices {
                audio_in: 0.0,
                audio_out: 0.0,
                text_in: 0.10,
                text_out: 0.50,
                cached_audio_in: 0.0,
                cached_text_in: 0.01,
                per_min: 0.05,
            }
        } else if model.contains("mini") {
            Prices {
                audio_in: 10.0,
                audio_out: 20.0,
                text_in: 0.60,
                text_out: 2.40,
                cached_audio_in: 0.30,
                cached_text_in: 0.06,
                per_min: 0.0,
            }
        } else if model == "gpt-realtime" || model.starts_with("gpt-realtime-20") {
            Prices {
                text_out: 16.0,
                ..Prices::for_model(BEST_MODEL)
            }
        } else {
            Prices {
                audio_in: 32.0,
                audio_out: 64.0,
                text_in: 4.0,
                text_out: 24.0,
                cached_audio_in: 0.40,
                cached_text_in: 0.40,
                per_min: 0.0,
            }
        }
    }
}

impl Default for Prices {
    fn default() -> Self {
        Prices::for_model(DEFAULT_MODEL)
    }
}

/// The session also transcribes the user's speech with `gpt-4o-mini-transcribe`
/// (`protocol::session_update`), which is billed per audio minute, outside the
/// `response.done` token counts. Published at about $0.003/min (2026-10; will drift).
/// The estimate charges it for the whole session length, an upper bound on the mic time.
pub const TRANSCRIBE_PER_MIN: f64 = 0.003;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Usage {
    pub audio_in: u64,
    pub text_in: u64,
    pub cached_audio_in: u64,
    pub cached_text_in: u64,
    pub audio_out: u64,
    pub text_out: u64,
    /// Seconds connected to GPT-Live, over all of the session's connections.
    pub live_secs: f64,
    /// The session's model's prices.
    pub prices: Prices,
}

impl Usage {
    pub fn for_model(model: &str) -> Usage {
        Usage {
            prices: Prices::for_model(model),
            ..Usage::default()
        }
    }

    pub fn add(&mut self, u: &TokenUsage) {
        let i = &u.input_token_details;
        // Cached tokens are included in the audio/text counts; they are billed at the
        // cached rate instead.
        let cached =
            if i.cached_tokens_details.audio_tokens + i.cached_tokens_details.text_tokens > 0 {
                i.cached_tokens_details.audio_tokens + i.cached_tokens_details.text_tokens
            } else {
                i.cached_tokens
            };
        let cached_audio = i.cached_tokens_details.audio_tokens.min(i.audio_tokens);
        let cached_text = cached.saturating_sub(cached_audio).min(i.text_tokens);
        self.audio_in += i.audio_tokens - cached_audio;
        self.text_in += i.text_tokens - cached_text;
        self.cached_audio_in += cached_audio;
        self.cached_text_in += cached_text;
        self.audio_out += u.output_token_details.audio_tokens;
        self.text_out += u.output_token_details.text_tokens;
    }

    /// What GPT-Live's backend used.
    pub fn add_backend(&mut self, u: &BackendUsage) {
        let cached = u.cached.min(u.input);
        self.text_in += u.input - cached;
        self.cached_text_in += cached;
        self.text_out += u.output;
    }

    pub fn cost_usd(&self) -> f64 {
        let (m, p) = (1_000_000.0, &self.prices);
        self.audio_in as f64 / m * p.audio_in
            + self.text_in as f64 / m * p.text_in
            + self.cached_audio_in as f64 / m * p.cached_audio_in
            + self.cached_text_in as f64 / m * p.cached_text_in
            + self.audio_out as f64 / m * p.audio_out
            + self.text_out as f64 / m * p.text_out
            + self.live_secs / 60.0 * p.per_min
    }
}

/// Estimated cost of a session that has run `elapsed_secs`: the reported token usage
/// plus the input-transcription model ([`TRANSCRIBE_PER_MIN`]), which GPT-Live's price
/// includes.
pub fn session_cost(usage: &Usage, elapsed_secs: u64) -> f64 {
    let transcribed = if usage.prices.per_min > 0.0 {
        0.0
    } else {
        elapsed_secs as f64 / 60.0 * TRANSCRIBE_PER_MIN
    };
    usage.cost_usd() + transcribed
}

/// Usage for one calendar month.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MonthUsage {
    /// "YYYY-MM"
    pub month: String,
    pub seconds: u64,
    pub cost_usd: f64,
    pub sessions: u32,
    /// "YYYY-MM-DD": the day `day_cost_usd` belongs to.
    pub day: String,
    pub day_cost_usd: f64,
}

fn ledger_path(data_dir: &Path) -> PathBuf {
    data_dir.join("voice-assistant-usage.json")
}

pub fn current_month() -> String {
    chrono::Local::now().format("%Y-%m").to_string()
}

fn current_day() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// What voice has cost today, about (US dollars).
pub fn cost_today(data_dir: &Path) -> f64 {
    let u = read_month(data_dir, &current_month());
    if u.day == current_day() {
        u.day_cost_usd
    } else {
        0.0
    }
}

pub fn read_month(data_dir: &Path, month: &str) -> MonthUsage {
    let stored: Option<MonthUsage> = std::fs::read_to_string(ledger_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    match stored {
        Some(u) if u.month == month => u,
        _ => MonthUsage {
            month: month.to_string(),
            ..Default::default()
        },
    }
}

/// Adds one finished session to the month's totals.
#[cfg(test)]
pub fn record_session(
    data_dir: &Path,
    month: &str,
    seconds: u64,
    cost_usd: f64,
) -> std::io::Result<MonthUsage> {
    add_usage(data_dir, month, seconds, cost_usd, true)
}

fn add_usage(
    data_dir: &Path,
    month: &str,
    seconds: u64,
    cost_usd: f64,
    new_session: bool,
) -> std::io::Result<MonthUsage> {
    let mut u = read_month(data_dir, month);
    u.seconds += seconds;
    u.cost_usd += cost_usd;
    u.sessions += u32::from(new_session);
    let today = current_day();
    if u.day != today {
        u.day = today;
        u.day_cost_usd = 0.0;
    }
    u.day_cost_usd += cost_usd;
    let tmp = ledger_path(data_dir).with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(&u)?)?;
    std::fs::rename(&tmp, ledger_path(data_dir))?;
    Ok(u)
}

/// Writes one session's usage to the ledger incrementally: every checkpoint adds only
/// what is new since the last, so a crash loses at most the time since the last
/// `response.done`, and the session is counted once.
pub struct SessionLedger {
    data_dir: PathBuf,
    seconds: u64,
    cost_usd: f64,
    /// The month this session was last counted in: it can run on into the next.
    counted: String,
}

impl SessionLedger {
    pub fn new(data_dir: &Path) -> Self {
        SessionLedger {
            data_dir: data_dir.to_path_buf(),
            seconds: 0,
            cost_usd: 0.0,
            counted: String::new(),
        }
    }

    /// `seconds` and `cost_usd` are the session totals so far.
    pub fn checkpoint(&mut self, seconds: u64, cost_usd: f64) -> std::io::Result<()> {
        self.checkpoint_in(&current_month(), seconds, cost_usd)
    }

    fn checkpoint_in(&mut self, month: &str, seconds: u64, cost_usd: f64) -> std::io::Result<()> {
        let (ds, dc) = (
            seconds.saturating_sub(self.seconds),
            (cost_usd - self.cost_usd).max(0.0),
        );
        if !self.counted.is_empty() && ds == 0 && dc == 0.0 {
            return Ok(());
        }
        add_usage(&self.data_dir, month, ds, dc, self.counted != month)?;
        self.counted = month.to_string();
        self.seconds = self.seconds.max(seconds);
        self.cost_usd = self.cost_usd.max(cost_usd);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::assistant::protocol::{CachedDetails, InputDetails, OutputDetails};

    #[test]
    fn estimates_cost() {
        let mut u = Usage::for_model("gpt-realtime");
        u.add(&TokenUsage {
            input_token_details: InputDetails {
                audio_tokens: 1_000_000,
                text_tokens: 500_000,
                cached_tokens: 100_000,
                cached_tokens_details: CachedDetails {
                    audio_tokens: 0,
                    text_tokens: 100_000,
                },
            },
            output_token_details: OutputDetails {
                audio_tokens: 250_000,
                text_tokens: 0,
            },
        });
        // 1M audio in = 32, 400k text in = 1.6, 100k cached = 0.04, 250k audio out = 16.
        assert!((u.cost_usd() - 49.64).abs() < 1e-9, "{}", u.cost_usd());
    }

    #[test]
    fn cached_without_breakdown_counts_as_text() {
        let mut u = Usage::default();
        u.add(&TokenUsage {
            input_token_details: InputDetails {
                audio_tokens: 10,
                text_tokens: 100,
                cached_tokens: 40,
                cached_tokens_details: CachedDetails::default(),
            },
            output_token_details: OutputDetails::default(),
        });
        assert_eq!(
            (u.audio_in, u.text_in, u.cached_audio_in, u.cached_text_in),
            (10, 60, 0, 40)
        );
    }

    #[test]
    fn each_model_is_priced_as_published() {
        let usage = |model: &str| {
            let mut u = Usage::for_model(model);
            u.add(&TokenUsage {
                input_token_details: InputDetails {
                    audio_tokens: 1_000_000,
                    text_tokens: 1_000_000,
                    cached_tokens: 0,
                    cached_tokens_details: CachedDetails {
                        audio_tokens: 500_000,
                        text_tokens: 500_000,
                    },
                },
                output_token_details: OutputDetails {
                    audio_tokens: 1_000_000,
                    text_tokens: 1_000_000,
                },
            });
            u.cost_usd()
        };
        // Half of each input cached: 16 + 0.2 + 2 + 0.2 + 64 + 24.
        assert!((usage(BEST_MODEL) - 106.4).abs() < 1e-9);
        // 5 + 0.15 + 0.3 + 0.03 + 20 + 2.4.
        assert!((usage(DEFAULT_MODEL) - 27.88).abs() < 1e-9);
        // The deprecated model's text output was cheaper.
        assert!((usage("gpt-realtime") - 98.4).abs() < 1e-9);
        // A typed-in model id is never estimated below the best model's prices.
        assert!((usage("my-realtime-preview") - 106.4).abs() < 1e-9);
    }

    #[test]
    fn session_cost_includes_transcription() {
        let u = Usage::default();
        assert!((session_cost(&u, 600) - 0.03).abs() < 1e-9);
    }

    #[test]
    fn gpt_live_is_priced_by_the_minute_plus_its_backend() {
        let mut u = Usage::for_model("gpt-live-1.2");
        u.live_secs = 600.0;
        u.add_backend(&BackendUsage {
            input: 1_000_000,
            cached: 500_000,
            output: 100_000,
        });
        // 10 min = 0.50, 500k in = 0.05, 500k cached = 0.005, 100k out = 0.05; the
        // transcripts cost nothing extra.
        assert!((session_cost(&u, 600) - 0.605).abs() < 1e-9);
    }

    #[test]
    fn checkpoints_add_only_the_delta_and_count_the_session_once() {
        let dir = std::env::temp_dir().join(format!("kvistcode-va-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut l = SessionLedger::new(&dir);
        l.checkpoint(30, 0.10).unwrap();
        l.checkpoint(30, 0.10).unwrap();
        l.checkpoint(90, 0.40).unwrap();
        let u = read_month(&dir, &current_month());
        assert_eq!((u.seconds, u.sessions), (90, 1));
        assert!((u.cost_usd - 0.40).abs() < 1e-9);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_session_that_runs_into_the_next_month_counts_there() {
        let dir = std::env::temp_dir().join(format!("kvistcode-va-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut l = SessionLedger::new(&dir);
        l.checkpoint_in("2001-01", 60, 1.0).unwrap();
        l.checkpoint(90, 1.5).unwrap();
        let u = read_month(&dir, &current_month());
        assert_eq!((u.seconds, u.sessions), (30, 1));
        assert!(
            (cost_today(&dir) - 0.5).abs() < 1e-9 || u.day_cost_usd >= 0.5,
            "the daily limit sees it"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn todays_cost_starts_over_each_day() {
        let dir = std::env::temp_dir().join(format!("kvistcode-va-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(cost_today(&dir), 0.0);
        // Written by a version that didn't keep the day.
        let month = current_month();
        let old = format!(r#"{{"month":"{month}","seconds":60,"costUsd":4.0,"sessions":2}}"#);
        std::fs::write(ledger_path(&dir), old).unwrap();
        assert_eq!(cost_today(&dir), 0.0);
        record_session(&dir, &month, 60, 0.5).unwrap();
        record_session(&dir, &month, 60, 0.25).unwrap();
        assert!((cost_today(&dir) - 0.75).abs() < 1e-9);
        assert!((read_month(&dir, &month).cost_usd - 4.75).abs() < 1e-9);
        let mut u = read_month(&dir, &month);
        u.day = "2000-01-01".into();
        std::fs::write(ledger_path(&dir), serde_json::to_vec(&u).unwrap()).unwrap();
        assert_eq!(cost_today(&dir), 0.0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ledger_accumulates_and_rolls_over() {
        let dir = std::env::temp_dir().join(format!("kvistcode-va-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        record_session(&dir, "2026-10", 60, 0.5).unwrap();
        let u = record_session(&dir, "2026-10", 30, 0.25).unwrap();
        assert_eq!((u.seconds, u.sessions), (90, 2));
        assert!((u.cost_usd - 0.75).abs() < 1e-9);
        assert_eq!(read_month(&dir, "2026-11").seconds, 0);
        std::fs::remove_dir_all(&dir).ok();
    }
}
