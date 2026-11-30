//! The window saves the settings whole, from the copy it last heard of. A change made
//! meanwhile somewhere else (the phone, the backend) must survive that save, and the
//! window's own change must survive a later one.

#![cfg(unix)]

use std::sync::Arc;

use kvistcode_core::budget::BudgetCap;
use kvistcode_core::*;
use tokio::sync::mpsc;

mod common;

struct Sink(mpsc::UnboundedSender<KvistcodeEvent>);

impl EventSink for Sink {
    fn emit(&self, event: KvistcodeEvent) {
        let _ = self.0.send(event);
    }
}

fn open(name: &str) -> (Core, mpsc::UnboundedReceiver<KvistcodeEvent>) {
    let base = common::scratch(name);
    let (tx, rx) = mpsc::unbounded_channel();
    let core = Core::open(base.join("data"), Arc::new(Sink(tx))).unwrap();
    (core, rx)
}

/// The settings and revision of the last `SettingsChanged` sent.
fn last_sent(rx: &mut mpsc::UnboundedReceiver<KvistcodeEvent>) -> Option<(Settings, u64)> {
    let mut last = None;
    while let Ok(e) = rx.try_recv() {
        if let KvistcodeEvent::SettingsChanged { settings, revision } = e {
            last = Some((*settings, revision));
        }
    }
    last
}

fn cap(usd: f64) -> BudgetCap {
    BudgetCap {
        usd: Some(usd),
        tokens: None,
        turns: None,
    }
}

#[test]
fn a_phone_change_survives_an_older_window_save() {
    let (core, mut rx) = open("settings-rev-phone-first");
    let (window, base) = core.settings_with_revision();

    // The phone's change lands first...
    core.update_settings(|s| s.response_style = ResponseStyle::Detailed)
        .unwrap();
    let (_, phone_rev) = last_sent(&mut rx).expect("the window is told");
    assert!(phone_rev > base);

    // ...then the window's save, made from the copy before it.
    let mut edited = window.clone();
    edited.daily_budget_usd = Some(5.0);
    let (saved, rev) = core
        .save_edited_settings(edited, Some(base), |_, _| {})
        .unwrap();
    assert!(rev > phone_rev);
    assert_eq!(saved.response_style, ResponseStyle::Detailed);
    assert_eq!(saved.daily_budget_usd, Some(5.0));
    assert_eq!(
        core.settings().unwrap().response_style,
        ResponseStyle::Detailed
    );
    let (sent, sent_rev) = last_sent(&mut rx).unwrap();
    assert_eq!(sent_rev, rev);
    assert_eq!(sent.daily_budget_usd, Some(5.0));
    assert_eq!(sent.response_style, ResponseStyle::Detailed);
}

#[test]
fn a_window_change_survives_a_later_phone_write_and_the_next_save() {
    let (core, mut rx) = open("settings-rev-window-first");
    let (window, base) = core.settings_with_revision();
    let mut edited = window.clone();
    edited.daily_budget_usd = Some(5.0);
    let (_, rev) = core
        .save_edited_settings(edited.clone(), Some(base), |_, _| {})
        .unwrap();
    core.update_settings(|s| s.response_style = ResponseStyle::Detailed)
        .unwrap();
    let (sent, phone_rev) = last_sent(&mut rx).unwrap();
    assert!(phone_rev > rev);
    assert_eq!(sent.daily_budget_usd, Some(5.0));

    // The window hadn't heard of the phone's write yet: its next save, from `rev`,
    // keeps both.
    edited.agent_budget_usd = Some(1.0);
    let (saved, _) = core
        .save_edited_settings(edited, Some(rev), |_, _| {})
        .unwrap();
    assert_eq!(saved.response_style, ResponseStyle::Detailed);
    assert_eq!(saved.daily_budget_usd, Some(5.0));
    assert_eq!(saved.agent_budget_usd, Some(1.0));
}

#[test]
fn nested_changes_on_both_sides_are_kept() {
    let (core, _rx) = open("settings-rev-nested");
    core.update_settings(|s| {
        s.project_budgets.insert("/a".into(), cap(1.0));
        s.project_budgets.insert("/b".into(), cap(1.0));
    })
    .unwrap();
    let (window, base) = core.settings_with_revision();
    // A raised limit for /a (the phone's "Raise limit") and the quiet hours' end...
    core.update_settings(|s| {
        s.project_budgets.insert("/a".into(), cap(2.0));
        s.quiet_hours.end = "06:30".into();
    })
    .unwrap();
    // ...while the window changed /b's limit and the quiet hours' start.
    let mut edited = window.clone();
    edited.project_budgets.insert("/b".into(), cap(3.0));
    edited.quiet_hours.start = "21:15".into();
    let (saved, _) = core
        .save_edited_settings(edited, Some(base), |_, _| {})
        .unwrap();
    assert_eq!(saved.project_budgets["/a"].usd, Some(2.0));
    assert_eq!(saved.project_budgets["/b"].usd, Some(3.0));
    assert_eq!(saved.quiet_hours.start, "21:15");
    assert_eq!(saved.quiet_hours.end, "06:30");
    // A limit the window removed stays removed.
    let (window, base) = core.settings_with_revision();
    core.update_settings(|s| s.response_style = ResponseStyle::Balanced)
        .unwrap();
    let mut edited = window;
    edited.project_budgets.remove("/a");
    let (saved, _) = core
        .save_edited_settings(edited, Some(base), |_, _| {})
        .unwrap();
    assert!(!saved.project_budgets.contains_key("/a"));
    assert_eq!(saved.response_style, ResponseStyle::Balanced);
}

#[test]
fn an_edit_whose_base_is_forgotten_wins_whole() {
    let (core, _rx) = open("settings-rev-evicted");
    let (window, base) = core.settings_with_revision();
    core.update_settings(|s| s.response_style = ResponseStyle::Detailed)
        .unwrap();
    // Many writes later the window's base is no longer kept.
    for i in 0..40 {
        core.update_settings(|s| s.recent_projects = vec![format!("/p{i}")])
            .unwrap();
    }
    let mut edited = window;
    edited.daily_budget_usd = Some(5.0);
    let (saved, _) = core
        .save_edited_settings(edited, Some(base), |current, next| {
            next.recent_projects = current.recent_projects.clone();
        })
        .unwrap();
    // The window's copy is taken as it is (what saving did before revisions).
    assert_eq!(saved.response_style, ResponseStyle::Concise);
    assert_eq!(saved.daily_budget_usd, Some(5.0));
    assert_eq!(saved.recent_projects, vec!["/p39".to_string()]);
}

#[test]
fn concurrent_window_and_phone_writes_all_survive() {
    let (core, mut rx) = open("settings-rev-concurrent");
    const N: usize = 8;
    let window = {
        let core = core.clone();
        std::thread::spawn(move || {
            for i in 0..N {
                let (mut copy, base) = core.settings_with_revision();
                std::thread::yield_now();
                copy.project_budgets
                    .insert(format!("/window/{i}"), cap(1.0));
                core.save_edited_settings(copy, Some(base), |_, _| {})
                    .unwrap();
            }
        })
    };
    let phone = {
        let core = core.clone();
        std::thread::spawn(move || {
            for i in 0..N {
                core.update_settings(|s| {
                    s.project_budgets.insert(format!("/phone/{i}"), cap(1.0));
                })
                .unwrap();
                std::thread::yield_now();
            }
        })
    };
    window.join().unwrap();
    phone.join().unwrap();
    let (settings, rev) = core.settings_with_revision();
    assert_eq!(
        settings.project_budgets.len(),
        2 * N,
        "{:?}",
        settings.project_budgets.keys()
    );
    // The newest event sent is the backend's copy.
    let mut newest = None::<(Settings, u64)>;
    while let Ok(e) = rx.try_recv() {
        if let KvistcodeEvent::SettingsChanged { settings, revision } = e {
            if newest.as_ref().is_none_or(|(_, r)| revision > *r) {
                newest = Some((*settings, revision));
            }
        }
    }
    let (sent, sent_rev) = newest.unwrap();
    assert_eq!(sent_rev, rev);
    assert_eq!(sent.project_budgets.len(), 2 * N);
}
