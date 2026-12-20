#!/usr/bin/env python3
"""Flags type that drifts off the design tokens in apps/desktop and apps/remote.

The tokens live in apps/desktop/src/styles/tokens.css (both apps import it). This lists:

  * arbitrary font sizes, `text-[13.5px]`: use a type step (FONT_SIZE_TOKENS in
    apps/desktop/src/lib/utils.ts) unless the site is in ALLOWED_SIZES below;
  * Tailwind's own font sizes, `text-xs`, `text-sm`, `text-base`, ... and the removed `text-2xs`:
    their line-heights don't match the type steps;
  * relative leading, `leading-snug|relaxed|tight|normal|loose` or a bare number like `leading-[1.5]`:
    on px font sizes these give fractional line-heights (AGENTS.md: whole-pixel line-heights only);
  * a unitless `line-height` in CSS, for the same reason.

Comment lines are skipped, and `text-base` is the page colour (--color-base), not a size. CI runs it
with --strict, which exits 1 on any finding.

Usage: python3 scripts/check_tokens.py [--strict] [--list]
  --list   every finding with its line, instead of counts per file
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APPS = ("apps/desktop/src", "apps/remote/src")

# Arbitrary sizes that are deliberate, as (path relative to the repo, size) -> reason.
ALLOWED_SIZES: dict[tuple[str, str], str] = {
    ("apps/desktop/src/components/timeline/items.tsx", "14.5px"): "your message matches the replies (.prose-chat)",
    ("apps/desktop/src/views/Onboarding.tsx", "34px"): "the welcome screen's one hero line",
}

STOCK_SIZES = ("2xs", "xs", "sm", "base", "lg", "xl", "2xl", "3xl", "4xl", "5xl", "6xl", "7xl", "8xl", "9xl")
ARBITRARY_SIZE = re.compile(r"(?<![\w-])text-\[(\d+(?:\.\d+)?(?:px|rem|em))\]")
STOCK_SIZE = re.compile(r"(?<![\w-])text-(" + "|".join(STOCK_SIZES) + r")(?![\w-])")
COMMENT_LINE = re.compile(r"^\s*(?:\*|/\*|//|\{/\*)")
COLOR_TOKEN = re.compile(r"--color-([\w-]+)\s*:")
RELATIVE_LEADING = re.compile(r"(?<![\w-])leading-(snug|relaxed|tight|normal|loose|\[\d*\.?\d+\])(?![\w-])")
UNITLESS_LINE_HEIGHT = re.compile(r"line-height:\s*(\d*\.?\d+)\s*(?:;|!|\})")

# Files listed per rule in the summary (--list shows every line).
TOP_FILES = 12

RULES = {
    "arbitrary-size": "arbitrary font size: use a type step (text-micro … text-display)",
    "stock-size": "Tailwind font size: use a type step (text-micro … text-display)",
    "relative-leading": "relative leading: use a px line-height (leading-[20px]) or the step's own",
    "unitless-line-height": "unitless line-height in CSS: use px",
}


def font_size_tokens(root: Path) -> set[str]:
    src = (root / "apps/desktop/src/lib/utils.ts").read_text(encoding="utf-8")
    m = re.search(r"FONT_SIZE_TOKENS\s*=\s*\[([^\]]*)\]", src)
    return set(re.findall(r'"([\w-]+)"', m.group(1))) if m else set()


def color_tokens(root: Path) -> set[str]:
    """Colour names from the theme: `text-<name>` is a colour there (Tailwind picks the colour)."""
    path = root / "apps/desktop/src/styles/tokens.css"
    return set(COLOR_TOKEN.findall(path.read_text(encoding="utf-8"))) if path.is_file() else set()


def sources(root: Path):
    for app in APPS:
        base = root / app
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*")):
            if path.suffix not in (".ts", ".tsx", ".css") or not path.is_file():
                continue
            if ".test." in path.name or "node_modules" in path.parts:
                continue
            yield path


def scan(root: Path = ROOT) -> list[tuple[str, str, int, str]]:
    """Findings as (rule, path relative to root, line number, matched text)."""
    tokens = font_size_tokens(root)
    colors = color_tokens(root)
    out = []
    for path in sources(root):
        rel = path.relative_to(root).as_posix()
        for no, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if path.suffix == ".css":
                for m in UNITLESS_LINE_HEIGHT.finditer(line):
                    if float(m.group(1)) != 0:
                        out.append(("unitless-line-height", rel, no, m.group(0).rstrip(";}! ")))
                continue
            if COMMENT_LINE.match(line):
                continue
            for m in ARBITRARY_SIZE.finditer(line):
                if (rel, m.group(1)) not in ALLOWED_SIZES:
                    out.append(("arbitrary-size", rel, no, m.group(0)))
            for m in STOCK_SIZE.finditer(line):
                if m.group(1) not in tokens and m.group(1) not in colors:
                    out.append(("stock-size", rel, no, m.group(0)))
            for m in RELATIVE_LEADING.finditer(line):
                out.append(("relative-leading", rel, no, m.group(0)))
    return out


def main(argv: list[str]) -> int:
    strict = "--strict" in argv
    findings = scan()
    if "--list" in argv:
        for rule, rel, no, text in findings:
            print(f"{rel}:{no}: {text} ({rule})")
    else:
        for rule, what in RULES.items():
            hits = [f for f in findings if f[0] == rule]
            if not hits:
                continue
            per_file: dict[str, int] = {}
            for _, rel, _, _ in hits:
                per_file[rel] = per_file.get(rel, 0) + 1
            print(f"{len(hits)} × {what}")
            ranked = sorted(per_file.items(), key=lambda kv: (-kv[1], kv[0]))
            for rel, n in ranked[:TOP_FILES]:
                print(f"    {n:4}  {rel}")
            if len(ranked) > TOP_FILES:
                print(f"          … and {len(ranked) - TOP_FILES} more files")
    if not findings:
        print("Type follows the tokens.")
        return 0
    if strict:
        print(f"{len(findings)} finding(s). Run with --list for each line.", file=sys.stderr)
        return 1
    print(f"{len(findings)} finding(s) (warn mode: not failing). Run with --list for each line.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
