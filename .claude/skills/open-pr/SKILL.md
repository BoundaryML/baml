---
name: open-pr
description: Write and validate a BoundaryML/baml pull request description with real before/after user-visible output from the base commit and current branch before running `gh pr create` or `gh pr edit`.
---

# Open or Update a PR in `BoundaryML/baml`

Use this skill whenever creating or editing a pull request in this repository.

## 1. Read the guide first

Read `.github/PR_DESCRIPTION_GUIDE.md` in full. Every rule there applies.

Core rule: show **what a user of BAML sees before this change and what they see after it**, copied verbatim from real runs. A "user" is whoever meets the change (someone writing BAML, running the CLI, calling an SDK, or hitting a CI failure).

## 2. Identify the base commit

Determine the exact base commit SHA for the PR:
- Normal PR against `canary`:
  ```bash
  BASE_SHA=$(git merge-base HEAD origin/canary)
  SHORT_BASE=$(git rev-parse --short=10 "$BASE_SHA")
  ```
- Stacked PR on another branch `<parent>`:
  ```bash
  BASE_SHA=$(git merge-base HEAD "<parent>")
  SHORT_BASE=$(git rev-parse --short=10 "$BASE_SHA")
  ```

## 3. Capture real before/after output

Design 1–3 small programs, commands, or failing tests that show every user-visible outcome of your branch.

- **Before (`$BASE_SHA`)**: Run the exact repro against `$BASE_SHA` using a clean temporary worktree (so you don't disturb your branch):
  ```bash
  WT=$(mktemp -d)
  git worktree add --detach "$WT" "$BASE_SHA"
  # Run the exact command/program inside "$WT" and copy its real output.
  git worktree remove --force "$WT"
  ```
  If you genuinely cannot run "before" (for example, it requires a live external service or CI runner), say so plainly in the PR description and still capture real "after" output. **Never invent or guess output you didn't see.**
- **After (`HEAD`)**: Run the exact same repro on your current branch and copy the real output verbatim.
- If the change breaks existing code (e.g. a rename or stricter error), also run the old code on `HEAD` and copy the new error text.

## 4. Draft the PR title and body

- **Title**: `type(scope): <what users can now do or no longer hit>`
  - Good: `feat(compiler): let type aliases take type parameters`
  - Bad: `feat(compiler): add generic_alias axis and fixpoint bound lowerer`
- **Body structure**:
  1. Optional first line if stacked: `Stacked on #<number>.`
  2. `## Why` — 1–3 plain sentences, numbered outcomes, and the base commit line (`before is <short-sha>, the tip of canary, and after is this branch.`).
  3. `## 1. <Outcome>` (and `## 2.`, etc.) — start with the BAML program, command, or CI failure, followed by `- Before:` and `- After:` with verbatim copied output.
  4. `## Notes` — who is NOT affected, what breaks (with exact new error text), what you left out on purpose and why, and what any modified tests still catch.
- **Hard checks**:
  - Do not start section 1 with internal Rust function names or crate paths.
  - Do not include a "Files changed" or "Crates touched" list, or walk through the diff.
  - Keep any implementation note shorter than the before/after text (or omit it).
  - Avoid banned words in prose: `robust`, `comprehensive`, `seamless`, `enhance`, `leverage`, `streamline`, `"This PR aims to"`, `"ensures proper"`.

## 5. Validate locally before `gh pr create` / `gh pr edit`

Write the draft body to a temp file and run the linter:

```bash
python3 .github/scripts/pr_description_lint.py \
  --title "<your title>" \
  --body-file /tmp/pr-body.md \
  --base-sha "$BASE_SHA"
```

Fix every reported error before calling `gh pr create --title ... --body-file /tmp/pr-body.md` or `gh pr edit --title ... --body-file /tmp/pr-body.md`.
