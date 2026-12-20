#!/usr/bin/env python3
"""Tests for check_tokens.py: python3 scripts/check_tokens_test.py"""
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_tokens  # noqa: E402


class CheckTokensTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="check-tokens-", dir=os.environ.get("TMPDIR")))
        self.write(
            "apps/desktop/src/lib/utils.ts",
            'export const FONT_SIZE_TOKENS = ["micro", "caption", "body"];\n',
        )

    def tearDown(self):
        shutil.rmtree(self.root, ignore_errors=True)

    def write(self, rel: str, text: str) -> None:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def rules(self) -> list[tuple[str, str]]:
        return [(rule, text) for rule, _, _, text in check_tokens.scan(self.root)]

    def test_flags_each_kind_of_drift(self):
        self.write(
            "apps/desktop/src/components/A.tsx",
            '<p className="text-[13.5px] leading-snug sm:text-xs text-body text-muted" />\n<pre className="leading-[1.55]" />\n',
        )
        self.write("apps/remote/src/styles.css", "p { line-height: 1.45; }\nq { line-height: 20px; }\n")
        self.assertEqual(
            sorted(self.rules()),
            [
                ("arbitrary-size", "text-[13.5px]"),
                ("relative-leading", "leading-[1.55]"),
                ("relative-leading", "leading-snug"),
                ("stock-size", "text-xs"),
                ("unitless-line-height", "line-height: 1.45"),
            ],
        )

    def test_leaves_tokens_colours_and_px_leading_alone(self):
        self.write(
            "apps/desktop/src/components/B.tsx",
            '<p className="text-caption leading-[18px] text-warn-solid-fg leading-none text-[var(--x)] hover:text-fg" />\n',
        )
        self.write("apps/desktop/src/styles/x.css", "a { line-height: 0; }\nb { line-height: 22px; }\n")
        self.assertEqual(self.rules(), [])

    def test_skips_tests_and_honours_the_allowlist(self):
        self.write("apps/desktop/src/lib/c.test.ts", 'cn("text-[12.5px]", "text-xs")\n')
        self.write("apps/remote/src/D.tsx", '<b className="text-[10px]" />\n')
        allowed = dict(check_tokens.ALLOWED_SIZES)
        check_tokens.ALLOWED_SIZES[("apps/remote/src/D.tsx", "10px")] = "test"
        try:
            self.assertEqual(self.rules(), [])
        finally:
            check_tokens.ALLOWED_SIZES.clear()
            check_tokens.ALLOWED_SIZES.update(allowed)

    def test_tokens_come_from_font_size_tokens(self):
        self.write("apps/desktop/src/E.tsx", '<i className="text-base" />\n')
        self.assertEqual(self.rules(), [("stock-size", "text-base")])
        self.write("apps/desktop/src/lib/utils.ts", 'export const FONT_SIZE_TOKENS = ["base"];\n')
        self.assertEqual(self.rules(), [])

    def test_a_colour_named_like_a_size_is_a_colour(self):
        # `text-base` is the page colour once the theme has --color-base; Tailwind emits the colour.
        self.write("apps/desktop/src/F.tsx", '<i className="bg-ok text-base" /><b className="text-sm" />\n')
        self.assertEqual(self.rules(), [("stock-size", "text-base"), ("stock-size", "text-sm")])
        self.write("apps/desktop/src/styles/tokens.css", "@theme inline {\n  --color-base: var(--bg-0);\n}\n")
        self.assertEqual(self.rules(), [("stock-size", "text-sm")])

    def test_skips_comment_lines(self):
        self.write(
            "apps/desktop/src/lib/g.ts",
            "/**\n * flags text-xs and text-[13.5px]\n */\n// leading-snug\nconst a = 1; // text-sm\n",
        )
        self.write("apps/desktop/src/H.tsx", "{/* text-xs here */}\n<i className=\"leading-snug\" />\n")
        # A trailing comment still counts: only whole comment lines are skipped.
        self.assertEqual(sorted(self.rules()), [("relative-leading", "leading-snug"), ("stock-size", "text-sm")])

    def test_the_repo_scans(self):
        # The real tree parses without errors (CI runs the script itself with --strict).
        self.assertIsInstance(check_tokens.scan(), list)
        self.assertTrue(check_tokens.font_size_tokens(check_tokens.ROOT))


if __name__ == "__main__":
    unittest.main()
