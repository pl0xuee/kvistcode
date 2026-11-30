//! Settings revisions: every write bumps a number (per process, not saved), and the last
//! few copies are kept so a whole copy edited in the window from an older revision can be
//! merged with what changed since, instead of overwriting it.

use std::collections::VecDeque;

use serde_json::{Map, Value};

use crate::model::Settings;

/// How many earlier copies are kept for merging.
const KEPT: usize = 16;

pub(crate) struct History {
    revision: u64,
    recent: VecDeque<(u64, Value)>,
}

impl History {
    pub(crate) fn new(settings: &Settings) -> Self {
        let mut h = History {
            revision: 0,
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
    /// merged key by key; lists and other values are taken whole.
    pub(crate) fn merge(
        &self,
        current: &Settings,
        edited: &Settings,
        base: Option<u64>,
    ) -> anyhow::Result<Settings> {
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
        let mut current = s.clone();
        current.response_style = ResponseStyle::Detailed;
        for _ in 0..KEPT {
            h.record(&current);
        }
        let mut edited = s.clone();
        edited.daily_budget_usd = Some(5.0);
        // Revision 1 is gone, and no base at all is treated the same.
        for base in [Some(1), None] {
            let merged = h.merge(&current, &edited, base).unwrap();
            assert_eq!(merged.response_style, s.response_style);
            assert_eq!(merged.daily_budget_usd, Some(5.0));
        }
    }
}
