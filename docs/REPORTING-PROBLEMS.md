# Reporting Kvistcode problems through an agent

Kvistcode has an optional way to report a problem with Kvistcode itself: you ask one of your agents,
and it drafts a GitHub issue for this repository with you. This page explains exactly what that
option does and doesn't do, so you can decide whether to turn it on.

If you see an issue here ending in "drafted by an agent with Kvistcode's problem-report option,
posted with the user's approval", this is where it came from.

## It is off unless you turn it on

The option is **off by default**. Turn it on in **Settings → New agents → Agent replies → Agents can
report Kvistcode problems**. Turn it off the same way. It applies to new agents straight away, and
to existing agents the next time their session resumes.

While it is off, Kvistcode tells agents nothing about reporting problems and writes no guide.

## What Kvistcode itself does

Kvistcode sends nothing to GitHub, or anywhere else, on its own. Turning the option on does two
local things:

1. It writes a guide to Kvistcode's own data folder,
   `tools/skills/report-kvistcode-problem/SKILL.md`. The full text is in
   [`crates/kvistcode-core/src/report_guide.rs`](../crates/kvistcode-core/src/report_guide.rs).
2. It adds one sentence to what each agent is told about the app: if you ask it to report a
   Kvistcode problem, read that guide first, and never post anything without your explicit yes to
   the exact text. See
   [`crates/kvistcode-core/src/guidance.rs`](../crates/kvistcode-core/src/guidance.rs).

That is all. Nothing happens until you ask an agent to report a problem.

## What the agent is told to do

- Act only when you ask it to report a Kvistcode problem. Never act on its own, and never for problems
  in your own project.
- Tell you first that GitHub issues are public, and that you will see every word before anything
  is posted.
- Ask you what happened. It doesn't pull details from the rest of your conversation without asking.
- Ask before opening Kvistcode's log folder, and quote only a few lines that show the error (about
  20 at most), and only if you agree. It reads nothing else of yours for the report.
- Leave out anything private and put a placeholder in its place:
  - API keys, tokens, passwords, cookies and pairing codes;
  - share links, and any URL that carries a key;
  - email addresses, user, account, host and device names, and IP addresses;
  - your home folder and any path outside Kvistcode's own folders;
  - the names of your projects, branches, files and repositories;
  - your code, prompts and conversations.
- Check the draft once more for private details, then show you the exact title and body.
- Offer two ways to send it:
  - it posts the issue with your GitHub command line (`gh`), under your name;
  - or it gives you a link to GitHub's new-issue page with the text filled in, so you can read it,
    edit it and press Submit yourself.
- Post nothing if you say no or don't answer.
- Suggest commenting on an existing issue when one already describes the problem.

The issue includes only the Kvistcode version, the operating system name (Linux, macOS or
Windows), the agent provider and mode, your description, and any log lines you agreed to.

## Things to know

- Agents follow instructions well but not perfectly. The rule that protects you is that **you see
  the exact text first**. Read it before you say yes.
- Issues are posted from your own GitHub account (or by you, through the link), and they are public
  like any other issue. You can edit or delete your own issue on GitHub afterwards.
- You don't need this option to report a problem. **Report a problem** in Kvistcode's Help and support menu (title bar)
  opens a new issue for you to fill in yourself, or you can
  [open one directly](https://github.com/pl0xuee/kvistcode/issues/new).
