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
