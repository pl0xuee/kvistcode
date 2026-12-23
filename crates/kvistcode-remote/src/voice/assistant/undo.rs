//! What the assistant did that can still be taken back: by voice ("undo that") or with the
//! panel's Undo button. Taking something back never deletes anything: a started agent is
//! stopped and kept, and a message the agent already has can't be called back.

use std::collections::VecDeque;

use kvistcode_core::board::BoardCard;
use kvistcode_core::worktree_hooks::WorktreeSetupStatus;
use kvistcode_core::{Agent, Core, ItemBody};
use parking_lot::Mutex;

use super::session::ActionLog;
use super::tools::clean;

/// Actions remembered; older ones can't be taken back any more.
const MAX_UNDO: usize = 20;
/// Starts and messages known to be taken back.
const MAX_TAKEN_BACK: usize = 50;

/// How to take an action back.
#[derive(Debug, Clone, PartialEq)]
pub enum Undo {
    /// A message still waiting in the agent's queue.
    Queued {
        agent_id: String,
        queued_id: String,
    },
    /// A started agent: only its running turn is stopped.
    Started {
        agent_id: String,
    },
    /// The same for an agent that took a card off the backlog: the card comes back.
    StartedFromCard {
        agent_id: String,
        card: BoardCard,
    },
    Renamed {
        agent_id: String,
        from: String,
        to: String,
    },
    MarkedDone {
        agent_id: String,
        at: i64,
        before: Option<i64>,
        unread: bool,
    },
    /// A model or effort change.
    Config {
        agent_id: String,
        /// Option id, the value before and the value set.
        changes: Vec<(String, String, String)>,
    },
    Style {
        from: String,
        to: String,
    },
    Remembered {
        note: String,
    },
    Forgot {
        note: String,
        at: usize,
    },
    /// It can't be taken back, and why. Kept in the list so that "undo that" never reaches
    /// past it to something older the user didn't mean.
    Cannot(String),
    /// It failed, so there is nothing to take back. Only ever the latest: "undo that" may well
    /// mean this one, so the one before it is named first instead of taken back.
    Failed,
}

struct Entry {
    action: ActionLog,
    how: Undo,
    /// It is being taken back right now.
    undoing: bool,
}

#[derive(Default)]
pub struct UndoLog {
    entries: VecDeque<Entry>,
    /// Agents stopped again and messages taken back (see [`sent_key`]): the same request once
    /// more is a new one, not a repeat.
    taken_back: VecDeque<String>,
}

/// What tells a message to an agent apart from others.
pub(super) fn sent_key(agent_id: &str, text: &str) -> String {
    format!("{agent_id}\u{0}{}", text.trim())
}

impl UndoLog {
    pub fn push(&mut self, action: ActionLog, how: Undo) {
        if self.entries.back().is_some_and(|e| e.how == Undo::Failed) {
            self.entries.pop_back();
        }
        if self.entries.len() >= MAX_UNDO {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            action,
            how,
            undoing: false,
        });
    }

    /// An agent was stopped or a message taken back.
    pub fn took_back(&mut self, what: String) {
        if self.taken_back.len() >= MAX_TAKEN_BACK {
            self.taken_back.pop_front();
        }
        self.taken_back.push_back(what);
    }

    /// Whether it was; true once.
    pub fn was_taken_back(&mut self, what: &str) -> bool {
        let before = self.taken_back.len();
        self.taken_back.retain(|w| w != what);
        self.taken_back.len() < before
    }

    /// The action with this id; without one the latest. It is marked as being taken back.
    fn begin(&mut self, id: Option<&str>) -> Result<(ActionLog, Undo), String> {
        let entry = match id {
            Some(id) => self.entries.iter_mut().find(|e| e.action.id == id),
            None => self.entries.back_mut(),
        };
        let entry = entry.ok_or("There is nothing to undo.")?;
        if entry.undoing {
            return Err("Still undoing that.".into());
        }
        if entry.how == Undo::Failed {
            let failed = self.entries.pop_back().map(|e| e.action.summary);
            let failed = clean(&failed.unwrap_or_default(), 70);
            return Err(match self.entries.back() {
                Some(e) => format!(
                    "Nothing was undone: the last action failed (\u{201c}{failed}\u{201d}). The one before it was \u{201c}{}\u{201d}. Ask the user whether to undo that one.",
                    clean(&e.action.summary, 70)
                ),
                None => format!(
                    "Nothing was undone: the last action failed (\u{201c}{failed}\u{201d}), and there is none before it."
                ),
            });
        }
        entry.undoing = true;
        Ok((entry.action.clone(), entry.how.clone()))
    }

    pub fn last_failed(&self) -> bool {
        self.entries.back().is_some_and(|e| e.how == Undo::Failed)
    }

    pub fn has(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.action.id == id)
    }

    fn entry(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.action.id == id)
    }
}

/// An action being taken back. When that is given up half way it can be tried again.
struct Undoing<'a> {
    log: &'a Mutex<UndoLog>,
    id: String,
}

impl Drop for Undoing<'_> {
    fn drop(&mut self) {
        if let Some(e) = self.log.lock().entry(&self.id) {
            e.undoing = false;
        }
    }
}

/// Takes back the action `id`, or the latest one. Returns it marked as undone; the error is for
/// the user.
pub async fn undo(
    core: &Core,
    log: &Mutex<UndoLog>,
    id: Option<&str>,
) -> Result<ActionLog, String> {
    let (action, how) = log.lock().begin(id)?;
    let _undoing = Undoing {
        log,
        id: action.id.clone(),
    };
    let result = run(core, log, &how).await;
    let mut log = log.lock();
    match result {
        Ok(()) => {
            log.entries.retain(|e| e.action.id != action.id);
            Ok(ActionLog {
                can_undo: false,
                undone: true,
                ..action
            })
        }
        Err((message, again)) => {
            // It stays the one "undo that" means.
            if let (false, Some(e)) = (again, log.entry(&action.id)) {
                e.how = Undo::Cannot(message.clone());
            }
            Err(message)
        }
    }
}

/// Stops the turn an agent was started with, and only that one.
async fn stop_start(
    core: &Core,
    log: &Mutex<UndoLog>,
    agent_id: &str,
) -> Result<(), (String, bool)> {
    let retry = |e: anyhow::Error| (format!("Couldn't undo it: {e:#}"), true);
    let never = |m: &str| Err((m.to_string(), false));
    let agent = core.agent(agent_id).map_err(retry)?;
    if !agent.status.is_busy() && !setting_up(&agent) {
        return never(
            "That agent isn't working any more, so there is nothing to stop. It is kept.",
        );
    }
    let messages = core.items(agent_id).map_err(retry)?;
    let turns = messages.iter().filter(|i| {
        matches!(
            i.body,
            ItemBody::UserMessage {
                mid_turn: false,
                automatic: false,
                ..
            }
        )
    });
    if turns.count() > 1 {
        return never(
            "That agent already works on a newer message, so it wasn't stopped. stop_agent stops it.",
        );
    }
    core.cancel_turn(agent_id).await.map_err(retry)?;
    log.lock().took_back(agent_id.to_string());
    Ok(())
}

/// Its worktree is being set up: the start waits for that.
pub(super) fn setting_up(a: &Agent) -> bool {
    a.worktree_setup
        .as_ref()
        .is_some_and(|w| w.status == WorktreeSetupStatus::Running)
}

/// The error for the user, and whether trying again can help.
async fn run(core: &Core, log: &Mutex<UndoLog>, how: &Undo) -> Result<(), (String, bool)> {
    let retry = |e: anyhow::Error| (format!("Couldn't undo it: {e:#}"), true);
    let never = |m: &str| (m.to_string(), false);
    match how {
        Undo::Cannot(why) => Err(never(why)),
        Undo::Failed => Err(never("That failed, so there is nothing to undo.")),
        Undo::Queued {
            agent_id,
            queued_id,
        } => match core.remove_queued(agent_id, queued_id).map_err(retry)? {
            Some(removed) => {
                log.lock().took_back(sent_key(agent_id, &removed.text));
                Ok(())
            }
            None => Err(never(
                "The agent already has that message, so it can't be taken back. It can be stopped.",
            )),
        },
        Undo::Started { agent_id } => stop_start(core, log, agent_id).await,
        Undo::StartedFromCard { agent_id, card } => {
            stop_start(core, log, agent_id).await?;
            core.restore_board_card(card).map_err(|e| {
                (
                    format!("The agent was stopped, but its card couldn't be put back on the backlog: {e:#}"),
                    false,
                )
            })
        }
        Undo::Renamed { agent_id, from, to } => {
            if core.agent(agent_id).map_err(retry)?.title != *to {
                return Err(never("It was renamed again since, so its title is kept."));
            }
            core.rename_agent(agent_id, from).map_err(retry)
        }
        Undo::MarkedDone {
            agent_id,
            at,
            before,
            unread,
        } => match core
            .undo_acknowledge(agent_id, *at, *before, *unread)
            .map_err(retry)?
        {
            true => Ok(()),
            false => Err(never("It was marked done again since.")),
        },
        Undo::Config { agent_id, changes } => {
            let now = |option: &str| {
                let agent = core.agent(agent_id).map_err(retry)?;
                let found = agent.config_options.into_iter().find(|o| o.id == option);
                Ok(found.map(|o| o.current_value))
            };
            // All first, so nothing is put back when one of them isn't the assistant's any more.
            // What is back already is from an earlier try that got half way.
            for (option, from, to) in changes {
                if now(option)?.is_some_and(|v| v != *to && v != *from) {
                    return Err(never("It was changed again since, so it is kept."));
                }
            }
            for (option, from, _) in changes {
                if now(option)?.as_ref() == Some(from) {
                    continue;
                }
                core.set_agent_config_once(agent_id, option, from)
                    .await
                    .map_err(retry)?;
            }
            Ok(())
        }
        Undo::Style { from, to } => {
            let mut restored = false;
            core.update_settings(|s| {
                if s.voice_assistant.speaking_style == *to {
                    s.voice_assistant.speaking_style = from.clone();
                    restored = true;
                }
            })
            .map_err(retry)?;
            restored
                .then_some(())
                .ok_or_else(|| never("How to talk was changed again since, so it is kept."))
        }
        Undo::Remembered { note } => {
            core.update_settings(|s| s.voice_assistant.notes.retain(|n| n != note))
                .map_err(retry)?;
            Ok(())
        }
        Undo::Forgot { note, at } => {
            core.update_settings(|s| {
                let notes = &mut s.voice_assistant.notes;
                if !notes.contains(note) {
                    notes.insert((*at).min(notes.len()), note.clone());
                }
            })
            .map_err(retry)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(id: &str) -> ActionLog {
        ActionLog {
            id: id.into(),
            kind: "remember".into(),
            summary: "s".into(),
            agent_id: None,
            ok: true,
            detail: None,
            can_undo: true,
            undone: false,
        }
    }

    fn note(n: &str) -> Undo {
        Undo::Remembered { note: n.into() }
    }

    #[test]
    fn the_latest_comes_first_and_old_ones_drop_out() {
        let mut log = UndoLog::default();
        assert!(log.begin(None).is_err());
        for i in 0..MAX_UNDO + 2 {
            log.push(action(&format!("a{i}")), note(&format!("n{i}")));
        }
        assert_eq!(
            log.begin(None).unwrap().1,
            note(&format!("n{}", MAX_UNDO + 1))
        );
        assert!(log.begin(Some("a0")).is_err(), "too old");
        assert_eq!(log.begin(Some("a5")).unwrap().1, note("n5"));
    }

    /// "Undo that" said again while the first one still runs never takes back an older one.
    #[test]
    fn an_undo_under_way_is_not_passed_over() {
        let log = Mutex::new(UndoLog::default());
        log.lock().push(action("old"), note("old"));
        log.lock().push(action("new"), note("new"));
        let (first, _) = log.lock().begin(None).unwrap();
        assert_eq!(first.id, "new");
        for id in [None, Some("new")] {
            assert_eq!(log.lock().begin(id).unwrap_err(), "Still undoing that.");
        }
        // Given up half way (a timeout): it can be tried again.
        drop(Undoing {
            log: &log,
            id: first.id,
        });
        assert_eq!(log.lock().begin(None).unwrap().0.id, "new");
    }

    #[test]
    fn after_a_failed_action_the_one_before_it_is_named_not_undone() {
        let mut log = UndoLog::default();
        let named = |id: &str, summary: &str| ActionLog {
            summary: summary.into(),
            ..action(id)
        };
        log.push(named("a", "Noted: tea"), note("tea"));
        log.push(named("b", "Couldn't rename it"), Undo::Failed);
        log.push(named("c", "Couldn't stop it"), Undo::Failed);
        let said = log.begin(None).unwrap_err();
        assert!(
            said.contains("Couldn't stop it") && said.contains("Noted: tea"),
            "{said}"
        );
        assert!(!said.contains("rename"), "{said}");
        // Asked again, it is the one that was named.
        assert_eq!(log.begin(None).unwrap().0.id, "a");
        // One that failed before something else was done is not in the way.
        log.push(named("d", "Couldn't"), Undo::Failed);
        log.push(named("e", "Noted: milk"), note("milk"));
        assert_eq!(log.begin(None).unwrap().0.id, "e");
        let mut log = UndoLog::default();
        log.push(named("f", "Couldn't"), Undo::Failed);
        assert!(log.begin(None).unwrap_err().contains("none before it"));
        assert_eq!(log.begin(None).unwrap_err(), "There is nothing to undo.");
    }

    #[test]
    fn what_was_taken_back_is_known_once() {
        let mut log = UndoLog::default();
        log.took_back(sent_key("a", " hello\n"));
        assert!(!log.was_taken_back(&sent_key("b", "hello")));
        assert!(log.was_taken_back(&sent_key("a", "hello")));
        assert!(!log.was_taken_back(&sent_key("a", "hello")));
    }

    /// "Undo that" means the latest action: when it can't be taken back, nothing older is.
    #[tokio::test]
    async fn an_undo_never_reaches_past_the_latest_action() {
        std::env::set_var("KVISTCODE_SECRETS", "memory");
        let dir = std::env::temp_dir().join(format!("kvistcode-undo-{}", uuid::Uuid::new_v4()));
        struct Quiet;
        impl kvistcode_core::EventSink for Quiet {
            fn emit(&self, _: kvistcode_core::KvistcodeEvent) {}
        }
        let core = Core::open(dir.clone(), std::sync::Arc::new(Quiet)).unwrap();
        let notes = || core.settings().unwrap().voice_assistant.notes;
        core.update_settings(|s| s.voice_assistant.notes = vec!["one".into(), "two".into()])
            .unwrap();
        let log = Mutex::new(UndoLog::default());
        log.lock().push(action("a"), note("two"));
        log.lock()
            .push(action("b"), Undo::Cannot("Too late.".into()));
        for _ in 0..2 {
            assert_eq!(undo(&core, &log, None).await.unwrap_err(), "Too late.");
        }
        assert_eq!(notes(), ["one", "two"]);
        // The panel names the action it means.
        let undone = undo(&core, &log, Some("a")).await.unwrap();
        assert!(undone.undone && !undone.can_undo && undone.id == "a");
        assert_eq!(notes(), ["one"]);
        assert!(undo(&core, &log, Some("a")).await.is_err(), "only once");
        // A forgotten note comes back where it was.
        log.lock().push(
            action("c"),
            Undo::Forgot {
                note: "zero".into(),
                at: 0,
            },
        );
        undo(&core, &log, None).await.unwrap();
        assert_eq!(notes(), ["zero", "one"]);
        // A style that was changed again since is kept.
        log.lock().push(
            action("d"),
            Undo::Style {
                from: "slow".into(),
                to: "fast".into(),
            },
        );
        assert!(undo(&core, &log, None).await.unwrap_err().contains("kept"));
        drop(core);
        let _ = std::fs::remove_dir_all(dir);
    }
}
