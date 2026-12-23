//! What a window needs to show the running session when it didn't see how it came to be: after
//! a reload, in another window, or when events were missed.

use super::session::{VaEvent, VaState};

/// The latest event of each kind that still holds.
#[derive(Default)]
pub struct Snapshot {
    state: Option<VaEvent>,
    model: Option<VaEvent>,
    usage: Option<VaEvent>,
    working: Option<VaEvent>,
    /// Session seconds at which it ends.
    ends_at: Option<u64>,
    elapsed: u64,
    /// Confirmation cards nobody answered yet.
    cards: Vec<VaEvent>,
}

impl Snapshot {
    pub fn record(&mut self, event: &VaEvent) {
        match event {
            VaEvent::State { state, .. } => {
                if *state == VaState::Error {
                    *self = Snapshot::default();
                } else {
                    self.state = Some(event.clone());
                }
            }
            VaEvent::Model { .. } => self.model = Some(event.clone()),
            VaEvent::Usage { elapsed_secs, .. } => {
                self.elapsed = *elapsed_secs;
                self.usage = Some(event.clone());
            }
            VaEvent::Working { label } => {
                self.working = label.is_some().then(|| event.clone());
            }
            VaEvent::EndingSoon { secs } => self.ends_at = secs.map(|s| self.elapsed + s),
            VaEvent::ConfirmAction { .. } => self.cards.push(event.clone()),
            VaEvent::ConfirmDone { id, .. } => self
                .cards
                .retain(|c| !matches!(c, VaEvent::ConfirmAction { id: card, .. } if card == id)),
            VaEvent::Ended { .. } => *self = Snapshot::default(),
            _ => {}
        }
    }

    pub fn events(&self) -> Vec<VaEvent> {
        let ending = self.ends_at.map(|at| VaEvent::EndingSoon {
            secs: Some(at.saturating_sub(self.elapsed)),
        });
        [
            &self.state,
            &self.model,
            &self.usage,
            &self.working,
            &ending,
        ]
        .into_iter()
        .flatten()
        .chain(&self.cards)
        .cloned()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str) -> VaEvent {
        VaEvent::ConfirmAction {
            id: id.into(),
            kind: "start_agent".into(),
            summary: "Start an agent".into(),
        }
    }

    fn usage(elapsed_secs: u64) -> VaEvent {
        VaEvent::Usage {
            elapsed_secs,
            cost_usd: 0.1,
        }
    }

    #[test]
    fn it_holds_what_still_counts_and_nothing_after_the_end() {
        let mut s = Snapshot::default();
        let paused = VaEvent::State {
            state: VaState::Paused,
            message: None,
        };
        let done = VaEvent::ConfirmDone {
            id: "a".into(),
            status: "expired",
        };
        let working = VaEvent::Working {
            label: Some("Checking your agents".into()),
        };
        for e in [
            &usage(540),
            &working,
            &VaEvent::EndingSoon { secs: Some(60) },
            &card("a"),
            &card("b"),
            &done,
            &usage(550),
            &VaEvent::Working { label: None },
            &paused,
        ] {
            s.record(e);
        }
        let ending = |secs| VaEvent::EndingSoon { secs: Some(secs) };
        assert_eq!(s.events(), [paused, usage(550), ending(50), card("b")]);
        s.record(&VaEvent::EndingSoon { secs: None });
        assert_eq!(s.events().len(), 3);
        s.record(&VaEvent::Ended {
            reason: "ended".into(),
            error: false,
        });
        assert!(s.events().is_empty());
    }
}
