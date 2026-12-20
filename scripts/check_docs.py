#!/usr/bin/env python3
"""Checks the user docs for claims the app has outgrown (CI).

    check_docs.py    exit non-zero, with a GitHub Actions error annotation, for each stale phrase

Each entry below is a sentence that was true once and isn't any more. When a feature changes
what a doc says, add the old wording here so it can't come back.
"""

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (file, phrase that must not appear, what is true now)
STALE = [
    (
        "docs/HEADLESS.md",
        "the pairing link is printed here at each start",
        "under systemd the server prints no link; `--pair --full` gives one",
    ),
    (
        "docs/HEADLESS.md",
        "they land in the journal",
        "pairing links only go to a terminal",
    ),
    (
        "docs/HEADLESS.md",
        "It prints the address, a one-time pairing link and a QR code, then",
        "the link and QR code only show on a terminal",
    ),
    (
        "docs/HEADLESS.md",
        "no way yet to sign out just one device",
        "Settings → Phone & remote revokes one device",
    ),
    (
        "docs/HEADLESS.md",
        "Add API-key accounts in the desktop app",
        "a browser with full access adds them in Settings → Accounts",
    ),
    (
        "docs/HEADLESS.md",
        "sounds from the server itself, voice, or preview panes",
        "voice and preview panes work in the browser",
    ),
    (
        "docs/HEADLESS.md",
        "The server has no window, so sign in on the box over SSH.",
        "a browser with full access signs in from Settings → Accounts",
    ),
    (
        "README.md",
        "One Mission Control**, with two tabs",
        "Mission Control has three tabs: Needs you, All agents and Board",
    ),
    (
        "README.md",
        "**Add agents** in an agent's header",
        "Add agents is in the agent's ⋯ menu",
    ),
    (
        "README.md",
        "plain notifications on macOS and Windows",
        "there is no macOS build",
    ),
    (
        "README.md",
        "Use `Cmd` on macOS and `Ctrl` elsewhere",
        "there is no macOS build; only the server's web app runs on a Mac",
    ),
    (
        "README.md",
        "preinstalled on GitHub's macOS and Windows runners",
        "CI builds no macOS app",
    ),
    (
        "README.md",
        "matching each theme (Gunmetal, Carbon and Titanium)",
        "there are nine themes",
    ),
    (
        "README.md",
        "for the architecture and roadmap",
        "docs/PLAN.md is the historical design; the CHANGELOG says what shipped",
    ),
    (
        "docs/TOKEN-SAVING.md",
        "The main Kvistcode repo has no CLAUDE.md or AGENTS.md",
        "the repo has AGENTS.md and a CLAUDE.md that points to it",
    ),
    (
        "docs/TOKEN-SAVING.md",
        "Record the model per turn in Usage | enables better advice | high | Follow-up",
        "Usage splits spend by model, per day",
    ),
    (
        "docs/TODO.md",
        "# Kvistcode — Future Roadmap & Todo",
        "every checked item shipped; the file is a historical record",
    ),
    (
        "docs/PLAN.md",
        "three built-in themes: Gunmetal, Carbon, Titanium",
        "there are nine themes; PLAN.md is historical",
    ),
    (
        "SECURITY.md",
        "macOS Gatekeeper",
        "there is no macOS build",
    ),
    (
        "crates/kvistcode-server/src/main.rs",
        "voice or preview panes: those belong to the desktop shell",
        "voice and preview panes work in the browser",
    ),
]


def main() -> int:
    failed = False
    for rel, phrase, now in STALE:
        text = (ROOT / rel).read_text(encoding="utf-8")
        # Docs wrap lines anywhere: compare with whitespace collapsed.
        if " ".join(phrase.split()) in " ".join(text.split()):
            print(f"::error file={rel}::stale claim {phrase!r}; now: {now}", file=sys.stderr)
            failed = True
    if not failed:
        print(f"docs ok: {len(STALE)} stale claims checked")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
