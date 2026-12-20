<!--
Read .github/PR_DESCRIPTION_GUIDE.md before writing this PR.
Rule #1: Show what a user of BAML sees BEFORE this change and what they see AFTER it,
copied from real runs on the base commit and on this branch.
No "Files changed" lists, no "Verification" / "Tests run" lists (CI already runs
everything), no diff walkthroughs, no crate/function-first summaries.
-->

<!-- Stacked on #1234. (Delete this line if not stacked.) -->

## Why

<!-- 1-3 plain sentences: what a user couldn't do, or what went wrong for them. -->

1. <!-- Outcome 1, as a full sentence about what a user can now do or no longer hits. -->

Every program and result below is copied from a real run: before is `<base-sha>`, the
tip of `canary` (or the stacked base branch), and after is this branch.

## 1. <!-- Outcome 1 short title -->

```baml
```

- Before: <!-- exact output/error copied from running on the base commit -->
- After: <!-- exact output copied from running on this branch -->

## Notes

- <!-- Who is NOT affected. What breaks for existing code, with the new error text. -->
- <!-- What you left out on purpose, and why. -->
