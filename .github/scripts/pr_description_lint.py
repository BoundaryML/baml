#!/usr/bin/env python3
"""Deterministic linter for BoundaryML/baml pull request titles and descriptions.

Enforces the mechanically verifiable rules from `.github/PR_DESCRIPTION_GUIDE.md`:
  - Conventional title format (`type(scope): ...`)
  - Required `## Why` section and numbered outcome section (`## 1. ...`)
  - Before/after user-visible evidence (prose markers or comparison table) + code/table block
  - Base commit SHA named (or `Stacked on #N`)
  - No banned buzzwords in prose (code spans/blocks are ignored)
  - No `Files changed` / `Crates touched` headings
  - No leftover template placeholders

Pure Python standard library so it runs locally and in CI with zero setup.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import asdict, dataclass
from pathlib import Path

TITLE_RE = re.compile(
    r"^(feat|fix|perf|refactor|docs|test|chore|ci|build|revert)"
    r"(\([a-zA-Z0-9_,/*.-]+\))?!?: \S.{5,}$"
)

BANNED_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("robust", re.compile(r"\brobust\b", re.IGNORECASE)),
    ("comprehensive", re.compile(r"\bcomprehensive\b", re.IGNORECASE)),
    ("seamless", re.compile(r"\bseamless(?:ly)?\b", re.IGNORECASE)),
    ("enhance", re.compile(r"\benhanc(?:e|ed|es|ing|ement|ements)\b", re.IGNORECASE)),
    ("leverage", re.compile(r"\bleverag(?:e|ed|es|ing)\b", re.IGNORECASE)),
    ("streamline", re.compile(r"\bstreamlin(?:e|ed|es|ing)\b", re.IGNORECASE)),
    ("This PR aims to", re.compile(r"\bthis\s+pr\s+aims\s+to\b", re.IGNORECASE)),
    ("ensures proper", re.compile(r"\bensures\s+proper\b", re.IGNORECASE)),
]

HTML_COMMENT_RE = re.compile(r"<!--.*?-->", re.DOTALL)
FENCED_BLOCK_RE = re.compile(
    r"(?m)^[ \t]*(`{3,}|~{3,})[^\n]*\n.*?\n[ \t]*\1[ \t]*$", re.DOTALL
)
INLINE_CODE_RE = re.compile(r"`[^`\n]+`")

WHY_HEADING_RE = re.compile(r"(?im)^##[ \t]+why[ \t]*$")
OUTCOME_HEADING_RE = re.compile(r"(?m)^##[ \t]+1\.[ \t]+\S+")

FORBIDDEN_HEADING_RE = re.compile(
    r"(?im)^#{1,4}[ \t]+(files\s+changed|changed\s+files|crates\s+(touched|changed|modified)|modified\s+files)\b.*$"
)

BEFORE_MARKER_RE = re.compile(
    r"(?im)(?:^[-*][ \t]+|\*\*|^)(?:before)\b[ \t]*[:(][ \t]*\S"
    r"|(?:^[-*][ \t]+|\*\*|^)(?:before)\b[ \t]*[:(][ \t]*\n+[ \t]*(?:```|~~~)"
    r"|\*\*[ \t]*before[ \t]*\*\*"
)
AFTER_MARKER_RE = re.compile(
    r"(?im)(?:^[-*][ \t]+|\*\*|^)(?:after)\b[ \t]*[:(][ \t]*\S"
    r"|(?:^[-*][ \t]+|\*\*|^)(?:after)\b[ \t]*[:(][ \t]*\n+[ \t]*(?:```|~~~)"
    r"|\*\*[ \t]*after[ \t]*\*\*"
)
CANT_RUN_BEFORE_RE = re.compile(
    r"(?i)\b(?:couldn'?t|could\s+not|cannot|can'?t|unable\s+to)\s+run\b.*\bbefore\b"
    r"|\bbefore\b.*\b(?:couldn'?t|could\s+not|cannot|can'?t|unable\s+to)\s+be\s+run\b"
)

MARKDOWN_TABLE_RE = re.compile(
    r"(?m)^\|.+\|\s*\n\|[\s:-]+(?:\|[\s:-]+)+\|\s*\n\|.+\|"
)
TABLE_BEFORE_ROW_RE = re.compile(r"(?im)^\|\s*(?:`?canary`?|before|base|main)\b")
TABLE_AFTER_ROW_RE = re.compile(r"(?im)^\|\s*(?:this\s+(?:pr|branch)|after|head)\b")

# Commit SHA mention: 7-40 lowercase/uppercase hex chars, either backticked or standalone
# containing at least one digit (avoids ordinary English words like "deadbeef" edge cases
# while matching real git short/full SHAs like 163c3dacca or 314c30e828).
SHA_RE = re.compile(r"(?<![a-zA-Z0-9_/])`?([0-9a-f]{7,40})`?(?![a-zA-Z0-9_])")
STACKED_RE = re.compile(r"(?im)\bstacked\s+on\s+#\d+\b")

PLACEHOLDER_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("<base-sha>", re.compile(r"<base-sha>|<sha>", re.IGNORECASE)),
    ("<Outcome ...>", re.compile(r"<Outcome\s+\d", re.IGNORECASE)),
    ("<what happened, copied>", re.compile(r"<what happens?[^>]*copied>", re.IGNORECASE)),
    ("<The program / command.>", re.compile(r"<The program / command\.?>", re.IGNORECASE)),
    ("[the exact compiler error...]", re.compile(r"\[the exact compiler error", re.IGNORECASE)),
    ("TBD / TODO placeholder", re.compile(r"(?m)^[-*\s]*(?:TBD|TODO)\b")),
]


@dataclass
class Violation:
    rule: str
    message: str
    quote: str = ""


def strip_html_comments(text: str) -> str:
    return HTML_COMMENT_RE.sub("", text)


def strip_code(text: str) -> str:
    no_fences = FENCED_BLOCK_RE.sub("\n", text)
    return INLINE_CODE_RE.sub("", no_fences)


def extract_why_body(body_no_comments: str) -> str | None:
    match = WHY_HEADING_RE.search(body_no_comments)
    if not match:
        return None
    rest = body_no_comments[match.end() :]
    next_heading = re.search(r"(?m)^##\s+", rest)
    section = rest[: next_heading.start()] if next_heading else rest
    return section.strip()


def has_base_sha_mention(body_no_comments: str) -> bool:
    for match in SHA_RE.finditer(body_no_comments):
        candidate = match.group(1)
        # Require at least one digit so 7+ letter hex-only words ("decaded", "facade") don't match.
        if any(ch.isdigit() for ch in candidate):
            return True
    return False


def lint_pr(
    title: str,
    body: str,
    *,
    require_base_sha: bool = True,
) -> list[Violation]:
    violations: list[Violation] = []
    title = title.strip()
    body_clean = strip_html_comments(body or "").strip()
    prose = strip_code(body_clean)

    # 1. Title format
    if not TITLE_RE.match(title):
        violations.append(
            Violation(
                rule="title-format",
                message=(
                    "Title must follow `type(scope): <what users can now do or no longer hit>` "
                    "(e.g. `feat(compiler): let type aliases take type parameters`)."
                ),
                quote=title,
            )
        )

    # 2. Banned buzzwords in title and non-code prose
    for label, pattern in BANNED_PATTERNS:
        m = pattern.search(title)
        if m:
            violations.append(
                Violation(
                    rule="banned-words",
                    message=f"Avoid buzzword `{label}` in the PR title; use plain English.",
                    quote=title,
                )
            )
        m_body = pattern.search(prose)
        if m_body:
            start = max(0, m_body.start() - 30)
            end = min(len(prose), m_body.end() + 30)
            snippet = " ".join(prose[start:end].split())
            violations.append(
                Violation(
                    rule="banned-words",
                    message=f"Avoid buzzword `{label}` in the PR description; use plain English.",
                    quote=snippet,
                )
            )

    # 3. Template placeholders left behind (check body_clean so `<base-sha>` in backticks is caught)
    for label, pattern in PLACEHOLDER_PATTERNS:
        m = pattern.search(body_clean)
        if m:
            violations.append(
                Violation(
                    rule="template-placeholder",
                    message=f"Remove leftover template placeholder `{label}`.",
                    quote=m.group(0),
                )
            )

    # 4. Forbidden diff-walkthrough headings
    for m in FORBIDDEN_HEADING_RE.finditer(prose):
        violations.append(
            Violation(
                rule="no-files-changed-list",
                message="Do not include a `Files changed` or `Crates touched` list; reviewers can read the diff.",
                quote=m.group(0).strip(),
            )
        )

    # 5. Required `## Why` section
    why_body = extract_why_body(body_clean)
    if why_body is None or len(why_body) < 15:
        violations.append(
            Violation(
                rule="why-section",
                message="Include a `## Why` section explaining in 1-3 plain sentences what a user couldn't do or what went wrong.",
            )
        )

    # 6. Numbered outcome section (`## 1. ...`)
    if not OUTCOME_HEADING_RE.search(body_clean):
        violations.append(
            Violation(
                rule="numbered-outcome",
                message="Include at least one numbered outcome section (`## 1. <short user-visible outcome>`).",
            )
        )

    # 7. Before and after output (search body_clean so fenced blocks right after `Before:` match)
    has_before = bool(BEFORE_MARKER_RE.search(body_clean)) or bool(CANT_RUN_BEFORE_RE.search(prose))
    has_after = bool(AFTER_MARKER_RE.search(body_clean))
    has_comparison_table = bool(
        MARKDOWN_TABLE_RE.search(body_clean)
        and TABLE_BEFORE_ROW_RE.search(body_clean)
        and TABLE_AFTER_ROW_RE.search(body_clean)
    )
    if not ((has_before and has_after) or has_comparison_table):
        missing = []
        if not has_before:
            missing.append("Before")
        if not has_after:
            missing.append("After")
        violations.append(
            Violation(
                rule="before-after",
                message=(
                    f"Missing {' and '.join(missing)} output. Show what a user saw before "
                    "(or state plainly why before couldn't be run) and what they see after."
                ),
            )
        )

    # 8. Concrete program, command, error output, or comparison table
    has_code_block = bool(FENCED_BLOCK_RE.search(body_clean))
    has_table = bool(MARKDOWN_TABLE_RE.search(body_clean))
    if not (has_code_block or has_table):
        violations.append(
            Violation(
                rule="concrete-evidence",
                message=(
                    "Include at least one fenced code block (a BAML snippet, CLI command, "
                    "or copied output/error) or a before/after table."
                ),
            )
        )

    # 9. Base commit SHA named
    if require_base_sha and not (
        has_base_sha_mention(body_clean) or STACKED_RE.search(prose)
    ):
        violations.append(
            Violation(
                rule="base-commit-named",
                message=(
                    "Name the base commit SHA you ran `before` against "
                    "(e.g. `before is \\`<sha>\\`, the tip of \\`canary\\`, and after is this branch.`)."
                ),
            )
        )

    return violations


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Lint a BAML PR title and description against .github/PR_DESCRIPTION_GUIDE.md"
    )
    parser.add_argument("--title", help="PR title string")
    parser.add_argument("--title-file", type=Path, help="File containing the PR title")
    parser.add_argument("--body", help="PR body string")
    parser.add_argument("--body-file", type=Path, help="File containing the PR body")
    parser.add_argument(
        "--base-sha",
        help="Optional PR base commit SHA (accepted for compatibility; printed in hints)",
    )
    parser.add_argument(
        "--skip-base-sha-check",
        action="store_true",
        help="Do not require a base commit SHA in the description",
    )
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    args = parser.parse_args(argv)

    title = args.title
    if args.title_file is not None:
        title = args.title_file.read_text(encoding="utf-8")
    if title is None:
        parser.error("Provide --title or --title-file")

    body = args.body
    if args.body_file is not None:
        body = args.body_file.read_text(encoding="utf-8")
    if body is None:
        parser.error("Provide --body or --body-file")

    violations = lint_pr(
        title,
        body,
        require_base_sha=not args.skip_base_sha_check,
    )

    if args.json:
        print(
            json.dumps(
                {"pass": len(violations) == 0, "violations": [asdict(v) for v in violations]},
                indent=2,
            )
        )
    else:
        if not violations:
            print("PASS: PR title and description satisfy deterministic checks.")
        else:
            print(f"FAIL: {len(violations)} deterministic check(s) failed:")
            for v in violations:
                quote_part = f" (found: {v.quote!r})" if v.quote else ""
                print(f"  - [{v.rule}] {v.message}{quote_part}")

    return 0 if not violations else 1


if __name__ == "__main__":
    sys.exit(main())
