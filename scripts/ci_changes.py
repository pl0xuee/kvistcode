#!/usr/bin/env python3
"""Decides whether a CI run needs the builds, tests and smokes, or only the quick checks (CI).

    ci_changes.py                 print `code=true` or `code=false` (for $GITHUB_OUTPUT), and why on stderr
    ci_changes.py --files a b ... the same decision for these changed paths (no GitHub, for a quick try)

Docs-only changes (Markdown files anywhere, docs/, the README's screenshots) need no build: the
quick checks (release notes, command contract, stale doc claims...) still run on every push.
Everything else runs it all, and so does anything this can't tell: a manual run, a new branch,
a list GitHub couldn't give or cut short, and any push to main while the version in Cargo.toml has
no tag yet. That last one keeps a docs push from skipping a release: the newest run on main is
the one that drafts it (see docs/RELEASING.md).

Reads GITHUB_EVENT_NAME, GITHUB_REPOSITORY, GITHUB_REF, BEFORE (the push's old head), BASE and
HEAD (a pull request's), and GH_TOKEN for `gh api`.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# GitHub's compare API lists at most this many files; a list this long may be cut short.
COMPARE_LIMIT = 300


def docs_only(path: str) -> bool:
    return path.endswith(".md") or path.startswith("docs/")


def needs_code(files: list[str]) -> bool:
    return any(not docs_only(f) for f in files)


def gh(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["gh", "api", *args], capture_output=True, text=True, timeout=60)


def changed_files(repo: str, base: str, head: str) -> list[str] | None:
    """The paths changed between two commits, or None when GitHub can't say (in full)."""
    r = gh(f"repos/{repo}/compare/{base}...{head}")
    if r.returncode != 0:
        return None
    try:
        files = [f["filename"] for f in json.loads(r.stdout).get("files", [])]
    except (ValueError, KeyError, TypeError):
        return None
    return None if len(files) >= COMPARE_LIMIT else files


def unreleased_version(repo: str) -> str | None:
    """The version in Cargo.toml when it has no tag yet (a release is due), else None."""
    m = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)
    if not m:
        return "unknown"
    tag = f"v{m.group(1)}"
    r = gh(f"repos/{repo}/git/ref/tags/{tag}", "--silent")
    return None if r.returncode == 0 else tag


def decide() -> tuple[bool, str]:
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if event == "push":
        base, head = os.environ.get("BEFORE", ""), os.environ.get("HEAD", "")
    elif event == "pull_request":
        base, head = os.environ.get("BASE", ""), os.environ.get("HEAD", "")
    else:
        return True, f"a {event or 'manual'} run runs everything"
    if not base or not head or set(base) == {"0"}:
        return True, "no earlier commit to compare with"
    if event == "push" and os.environ.get("GITHUB_REF") == "refs/heads/main":
        tag = unreleased_version(repo)
        if tag:
            return True, f"{tag} isn't released yet: this run may draft it"
    files = changed_files(repo, base, head)
    if files is None:
        return True, "GitHub couldn't list the changed files"
    if needs_code(files):
        return True, f"{len(files)} changed file(s), not only docs"
    return False, f"docs only: {', '.join(files) or 'no files'}"


def main() -> int:
    if sys.argv[1:2] == ["--files"]:
        code = needs_code(sys.argv[2:])
        why = "not only docs" if code else "docs only"
    else:
        try:
            code, why = decide()
        except Exception as e:  # noqa: BLE001 - not knowing means running everything
            code, why = True, f"couldn't tell ({e})"
    print(f"{'everything' if code else 'quick checks only'}: {why}", file=sys.stderr)
    print(f"code={'true' if code else 'false'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
