Read [AGENTS.md](./AGENTS.md) for repository rules.

In particular, before running `gh pr create` or `gh pr edit`, follow [.github/PR_DESCRIPTION_GUIDE.md](./.github/PR_DESCRIPTION_GUIDE.md) and [.claude/skills/open-pr/SKILL.md](./.claude/skills/open-pr/SKILL.md), capture real before/after output against the base commit and your branch, and validate with `python3 .github/scripts/pr_description_lint.py`.
