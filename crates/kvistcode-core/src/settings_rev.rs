//! Settings revisions: every write bumps a number (per process, not saved), and the last
//! few copies are kept so a whole copy edited in the window from an older revision can be
//! merged with what changed since, instead of overwriting it.
//!
//! A process counts on from the time it started (milliseconds), so a browser tab left open
//! across a restart of kvistcode-server sees the new run's revisions as newer than the ones
//! it has, and a copy it edited before the restart can be told apart from this run's.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::model::Settings;

/// How many earlier copies are kept for merging.
const KEPT: usize = 16;

pub(crate) struct History {
    revision: u64,
    /// This run's first revision: a base below it (or above `revision`) is from another run.
    first: u64,
    recent: VecDeque<(u64, Value)>,
}

impl History {
    pub(crate) fn new(settings: &Settings) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        Self::starting_at(settings, now)
    }

    fn starting_at(settings: &Settings, start: u64) -> Self {
        let mut h = History {
            revision: start,
            first: start + 1,
            recent: VecDeque::with_capacity(KEPT),
        };
        h.record(settings);
        h
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Notes a write; returns its revision.
    pub(crate) fn record(&mut self, settings: &Settings) -> u64 {
        self.revision += 1;
        if self.recent.len() == KEPT {
            self.recent.pop_front();
        }
        self.recent.push_back((
            self.revision,
            serde_json::to_value(settings).unwrap_or_default(),
        ));
        self.revision
    }

    /// The settings as they were at `revision`, if still kept.
    pub(crate) fn settings_at(&self, revision: u64) -> Option<Settings> {
        serde_json::from_value(self.at(revision)?.clone()).ok()
    }

    fn at(&self, revision: u64) -> Option<&Value> {
        self.recent
            .iter()
            .find(|(r, _)| *r == revision)
            .map(|(_, v)| v)
    }

    /// `edited` (a whole copy changed from the one at `base`) applied on top of `current`:
    /// what `edited` changed since `base` wins, everything else stays as `current` has it.
    /// With no base, or one too old to still be kept, `current` stands in for it, so every
    /// value `edited` holds wins (the plain overwrite of before revisions). Objects are
    /// merged key by key; lists and other values are taken whole. A base from another run
    /// (a tab left open while the server restarted) is refused: that copy may lack changes
    /// made since, and saving it would undo them.
    pub(crate) fn merge(
        &self,
        current: &Settings,
        edited: &Settings,
        base: Option<u64>,
    ) -> anyhow::Result<Settings> {
        if let Some(b) = base.filter(|b| *b != 0) {
            if b < self.first || b > self.revision {
                anyhow::bail!(
                    "The settings changed since this copy was loaded (the server restarted). Reload and try again."
                );
            }
        }
        if base == Some(self.revision) {
            return Ok(edited.clone());
        }
        let theirs = serde_json::to_value(current)?;
        let mine = serde_json::to_value(edited)?;
        let base = base.and_then(|b| self.at(b)).unwrap_or(&theirs);
        match serde_json::from_value(merge_value(base, &mine, &theirs, true)) {
            Ok(merged) => Ok(merged),
            // Two sides changing one nested value can make a mix that isn't valid (a
            // tagged choice with the other choice's fields): take such values whole.
            Err(_) => Ok(serde_json::from_value(merge_value(
                base, &mine, &theirs, false,
            ))?),
        }
    }
}

/// Three-way merge of JSON values. `deep`: objects below the top level are merged key by
/// key too (the top level always is).
pub(crate) fn merge_value(base: &Value, mine: &Value, theirs: &Value, deep: bool) -> Value {
    merge_at(Some(base), Some(mine), Some(theirs), true, deep).unwrap_or(Value::Null)
}

fn merge_at(
    base: Option<&Value>,
    mine: Option<&Value>,
    theirs: Option<&Value>,
    top: bool,
    deep: bool,
) -> Option<Value> {
    if mine == base {
        return theirs.cloned();
    }
    if mine == theirs {
        return mine.cloned();
    }
    match (base, mine, theirs) {
        (Some(Value::Object(b)), Some(Value::Object(m)), Some(Value::Object(t))) if top || deep => {
            let mut out = Map::new();
            let keys = m.keys().chain(t.keys()).chain(b.keys());
            for key in keys {
                if out.contains_key(key) {
                    continue;
                }
                if let Some(v) = merge_at(b.get(key), m.get(key), t.get(key), false, deep) {
                    out.insert(key.clone(), v);
                }
            }
            Some(Value::Object(out))
        }
        _ => mine.cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ResponseStyle;
    use serde_json::json;

    #[test]
    fn values_merge_by_key() {
        let base = json!({"a": 1, "b": {"x": 1, "y": 1}, "c": [1]});
        let mine = json!({"a": 2, "b": {"x": 1, "y": 2}, "c": [1]});
        let theirs = json!({"a": 1, "b": {"x": 3, "y": 1}, "c": [1, 2], "d": true});
        assert_eq!(
            merge_value(&base, &mine, &theirs, true),
            json!({"a": 2, "b": {"x": 3, "y": 2}, "c": [1, 2], "d": true})
        );
        // Shallow: the nested object is taken whole from the side that changed it last.
        assert_eq!(
            merge_value(&base, &mine, &theirs, false),
            json!({"a": 2, "b": {"x": 1, "y": 2}, "c": [1, 2], "d": true})
        );
    }

    #[test]
    fn a_key_removed_on_one_side_stays_removed() {
        let base = json!({"m": {"p": 1, "q": 1}});
        let mine = json!({"m": {"q": 1}});
        let theirs = json!({"m": {"p": 1, "q": 1, "r": 1}});
        assert_eq!(
            merge_value(&base, &mine, &theirs, true),
            json!({"m": {"q": 1, "r": 1}})
        );
    }

    #[test]
    fn an_older_edit_keeps_what_changed_since() {
        let s = Settings::default();
        let mut h = History::new(&s);
        let base = h.revision();
        // The phone changes the style...
        let mut current = s.clone();
        current.response_style = ResponseStyle::Detailed;
        h.record(&current);
        // ...while the window, still on `base`, changes the daily limit.
        let mut edited = s.clone();
        edited.daily_budget_usd = Some(5.0);
        let merged = h.merge(&current, &edited, Some(base)).unwrap();
        assert_eq!(merged.response_style, ResponseStyle::Detailed);
        assert_eq!(merged.daily_budget_usd, Some(5.0));
        // Up to date: saved as sent.
        let merged = h.merge(&current, &edited, Some(h.revision())).unwrap();
        assert_eq!(merged.response_style, s.response_style);
    }

    #[test]
    fn without_its_base_the_edit_wins() {
        let s = Settings::default();
        let mut h = History::new(&s);
        let first = h.revision();
        let mut current = s.clone();
        current.response_style = ResponseStyle::Detailed;
        for _ in 0..KEPT {
            h.record(&current);
        }
        let mut edited = s.clone();
        edited.daily_budget_usd = Some(5.0);
        // The first revision is gone, and no base at all is treated the same.
        for base in [Some(first), None] {
            let merged = h.merge(&current, &edited, base).unwrap();
            assert_eq!(merged.response_style, s.response_style);
            assert_eq!(merged.daily_budget_usd, Some(5.0));
        }
    }

    #[test]
    fn a_restarted_run_counts_on_and_refuses_the_old_runs_bases() {
        let s = Settings::default();
        // A run counts on from its start time, so the next run's numbers are higher.
        assert!(History::new(&s).revision() > 1_600_000_000_000);
        let mut old = History::starting_at(&s, 1_000);
        for _ in 0..3 {
            old.record(&s);
        }
        let stale = old.revision();
        let new = History::starting_at(&s, 5_000);
        assert!(new.revision() > stale);
        let mut current = s.clone();
        current.response_style = ResponseStyle::Detailed;
        // A copy edited before the restart can't undo what changed since.
        assert!(new.merge(&current, &s, Some(stale)).is_err());
        assert!(new.merge(&current, &s, Some(new.revision() + 1)).is_err());
        // This run's own revisions, and no base (0 is none), still save.
        assert!(new.merge(&current, &s, Some(new.revision())).is_ok());
        assert!(new.merge(&current, &s, Some(0)).is_ok());
    }
}
