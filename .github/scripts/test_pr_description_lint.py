#!/usr/bin/env python3
"""Unit tests for `.github/scripts/pr_description_lint.py`."""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("pr_description_lint.py")
SPEC = importlib.util.spec_from_file_location("pr_description_lint", MODULE_PATH)
assert SPEC and SPEC.loader
LINT = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = LINT
SPEC.loader.exec_module(LINT)


GOOD_COMPILER_PR = """## Why

You couldn't bound one type parameter by an associated type of another, and type
aliases couldn't take type parameters.

1. A bound can use another parameter's associated types (`W extends Writer<S.Action, S.State>`), in either parameter order.
2. `type` aliases can take type parameters: `type Message<T> = Response | T`.

Every program and result below is copied from a real run: before is `163c3dacca`, the
tip of `canary`, and after is this branch.

## 1. A bound can use another parameter's associated types

```baml
interface Session {
    type Action;
    type State;
}
```

- Before: `error[E0002]: unresolved type: S.Action`
- After: compiles, and `run(my_session, my_writer)` prints `"ok"`.

## Notes
- Non-generic type aliases are unaffected.
"""

GOOD_CRASH_TABLE_PR = """## Why

Running the compiled binary on x86-64 crashed with SIGSEGV on every invocation.

1. Running `baml-cli run --native` no longer segfaults on x86-64.

Every result below is copied from a real run: before is `314c30e828`, the tip of `canary`, and after is this branch.

## 1. Native binary no longer crashes

| build (x86-64, 200 runs) | pass | SIGSEGV |
|---|---|---|
| canary | 0 | 200 |
| this PR | 200 | 0 |
"""

GOOD_FLAKY_TEST_PR = """Stacked on #6100.

## Why

CI flaked in `Test_host_callable_late_finalization` under heavy CPU load.

1. `Test_host_callable_late_finalization` passes reliably under CPU load.

## 1. Stable callback finalization under CPU load

Before (CI, run 49113094434):
```
--- FAIL: Test_host_callable_late_finalization (5.14s)
    finalized callback identities = 47, want 48
```

After (local, same load): 0 failures in 100 runs.
"""


class TestPrDescriptionLint(unittest.TestCase):
    def test_good_compiler_pr_passes(self) -> None:
        violations = LINT.lint_pr(
            "feat(compiler): let type aliases take type parameters",
            GOOD_COMPILER_PR,
        )
        self.assertEqual(violations, [])

    def test_good_crash_table_pr_passes(self) -> None:
        violations = LINT.lint_pr(
            "fix(native): stop segfaulting when running compiled binaries on x86-64",
            GOOD_CRASH_TABLE_PR,
        )
        self.assertEqual(violations, [])

    def test_good_stacked_flaky_test_pr_passes(self) -> None:
        violations = LINT.lint_pr(
            "test(go): stop Test_host_callable_late_finalization from flaking under load",
            GOOD_FLAKY_TEST_PR,
        )
        self.assertEqual(violations, [])

    def test_cant_run_before_caveat_is_allowed(self) -> None:
        body = """## Why

The release workflow failed to publish when a tag already existed.

1. Re-running the release workflow succeeds idempotently.

Base commit is `314c30e828`. I couldn't run before locally because it requires release credentials.

## 1. Re-running publish skips existing tags

```bash
./scripts/check-tag.sh v0.99.0
```

- After: `tag v0.99.0 already published; skipping`
"""
        violations = LINT.lint_pr("ci(release): skip already-published tags instead of failing", body)
        self.assertEqual(violations, [])

    def test_banned_word_in_code_block_does_not_fail(self) -> None:
        body = GOOD_COMPILER_PR.replace(
            'prints `"ok"`.',
            'prints `"robust comprehensive seamless enhance leverage streamline"`.',
        )
        violations = LINT.lint_pr(
            "feat(compiler): let type aliases take type parameters",
            body,
        )
        self.assertEqual(violations, [])

    def test_banned_word_in_prose_fails(self) -> None:
        body = GOOD_COMPILER_PR.replace(
            "Non-generic type aliases are unaffected.",
            "This PR aims to provide a robust and seamless experience.",
        )
        violations = LINT.lint_pr(
            "feat(compiler): let type aliases take type parameters",
            body,
        )
        rules = [v.rule for v in violations]
        self.assertIn("banned-words", rules)
        self.assertGreaterEqual(rules.count("banned-words"), 3)

    def test_bad_title_fails(self) -> None:
        violations = LINT.lint_pr("Update compiler bounds", GOOD_COMPILER_PR)
        self.assertEqual([v.rule for v in violations], ["title-format"])

    def test_files_changed_heading_fails(self) -> None:
        body = GOOD_COMPILER_PR + "\n## Files changed\n- `crates/foo/src/lib.rs`\n"
        violations = LINT.lint_pr(
            "feat(compiler): let type aliases take type parameters",
            body,
        )
        self.assertEqual([v.rule for v in violations], ["no-files-changed-list"])

    def test_missing_before_after_and_why_fails(self) -> None:
        body = """## 1. Cross-parameter associated-type bounds

All five sites now go through `lower_generic_bounds_fixpoint`.
"""
        violations = LINT.lint_pr(
            "feat(compiler): let bounds use associated types",
            body,
        )
        rules = {v.rule for v in violations}
        self.assertIn("why-section", rules)
        self.assertIn("before-after", rules)
        self.assertIn("concrete-evidence", rules)
        self.assertIn("base-commit-named", rules)

    def test_unfilled_template_fails(self) -> None:
        template = (
            Path(__file__).resolve().parents[1]
            / "PULL_REQUEST_TEMPLATE"
            / "pull_request_template.md"
        ).read_text(encoding="utf-8")
        violations = LINT.lint_pr("feat(compiler): add something useful", template)
        rules = {v.rule for v in violations}
        self.assertIn("template-placeholder", rules)
        self.assertIn("numbered-outcome", rules)
        self.assertIn("before-after", rules)
        self.assertIn("concrete-evidence", rules)
        self.assertIn("base-commit-named", rules)


if __name__ == "__main__":
    unittest.main()
