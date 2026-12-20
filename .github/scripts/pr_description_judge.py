#!/usr/bin/env python3
"""PR description judge for BoundaryML/baml.

Runs the deterministic linter (`pr_description_lint.py`) and an LLM semantic review
against `.github/PR_DESCRIPTION_GUIDE.md`, then emits structured JSON and a sticky
PR comment body.

Pure Python standard library so it runs in GitHub Actions with zero pip installs.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import re
import sys
import urllib.error
import urllib.request
from dataclasses import asdict
from pathlib import Path
from typing import Any

COMMENT_MARKER = "<!-- baml-pr-description-check -->"
DEFAULT_ANTHROPIC_MODEL = "claude-sonnet-4-6"
DEFAULT_OPENAI_MODEL = "gpt-4.1"


def load_lint_module() -> Any:
    lint_path = Path(__file__).with_name("pr_description_lint.py")
    spec = importlib.util.spec_from_file_location("pr_description_lint", lint_path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


def compute_content_hash(title: str, body: str) -> str:
    payload = f"{title.strip()}\n---\n{(body or '').strip()}".encode("utf-8")
    return hashlib.sha256(payload).hexdigest()[:16]


def build_judge_prompts(
    guide_text: str,
    title: str,
    body: str,
    changed_files: list[str],
) -> tuple[str, str]:
    system_prompt = (
        "You are a strict, fair PR description reviewer for the BoundaryML/baml repository.\n"
        "Grade the PR title and description against the repository's PR description guide.\n"
        "Focus ONLY on the semantic rules in the guide:\n"
        "1. User-first framing: Does the PR lead with what a BAML user sees (a BAML program, "
        "CLI command, SDK call, error message, or CI failure) instead of internal functions, "
        "structs, or crate names?\n"
        "2. Real before/after evidence: Do the before and after sections show concrete copied "
        "output (or plainly state why before couldn't be run while still showing real after "
        "output), rather than vague summaries like 'it failed before, now it works'?\n"
        "3. Title describes a user outcome (`type(scope): <what users can now do or no longer hit>`), "
        "not internal implementation symbols.\n"
        "4. No diff walkthrough and length test: Implementation detail must stay secondary and "
        "shorter than the before/after text (or omitted completely).\n"
        "5. Changed tests: If test files were modified to fix flakiness or weaken/change assertions, "
        "does the PR explain what those tests still catch?\n"
        "6. Plain English, short sentences, keeping facts apart from guesses.\n\n"
        "Do NOT ask for test-runner verification logs or 'Not run in CI' checklists.\n"
        "Be pragmatic for pure CI/infra/docs/chore PRs: the 'user' is a contributor or CI runner, "
        "so a CLI/workflow command or CI failure before/after is completely valid.\n"
        "Return ONLY valid JSON matching this schema (no markdown fences, no extra prose):\n"
        '{\n'
        '  "pass": true | false,\n'
        '  "summary": "One plain sentence summarizing the verdict.",\n'
        '  "violations": [\n'
        '    {\n'
        '      "rule": "Short rule name",\n'
        '      "quote": "Short verbatim excerpt from title or body (or empty string)",\n'
        '      "fix": "Concrete, actionable fix in 1-2 plain sentences"\n'
        '    }\n'
        '  ]\n'
        '}\n'
        "Only fail (`pass: false`) for real, clear violations of the guide — never nitpick."
    )

    files_preview = "\n".join(f"- {f}" for f in changed_files[:80])
    if len(changed_files) > 80:
        files_preview += f"\n- ... ({len(changed_files) - 80} more files)"

    user_prompt = (
        "=== PR DESCRIPTION GUIDE ===\n"
        f"{guide_text.strip()}\n\n"
        "=== PR TITLE ===\n"
        f"{title.strip()}\n\n"
        "=== PR BODY ===\n"
        f"{(body or '').strip()}\n\n"
        "=== CHANGED FILES (for context only; PR should NOT list them) ===\n"
        f"{files_preview or '(none provided)'}\n"
    )
    return system_prompt, user_prompt


def parse_json_response(raw_text: str) -> dict[str, Any]:
    text = raw_text.strip()
    fence_match = re.search(r"```(?:json)?\s*(\{.*\})\s*```", text, re.DOTALL)
    if fence_match:
        text = fence_match.group(1)
    else:
        brace_start = text.find("{")
        brace_end = text.rfind("}")
        if brace_start != -1 and brace_end != -1 and brace_end > brace_start:
            text = text[brace_start : brace_end + 1]

    data = json.loads(text)
    if not isinstance(data, dict) or "pass" not in data:
        raise ValueError(f"Unexpected judge JSON shape: {data!r}")
    violations = data.get("violations") or []
    normalized = []
    for item in violations:
        if isinstance(item, dict):
            normalized.append(
                {
                    "rule": str(item.get("rule", "guide-rule")),
                    "quote": str(item.get("quote", "")),
                    "fix": str(item.get("fix", "")),
                }
            )
    return {
        "pass": bool(data["pass"]) and len(normalized) == 0,
        "summary": str(data.get("summary", "")),
        "violations": normalized,
    }


def call_anthropic(
    api_key: str, model: str, system_prompt: str, user_prompt: str, timeout: int = 45
) -> dict[str, Any]:
    payload = json.dumps(
        {
            "model": model,
            "max_tokens": 1024,
            "temperature": 0,
            "system": system_prompt,
            "messages": [{"role": "user", "content": user_prompt}],
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        "https://api.anthropic.com/v1/messages",
        data=payload,
        headers={
            "x-api-key": api_key,
            "anthropic-version": "2023-06-01",
            "content-type": "application/json",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        body = json.loads(resp.read().decode("utf-8"))
    parts = [
        block.get("text", "")
        for block in body.get("content", [])
        if block.get("type") == "text"
    ]
    return parse_json_response("\n".join(parts))


def call_openai(
    api_key: str, model: str, system_prompt: str, user_prompt: str, timeout: int = 45
) -> dict[str, Any]:
    payload = json.dumps(
        {
            "model": model,
            "temperature": 0,
            "response_format": {"type": "json_object"},
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_prompt},
            ],
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        "https://api.openai.com/v1/chat/completions",
        data=payload,
        headers={
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        body = json.loads(resp.read().decode("utf-8"))
    content = body["choices"][0]["message"]["content"]
    return parse_json_response(content)


def run_llm_judge(
    guide_text: str,
    title: str,
    body: str,
    changed_files: list[str],
) -> tuple[dict[str, Any] | None, str | None]:
    system_prompt, user_prompt = build_judge_prompts(
        guide_text, title, body, changed_files
    )

    anthropic_key = os.environ.get("ANTHROPIC_API_KEY", "").strip()
    openai_key = os.environ.get("OPENAI_API_KEY", "").strip()
    anthropic_model = os.environ.get("PR_JUDGE_ANTHROPIC_MODEL", DEFAULT_ANTHROPIC_MODEL)
    openai_model = os.environ.get("PR_JUDGE_OPENAI_MODEL", DEFAULT_OPENAI_MODEL)

    errors: list[str] = []
    if anthropic_key:
        try:
            return (
                call_anthropic(anthropic_key, anthropic_model, system_prompt, user_prompt),
                None,
            )
        except (urllib.error.URLError, urllib.error.HTTPError, ValueError, KeyError, OSError) as exc:
            errors.append(f"Anthropic ({anthropic_model}): {exc}")

    if openai_key:
        try:
            return (
                call_openai(openai_key, openai_model, system_prompt, user_prompt),
                None,
            )
        except (urllib.error.URLError, urllib.error.HTTPError, ValueError, KeyError, OSError) as exc:
            errors.append(f"OpenAI ({openai_model}): {exc}")

    if not anthropic_key and not openai_key:
        return None, "Neither ANTHROPIC_API_KEY nor OPENAI_API_KEY is set; skipped semantic review."
    return None, "Semantic review unavailable (" + "; ".join(errors) + ")."


def render_comment(
    *,
    content_hash: str,
    lint_violations: list[dict[str, Any]],
    llm_result: dict[str, Any] | None,
    llm_error: str | None,
    advisory: bool,
    guide_url: str,
) -> str:
    llm_violations = (llm_result or {}).get("violations") or []
    passed = len(lint_violations) == 0 and len(llm_violations) == 0
    status_tag = "pass" if passed else "fail"

    lines: list[str] = [
        COMMENT_MARKER,
        f"<!-- pr-desc-hash:{content_hash} -->",
        f"<!-- pr-desc-status:{status_tag} -->",
    ]

    if passed:
        lines.append("### PR description check passed")
        if llm_result and llm_result.get("summary"):
            lines.append("")
            lines.append(llm_result["summary"])
        if llm_error:
            lines.append("")
            lines.append(f"> Note: {llm_error}")
        return "\n".join(lines) + "\n"

    heading = (
        "### PR description feedback (advisory — Week 1 rollout)"
        if advisory
        else "### PR description check failed"
    )
    lines.append(heading)
    lines.append("")
    if advisory:
        lines.append(
            f"This check is currently **non-blocking** while we tune it against "
            f"[`.github/PR_DESCRIPTION_GUIDE.md`]({guide_url}). "
            "Edit the PR title or description and this comment will update automatically."
        )
    else:
        lines.append(
            f"Please update the PR title or description to follow "
            f"[`.github/PR_DESCRIPTION_GUIDE.md`]({guide_url}). "
            "Editing the PR automatically re-runs this check."
        )

    if lint_violations:
        lines.append("")
        lines.append("#### Structure & style checks")
        for v in lint_violations:
            quote = f" (`{v['quote']}`)" if v.get("quote") else ""
            lines.append(f"- **`{v['rule']}`**: {v['message']}{quote}")

    if llm_violations:
        lines.append("")
        lines.append("#### Content review")
        if llm_result and llm_result.get("summary"):
            lines.append(f"_{llm_result['summary']}_")
            lines.append("")
        for v in llm_violations:
            quote = f"\n  > {v['quote']}" if v.get("quote") else ""
            lines.append(f"- **{v['rule']}**: {v['fix']}{quote}")

    if llm_error:
        lines.append("")
        lines.append(f"> Note: {llm_error}")

    lines.append("")
    lines.append(
        "_Maintainers can add the `pr-desc:waive` label to skip this check on exceptional PRs._"
    )
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Run deterministic + LLM PR description checks for BoundaryML/baml"
    )
    parser.add_argument("--title-file", type=Path, required=True)
    parser.add_argument("--body-file", type=Path, required=True)
    parser.add_argument(
        "--guide-file",
        type=Path,
        default=Path(".github/PR_DESCRIPTION_GUIDE.md"),
    )
    parser.add_argument("--changed-files-file", type=Path)
    parser.add_argument("--json-out", type=Path)
    parser.add_argument("--comment-out", type=Path)
    parser.add_argument("--advisory", action="store_true")
    parser.add_argument("--skip-llm", action="store_true")
    parser.add_argument(
        "--guide-url",
        default="https://github.com/BoundaryML/baml/blob/canary/.github/PR_DESCRIPTION_GUIDE.md",
    )
    args = parser.parse_args(argv)

    title = args.title_file.read_text(encoding="utf-8")
    body = args.body_file.read_text(encoding="utf-8")
    guide_text = args.guide_file.read_text(encoding="utf-8")

    changed_files: list[str] = []
    if args.changed_files_file and args.changed_files_file.exists():
        changed_files = [
            line.strip()
            for line in args.changed_files_file.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]

    lint_mod = load_lint_module()
    lint_violations = [asdict(v) for v in lint_mod.lint_pr(title, body)]

    llm_result: dict[str, Any] | None = None
    llm_error: str | None = None
    if not args.skip_llm:
        llm_result, llm_error = run_llm_judge(guide_text, title, body, changed_files)

    content_hash = compute_content_hash(title, body)
    llm_violations = (llm_result or {}).get("violations") or []
    passed = len(lint_violations) == 0 and len(llm_violations) == 0

    comment_md = render_comment(
        content_hash=content_hash,
        lint_violations=lint_violations,
        llm_result=llm_result,
        llm_error=llm_error,
        advisory=args.advisory,
        guide_url=args.guide_url,
    )

    result_payload = {
        "pass": passed,
        "advisory": args.advisory,
        "content_hash": content_hash,
        "lint_violations": lint_violations,
        "llm_result": llm_result,
        "llm_error": llm_error,
    }

    if args.json_out:
        args.json_out.write_text(json.dumps(result_payload, indent=2), encoding="utf-8")
    if args.comment_out:
        args.comment_out.write_text(comment_md, encoding="utf-8")

    print(json.dumps(result_payload, indent=2))
    if args.advisory:
        return 0
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
