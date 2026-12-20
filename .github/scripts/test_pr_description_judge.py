#!/usr/bin/env python3
"""Unit tests for `.github/scripts/pr_description_judge.py`."""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("pr_description_judge.py")
SPEC = importlib.util.spec_from_file_location("pr_description_judge", MODULE_PATH)
assert SPEC and SPEC.loader
JUDGE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = JUDGE
SPEC.loader.exec_module(JUDGE)


class TestPrDescriptionJudge(unittest.TestCase):
    def test_parse_json_response_plain(self) -> None:
        raw = '{"pass": true, "summary": "Looks good.", "violations": []}'
        parsed = JUDGE.parse_json_response(raw)
        self.assertTrue(parsed["pass"])
        self.assertEqual(parsed["summary"], "Looks good.")
        self.assertEqual(parsed["violations"], [])

    def test_parse_json_response_fenced(self) -> None:
        raw = (
            "```json\n"
            '{"pass": false, "summary": "Leads with internals.", '
            '"violations": [{"rule": "Lead with what users see", "quote": "At 163c3da...", "fix": "Show a BAML snippet first."}]}\n'
            "```"
        )
        parsed = JUDGE.parse_json_response(raw)
        self.assertFalse(parsed["pass"])
        self.assertEqual(len(parsed["violations"]), 1)
        self.assertEqual(parsed["violations"][0]["rule"], "Lead with what users see")

    def test_render_comment_advisory_failure(self) -> None:
        md = JUDGE.render_comment(
            content_hash="abcdef1234567890",
            lint_violations=[
                {"rule": "banned-words", "message": "Avoid `robust`.", "quote": "a robust fix"}
            ],
            llm_result={
                "pass": False,
                "summary": "Starts with compiler internals.",
                "violations": [
                    {
                        "rule": "Lead with what users see",
                        "quote": "lower_generic_bounds_fixpoint",
                        "fix": "Start section 1 with the BAML snippet and baml-cli error.",
                    }
                ],
            },
            llm_error=None,
            advisory=True,
            guide_url="https://example.com/guide",
        )
        self.assertIn("<!-- baml-pr-description-check -->", md)
        self.assertIn("<!-- pr-desc-hash:abcdef1234567890 -->", md)
        self.assertIn("advisory", md)
        self.assertIn("banned-words", md)
        self.assertIn("Lead with what users see", md)

    def test_render_comment_pass(self) -> None:
        md = JUDGE.render_comment(
            content_hash="abcdef1234567890",
            lint_violations=[],
            llm_result={"pass": True, "summary": "Clear user-visible before/after.", "violations": []},
            llm_error=None,
            advisory=True,
            guide_url="https://example.com/guide",
        )
        self.assertIn("PR description check passed", md)
        self.assertIn("Clear user-visible before/after.", md)


if __name__ == "__main__":
    unittest.main()
