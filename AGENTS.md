# Repository Guide for Coding Agents

Read [CONTRIBUTING.md](./CONTRIBUTING.md) and [README-DEV.md](./README-DEV.md) for environment setup and test commands.

## Opening or Editing Pull Requests

Before running `gh pr create` or `gh pr edit`, you **must**:

1. Read [.github/PR_DESCRIPTION_GUIDE.md](./.github/PR_DESCRIPTION_GUIDE.md) and follow [.agents/skills/open-pr/SKILL.md](./.agents/skills/open-pr/SKILL.md).
2. Capture **real before/after output** by running the repro against the base commit (e.g. in a temporary `git worktree`) and against your branch. Never invent or paraphrase command output.
3. Lead with what a BAML user sees (a BAML snippet, CLI command, SDK call, or CI error), not internal Rust functions or crate names.
4. Keep the title user-facing (`type(scope): <what users can now do or no longer hit>`).
5. Do **not** include a "Verification" or "Tests run" section listing passing tests (CI already runs everything). Only show test output if the test or CI failure itself is the user-visible outcome (e.g. fixing a flaky test).
6. Self-check against all hard rules in `.github/PR_DESCRIPTION_GUIDE.md` before creating or editing the PR.

## Rust Changes (`baml_language/`)

- Run unit tests you add or touch (`cargo test --lib` in `baml_language/`).
- Format before committing:
  ```bash
  cargo fmt -- --config imports_granularity="Crate" --config group_imports="StdExternalCrate"
  ```
