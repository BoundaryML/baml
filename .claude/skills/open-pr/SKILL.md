---
name: open-pr
description: Write a BoundaryML/baml pull request description with real before/after user-visible output from the base commit and current branch before running `gh pr create` or `gh pr edit`.
---

# Open or Update a PR in `BoundaryML/baml`

Use this skill whenever creating or editing a pull request in this repository.

## 1. Read the guide first

Read `.github/PR_DESCRIPTION_GUIDE.md` in full. Every rule there applies.

Core rule: show **what a user of BAML sees before this change and what they see after it**, copied verbatim from real runs. A "user" is whoever meets the change (someone writing BAML, running the CLI, calling an SDK, or hitting a CI failure).

## 2. Identify the base commit

Always compare against the PR's **actual target branch** — the parent branch for a stacked PR, or `canary` for a normal PR. Fetch the target ref from the PR's target remote (`upstream` if working from a fork, otherwise `origin`) so `FETCH_HEAD` is up to date (fetching does not touch your working tree or trigger a rebuild):

```bash
git fetch "<remote>" "<target-branch>"
```

Then pick the baseline commit with developer speed in mind (rebuilding `baml_language` against a moved target tip can be expensive):

- **Default (fast, avoids unnecessary rebuilds):** use the merge-base with `FETCH_HEAD`:
  ```bash
  BASE_SHA=$(git merge-base HEAD FETCH_HEAD)
  SHORT_BASE=$(git rev-parse --short=10 "$BASE_SHA")
  ```
- **Compare against the remote target tip only when it's worth the rebuild cost** — for example, your branch is stale and recent commits on the target branch touch the same subsystem/crates, or your PR depends on/interacts with a recent change there:
  ```bash
  BASE_SHA=$(git rev-parse FETCH_HEAD)
  SHORT_BASE=$(git rev-parse --short=10 "$BASE_SHA")
  ```
  If you compare against a newer remote tip, make sure the difference you report comes from your branch rather than unrelated commits in between (rebase/merge first if they overlap).

Whatever commit you run `before` against, name that exact `$SHORT_BASE` honestly in the PR description (e.g. `before is <sha>, the base commit on canary` or `before is <sha>, the tip of <parent>`).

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
  2. `## Why` — 1–3 plain sentences, numbered outcomes, and the base commit line naming the exact baseline you ran against (e.g. `before is <short-sha>, the base commit on canary, and after is this branch.` — or name the stacked parent branch / remote tip if that is what you used).
  3. `## 1. <Outcome>` (and `## 2.`, etc.) — start with the BAML program, command, or CI failure, followed by `- Before:` and `- After:` with verbatim copied output.
  4. `## Notes` — who is NOT affected, what breaks (with exact new error text), what you left out on purpose and why, and what any modified tests still catch.
- **Hard rules check before opening/editing**:
  - Do not start section 1 with internal Rust function names or crate paths.
  - Do not include a "Files changed" or "Crates touched" list, or walk through the diff.
  - Do not include a "Verification" or "Tests run" list (CI already runs everything); only show test output when the test or CI failure itself is the user-visible outcome.
  - Keep any implementation note shorter than the before/after text (or omit it).
  - Avoid banned words in prose: `robust`, `comprehensive`, `seamless`, `enhance`, `leverage`, `streamline`, `"This PR aims to"`, `"ensures proper"`.
  - Keep facts apart from guesses ("this is an inference").
