//! The guide to Kvistcode itself for agents: what the app shows and does for them, so an agent
//! uses the picker, the plan card or the Preview pane instead of working around them.
//!
//! Always on. Written into Kvistcode's tools folder as a `SKILL.md` (so it reads as a skill
//! too), and every agent, whatever its provider, is pointed at it by one line in `guidance`.
//! The guide itself is only read when it's needed, so sessions don't pay for it up front.
//! Keep it to things that hold for every provider, or say which provider a line is about.

use std::path::{Path, PathBuf};

const GUIDE: &str = "\
---
name: kvistcode
description: What the Kvistcode app (the place you are running in) shows and does for you, and how to use it. Read it when the user asks about Kvistcode, asks for something Kvistcode handles (choices, plans, previews, pictures), or you are unsure what the app can show.
---

# Working inside Kvistcode

Kvistcode @VERSION@ runs coding agents (Claude, Codex, Grok, Antigravity, OpenCode, Cursor, local models) side by side. The user watches every agent in a desktop window, and often on their phone or a browser through Kvistcode's server, so keep replies easy to read on a small screen.

## Asking the user to choose
- When you need the user to pick between options, use your question tool if you have one: AskUserQuestion (Claude), request_user_input (Codex and local models), ask_user_question (Grok), question (OpenCode), or an MCP server's form. Kvistcode shows it as a picker card with buttons, on the desktop and the phone, and sends their choice back to you. Several questions can go in one call; mark the option you recommend in its label.
- Only if you have no such tool, write a short numbered list with lettered options so the user can answer in a few characters, and say that the picker isn't available to you.

## Plans and permissions
- In plan mode, your finished plan (Claude's ExitPlanMode, Codex's plan) shows as a card the user approves or sends back with comments. Put the whole plan in it.
- Permission requests show as cards with the options you give; the user may answer from their phone, so a request can take a while.

## Your workspace
- Each agent usually works in its own git worktree on its own branch, under Kvistcode's data folder. Other agents work in other worktrees: don't edit files outside yours unless the user asks.
- Kvistcode saves a checkpoint of your files before each turn. The user can restore one, so don't make your own backup copies of files.
- The user reviews your changes in Kvistcode's diff view and can commit, push or open a pull request from it. Don't push, merge or open pull requests unless they ask.
- Build output in idle worktrees (node_modules, target and the like) may be cleaned automatically to save disk space; reinstall or rebuild if it is missing.

## Showing things
- Pictures: put ![description](path) in your reply, with an image file in your worktree or a full absolute path to one elsewhere on this computer. Kvistcode shows it inline. Web addresses are never loaded.
- File references like src/app.ts:42 in your replies become links that open the file at that line.
- When you start a dev server, print its local address (http://localhost:PORT). Kvistcode notices it and the user can open it in the desktop app's Preview pane.
- Background commands, helper agents and workflows you start show live in the timeline while they run.

## Problems with Kvistcode itself
If the user says Kvistcode is misbehaving, help them pin down what happened. Kvistcode's logs are in @LOGS@; ask before reading them. Post nothing to GitHub unless they ask, and only with their yes to the exact text.
";

/// The guide for this install, its version and log folder filled in.
pub fn text(data_dir: &Path) -> String {
    GUIDE
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@LOGS@", &data_dir.join("logs").to_string_lossy())
}

/// The line every agent gets, pointing at the guide.
pub fn note(guide: &Path) -> String {
    format!(
        "Kvistcode can show you more than plain text: a picker for choices, plan and permission cards, a Preview pane for local dev servers. \
When the user asks about Kvistcode or for something it handles, or you are unsure what it can show, read {} first.",
        guide.display()
    )
}

/// The guide's file, written (or brought up to date) first. `None` if it couldn't be written;
/// agents then aren't pointed at it.
pub fn ensure(data_dir: &Path) -> Option<PathBuf> {
    let path = crate::toolchain::tools_dir(data_dir)
        .join("skills")
        .join("kvistcode")
        .join("SKILL.md");
    let text = text(data_dir);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        // Into place in one step: an agent reading it while another starts never sees it half-written.
        if let Err(e) = crate::project_config::write_atomic(&path, &text) {
            tracing::warn!("couldn't write the Kvistcode guide: {e}");
            return None;
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_reads_as_a_skill_and_names_the_question_tools() {
        let t = text(Path::new("/data"));
        assert!(t.starts_with("---\nname: kvistcode\ndescription: "));
        assert!(!t.contains('@'), "every placeholder filled in");
        assert!(t.contains(&Path::new("/data").join("logs").display().to_string()));
        for tool in [
            "AskUserQuestion",
            "request_user_input",
            "ExitPlanMode",
            "Preview",
        ] {
            assert!(t.contains(tool), "{tool}");
        }
    }

    #[test]
    fn ensure_writes_the_guide_once_and_rewrites_a_changed_one() {
        let dir =
            std::env::temp_dir().join(format!("kv-app-guide-{}", uuid::Uuid::new_v4().simple()));
        let path = ensure(&dir).expect("written");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(&dir));
        std::fs::write(&path, "old").unwrap();
        assert_eq!(ensure(&dir).as_deref(), Some(path.as_path()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(&dir));
        assert!(note(&path).contains(&path.display().to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
