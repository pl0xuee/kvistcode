#!/usr/bin/env python3
"""The desktop web app's command table: how each Tauri command reaches the desktop UI that
kvistcode-server serves, and which chunk of work owns it. See docs/WEB-UI.md.

One file per chunk, scripts/web_commands/<chunk>.tsv, one row per command:

    command <TAB> chunk <TAB> class <TAB> level <TAB> note

  chunk   the file's letter (A-H, J); the owner of the command in the web app
  class   served        in its area's SERVED (crates/kvistcode-remote/src/commands/<area>.rs),
                        the same shared code as the Tauri command
          adapted       works in the web app another way; the note says how. Level `-`: done
                        in the browser, never sent to the server. Else served (with a server
                        variant) at that level
          web-only      served for the web app only, no Tauri command (a browser adaptation
                        needs something from the server)
          desktop-only  never in the web app; the note is the reason shown on its greyed-out
                        controls (generated into apps/desktop/src/lib/server/webCommands.gen.ts)
          not-yet       still to do; the level is the planned one
  level   phone | full | -  (the device level it needs; `-` when the server never runs it)
  note    free text (required for adapted and desktop-only)

Lines starting with `#` and blank lines are ignored.

Usage:
  python3 scripts/web_commands.py              rewrite the generated TS file
  python3 scripts/web_commands.py --todo [X]   what is still not-yet, per chunk (or for chunk X)
"""
from __future__ import annotations

import json
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TABLE = ROOT / "scripts/web_commands"
GENERATED = ROOT / "apps/desktop/src/lib/server/webCommands.gen.ts"

# Chunk letter -> what it owns. Keep in sync with docs/WEB-UI.md.
CHUNKS = {
    "A": "settings, onboarding",
    "B": "agents (detail, config, fork/handoff, side questions, budget, auto-review, queue, permissions) and git",
    "C": "GitHub (pull requests, issues)",
    "D": "projects, files, instructions, skills, workspace reads, images, folder browsing",
    "E": "accounts, providers, installs, logins, local models",
    "F": "schedules, triggers, search, external sessions, diagnostics, board",
    "G": "terminals, preview proxy, channels, full-only writes and tests, hook approval",
    "H": "notifications, sounds, window, clipboard, exports; desktop-only rows",
    "J": "dictation and Talk to Kvistcode",
}

# crates/kvistcode-remote/src/commands/<area>.rs -> its chunk.
AREAS = {
    "settings": "A",
    "agents": "B",
    "git": "B",
    "github": "C",
    "projects": "D",
    "accounts": "E",
    "automation": "F",
    "streaming": "G",
    "platform": "H",
    "voice": "J",
}

CLASSES = ("served", "adapted", "web-only", "desktop-only", "not-yet")
LEVELS = ("phone", "full", "-")


@dataclass
class Row:
    name: str
    chunk: str
    cls: str
    level: str
    note: str
    where: str


def load() -> tuple[list[Row], list[str]]:
    """Every row of every chunk file, and what is malformed."""
    rows: list[Row] = []
    errors: list[str] = []
    seen: dict[str, str] = {}
    files = sorted(TABLE.glob("*.tsv"))
    for path in files:
        if path.stem not in CHUNKS:
            errors.append(f"{path.relative_to(ROOT)}: not a chunk (want one of {', '.join(CHUNKS)})")
    for chunk in CHUNKS:
        if not (TABLE / f"{chunk}.tsv").exists():
            errors.append(f"scripts/web_commands/{chunk}.tsv is missing")
    for path in files:
        for n, line in enumerate(path.read_text().splitlines(), 1):
            if not line.strip() or line.startswith("#"):
                continue
            where = f"{path.relative_to(ROOT)}:{n}"
            cols = [c.strip() for c in line.split("\t")]
            if len(cols) < 4 or len(cols) > 5:
                errors.append(f"{where}: want command, chunk, class, level, note (tab-separated)")
                continue
            name, chunk, cls, level = cols[:4]
            note = cols[4] if len(cols) == 5 else ""
            row = Row(name, chunk, cls, level, note, where)
            if chunk != path.stem:
                errors.append(f"{where}: `{name}` says chunk {chunk} but is in {path.name}")
            if cls not in CLASSES:
                errors.append(f"{where}: `{name}` has class `{cls}` (want one of {', '.join(CLASSES)})")
            if level not in LEVELS:
                errors.append(f"{where}: `{name}` has level `{level}` (want one of {', '.join(LEVELS)})")
            if cls in ("served", "web-only") and level == "-":
                errors.append(f"{where}: `{name}` is {cls}, so it needs a level (phone or full)")
            if cls == "desktop-only" and level != "-":
                errors.append(f"{where}: `{name}` is desktop-only: its level must be `-`")
            if cls in ("adapted", "desktop-only") and not note:
                what = "the reason shown on its greyed-out controls" if cls == "desktop-only" else "how"
                errors.append(f"{where}: `{name}` is {cls}: the note must say {what}")
            if name in seen:
                errors.append(f"{where}: `{name}` is listed twice (also {seen[name]})")
            seen[name] = where
            rows.append(row)
    return rows, errors


def render_ts(rows: list[Row]) -> str:
    reasons = sorted((r.name, r.note) for r in rows if r.cls == "desktop-only")
    out = [
        "// Generated from scripts/web_commands/*.tsv by `python3 scripts/web_commands.py`; do not edit.",
        "// scripts/check_contract.py fails when it is out of date.",
        "",
        "/** Commands that stay in the desktop app, with the reason shown on their greyed-out controls. */",
        "export const DESKTOP_ONLY_REASONS: Readonly<Record<string, string>> = {",
    ]
    out += [f"  {name}: {json.dumps(note, ensure_ascii=False)}," for name, note in reasons]
    out.append("};")
    return "\n".join(out) + "\n"


def main(argv: list[str]) -> int:
    rows, errors = load()
    if errors:
        for e in errors:
            print(f"error: {e}", file=sys.stderr)
        return 1
    if argv[:1] == ["--todo"]:
        only = argv[1] if len(argv) > 1 else None
        for chunk, what in CHUNKS.items():
            if only and chunk != only:
                continue
            todo = [r for r in rows if r.chunk == chunk and r.cls == "not-yet"]
            print(f"{chunk} ({what}): {len(todo)} not-yet")
            for r in todo:
                print(f"  {r.name}\t{r.level}\t{r.note}".rstrip())
        return 0
    if argv:
        print(__doc__, file=sys.stderr)
        return 2
    GENERATED.write_text(render_ts(rows))
    print(f"wrote {GENERATED.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
