//! The guide agents follow when the user reports a problem with Kvistcode itself: gather the
//! facts, strip anything private, look for an existing issue, show the user the exact text,
//! and post it to Kvistcode's GitHub issues only after they say yes.
//!
//! Opt-in (`Settings::agent_problem_reports`). When on, it is written into Kvistcode's tools
//! folder as a `SKILL.md` (so it reads as a skill too) and every agent is pointed at it by the
//! note in `guidance`, whatever its provider. docs/REPORTING-PROBLEMS.md explains it publicly;
//! keep the two in step.

use std::path::{Path, PathBuf};

/// Where problems are reported.
pub const REPO: &str = "pl0xuee/kvistcode";

const GUIDE: &str = "\
---
name: report-kvistcode-problem
description: Help the user report a problem with the Kvistcode app itself as a public GitHub issue, privately and only with their approval of the exact text.
---

# Reporting a Kvistcode problem

The user turned this on in Kvistcode's settings. Use it only when they ask you to report a problem with Kvistcode itself (the desktop app, its phone app or kvistcode-server), never on your own and never for problems with their own project. How it works is public: https://github.com/@REPO@/blob/main/docs/REPORTING-PROBLEMS.md

Facts: Kvistcode @VERSION@ on @OS@. Kvistcode's logs: @LOGS@. Issues: https://github.com/@REPO@/issues

Privacy comes first. GitHub issues are public and permanent, so an issue holds only what someone else needs to fix the problem, and nothing about the user, their machine or their work.

1. Tell the user that the issue will be public, and that you will show them every word before anything is posted.
2. Understand the problem: what happened, what they expected, the steps that lead to it, which agent provider (Claude, Codex, Antigravity, Grok, a local model) and mode it involves. Ask about what is missing; don't guess, and don't take details from the rest of this conversation without asking.
3. Logs only with permission: ask before you open Kvistcode's log folder, and read nothing else of theirs for the report. Quote only the few lines (at most about 20) that show the error, and only if they agree.
4. Leave out, and replace with a placeholder like <path> or <redacted>: API keys, tokens, passwords, cookies, authorization headers, pairing codes, share links and any URL with a key or token in it; email addresses, user names, people's names, account names, host and device names, IP addresses; the home folder and any path outside Kvistcode's own folders; the names of their projects, branches, files and repositories; any of their code, prompts or conversation. When unsure, leave it out.
5. Before showing the draft, read it again only for private details and remove any you find.
6. Look for an existing issue: `gh issue list --repo @REPO@ --state all --search \"<a few general keywords>\"` (search words must be private-free too). If one matches, offer a comment there instead of a new issue.
7. Show the user the exact title and body, say whether it is a new issue or a comment on #N, and offer the two ways to send it:
   a. You post it with their GitHub sign-in (`gh`), under their name.
   b. You give them a link that opens GitHub's new-issue page filled in, so they can read and edit it there and press Submit themselves (nothing is sent until they do).
   Wait for a clear yes and their choice. Apply any changes they ask for and show the result again. If they say no, or don't answer, post nothing.
8. Send it the way they chose:
   a. Write the body to a temporary file, run `gh issue create --repo @REPO@ --title \"<title>\" --body-file <file>` (or `gh issue comment <N> --repo @REPO@ --body-file <file>`), then delete the file. If `gh` is missing or not signed in, offer the link instead.
   b. https://github.com/@REPO@/issues/new?title=<title>&body=<body>, with the title and body URL-encoded (keep the body under about 6000 characters).
9. Give the user the link to the issue or comment.

Write the issue in English, in this shape:

**What happened**

**What you expected**

**Steps to reproduce**

**Logs**
(the agreed lines in a code block, or \"none\")

---
Kvistcode @VERSION@ on @OS@ · provider: <provider and mode> · drafted by an agent with Kvistcode's problem-report option, posted with the user's approval
";

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    }
}

/// The guide for this install: its version, OS and log folder filled in.
pub fn text(data_dir: &Path) -> String {
    GUIDE
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@OS@", os_name())
        .replace("@REPO@", REPO)
        .replace("@LOGS@", &data_dir.join("logs").to_string_lossy())
}

/// The guide's file, written (or brought up to date) first. `None` if it couldn't be written;
/// agents then aren't pointed at it.
pub fn ensure(data_dir: &Path) -> Option<PathBuf> {
    let path = crate::toolchain::tools_dir(data_dir)
        .join("skills")
        .join("report-kvistcode-problem")
        .join("SKILL.md");
    let text = text(data_dir);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        // Into place in one step: an agent reading it while another starts never sees it half-written.
        if let Err(e) = crate::project_config::write_atomic(&path, &text) {
            tracing::warn!("couldn't write the problem-report guide: {e}");
            return None;
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_is_filled_in_and_asks_before_posting() {
        let t = text(Path::new("/data"));
        for placeholder in ["@VERSION@", "@OS@", "@REPO@", "@LOGS@"] {
            assert!(!t.contains(placeholder), "{placeholder} left in");
        }
        assert!(t.starts_with("---\nname: report-kvistcode-problem\n"));
        assert!(t.contains(env!("CARGO_PKG_VERSION")));
        assert!(t.contains("gh issue create --repo pl0xuee/kvistcode"));
        assert!(t.contains("post nothing"));
        assert!(t.contains("ask before you open"));
        assert!(t.contains(
            &Path::new("/data")
                .join("logs")
                .to_string_lossy()
                .into_owned()
        ));
    }

    #[test]
    fn ensure_writes_the_guide_once_and_rewrites_a_changed_one() {
        let dir = std::env::temp_dir().join(format!("kv-guide-{}", uuid::Uuid::new_v4().simple()));
        let path = ensure(&dir).expect("written");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(&dir));
        std::fs::write(&path, "old").unwrap();
        assert_eq!(ensure(&dir).as_deref(), Some(path.as_path()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
