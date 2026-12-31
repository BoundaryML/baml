# Preparing a BAML Language Canary Changelog

Prepare a new canary release blog post and its companion internal contributor follow-up checklist in `typescript2/app-website/blog-releases/`:

- Release post: `typescript2/app-website/blog-releases/<YYYY-MM-DD>-baml-<version>.md`
- Internal follow-up checklist: `typescript2/app-website/blog-releases/<YYYY-MM-DD>-baml-<version>.todo.md`

## 1. Pin the release boundary

Determine the latest canary release that went out by checking:

- `https://pkg.boundaryml.com/manifest/v1/canary.json` (and `https://pkg.boundaryml.com/manifest/v1/wrapper.json` / `https://pkg.boundaryml.com/manifest/v1/version/<version>.json`)
- `baml_language/release.toml` (`[release].canary_version`) and `baml_language/wrapper/baml.toml` (`[package].version`)
- Canary release git tags of the form `baml-language-<major>.<minor>.<patch>` (distinct from `baml-language-*-nightly.*`, `baml-language-source-*`, and `baml-wrapper-*` tags)

When explicit lower or upper tags or commit IDs are supplied, use those references. Otherwise, use the latest released canary's `baml-language-a.b.c` tag as `LOWER_REF` and `origin/main` as `UPPER_REF` so the changelog covers all changes introduced between the previous canary release and the new one:

```sh
git fetch origin --tags
git fetch origin main:refs/remotes/origin/main
LOWER_SHA=$(git rev-parse --verify "${LOWER_REF}^{commit}")
UPPER_SHA=$(git rev-parse --verify "${UPPER_REF}^{commit}")
git log --reverse --format='%H %s' "${LOWER_SHA}..${UPPER_SHA}"
# Supplemental view; retain the full inventory above for classification and followups:
git log --reverse --format='%H %s' "${LOWER_SHA}..${UPPER_SHA}" -- baml_language/
```

Resolve the references to commit SHAs once, record them, and reuse those fixed SHAs for the inventory, changelog, and follow-up checklist so the release boundary cannot move during preparation.

## 2. Filter, summarize, and classify changes

Use temporary working files (do not commit them) to keep each pass auditable:

1. **Exclude PRs with no user-visible effect.**
   - Omit PRs that only refactor BAML internals or change internal-only CI/dev workflows.
   - Inspect the shipped effect before excluding a workflow, build, or packaging change. A build-only diff can fix an installed SDK, wrapper, installer, or other shipped artifact even when it does not touch `baml_language/`.
   - Review all user-facing surfaces outside `baml_language/`, including editor/grammar packages (`typescript2/app-vscode-ext/`, `typescript2/pkg-grammar*`), developer docs (`typescript2/app-developer-docs/`), packaging and installers (`packaging/`, `scripts/`), and wrapper updates (`baml_language/wrapper/` — note whether a `baml-wrapper-<version>` bump ships with the release).
   - Exclude any lingering BAML v0-only maintenance PRs or v0-only references (BAML v0 lives in `BoundaryML/baml0`; only `RELEASING.v0.md` and historical tags remain in this repository).
   - Write the retained PR list to a working file `step1b-prs-only-user-visible.md`.

2. **Document user-facing changes present at `UPPER_SHA`.**
   - For each retained PR, explain what changed from the user's point of view. Write short sentences that each make one point. If a sentence needs several commas or a parenthetical, split it up.
   - Inspect merged diffs when the PR title or description is insufficient, especially for broad PRs with several public surfaces.
   - Check every proposed entry against the net result at `UPPER_SHA`. Remove changes that were reverted, superseded, or removed before that boundary. Verify final API names, return types, CLI flags, configuration keys, and generated imports rather than copying an intermediate PR description.
   - Write per-PR effects to a working file `step2a-pr-user-effects.md`.
   - Aggregate closely related effects in a working file `step2b-pr-user-effects-reaggregated.md`. Avoid grouping more than three PRs into one entry.

3. **Classify each effect exactly once** as `HEADLINE_CHANGE`, `FEATURE`, `BREAKING_CHANGE`, or `BUGFIX`.
   - Headline changes are rare. Use judgment when more than one category seems applicable.
   - Performance improvements are `FEATURE`, but a refactor alone is not evidence of improved performance.

4. **Generate and review the release post.**
   - Add YAML frontmatter matching `typescript2/app-website/app/(home)/blog/_lib/get-posts.ts`: `title`, `description`, `slug`, `date`, and `tags: ['Release']`. Quote and escape YAML string values (especially `description`, which can contain colons or quotes) or serialize frontmatter with a YAML serializer—`get-posts.ts` parses every file before checking `isPublished`, so invalid YAML breaks blog loading even when `isPublished: false`.
   - Do **not** rely on a future `date` to keep a post hidden until release: `get-posts.ts` parses date-only values at midnight UTC (which is 4:00 PM Pacific the day before), and `[slug]` is statically prerendered without revalidation. Keep `isPublished: false` in frontmatter if merging before release; at release time, set `date` to the release date (on or before today's Pacific date), remove `isPublished: false`, and redeploy (and keep `isPublished: false` permanently in the internal `.todo.md` checklist).
   - Every `HEADLINE_CHANGE`, `FEATURE`, or `BREAKING_CHANGE` involving syntax or a library API must include a code block demonstrating the final API.
   - Every `BREAKING_CHANGE` must include migration instructions, covering changes to behavior, paths, CLI commands, configuration, wrapper/toolchain upgrade steps, and generated artifacts. For code migrations, show before and after. State required user action even when an effect is categorized as `BUGFIX`.
   - For a performance-only `FEATURE`, include the PR's data analysis instead of a code example. Record the measured revision, workload, build profile, baseline, and measurement scope (for example parser-only, static instruction counts, or end-to-end latency). Verify that the measured implementation remains at `UPPER_SHA`. Do not use superseded intermediate measurements or neutral/noisy benchmarks as proof of a release-level improvement; qualify results when only a narrower workload was measured.
   - Validate examples with the target release compiler, and compare migration examples with the lower release when possible. Distinguish compile-only validation from execution — a passing check does not establish that a runtime crash or provider failure is fixed.

## 3. Release blog post format

Save to `typescript2/app-website/blog-releases/<YYYY-MM-DD>-baml-<version>.md`:

````markdown
---
title: BAML <version>
description: "<concise one-sentence summary of the release>"
slug: baml-<version>
date: <YYYY-MM-DD>
tags: ['Release']
---

Thanks to everyone who contributed!

# Headline change 1

This is a big deal for our users, so we want to call it out specially.

# Headline change 2

This is also a big deal for our users, so we want to call it out specially.

# Features

Users previously had no ability to do this.

## Feature 1

BAML now allows $abc, here are $details.

```baml
// BAML code snippet demonstrating the feature
```

## Feature 2

BAML now allows $abc, here are $details.

```baml
// BAML code snippet demonstrating the feature
```

# Breaking changes

Users will need to update their code in response to this change.

## Breaking change 1

BAML now requires $new-pattern and bans $old-pattern.

All code that looks like this:

```baml
// old pattern
```

Must be updated to look like this:

```baml
// new pattern
```

## Breaking change 2

BAML no longer supports $abc, users must now $def.

Update every usage of:

```baml
// example usage of $abc
```

To look like this:

```baml
// example usage of $def
```

# Bug fixes

- Fixed: $abc now $correct-behavior
- Fixed: $def no longer $wrong-behavior
````

## 4. External contributor follow-up checklist

In parallel, collect every PR in `LOWER_SHA..UPPER_SHA` (including internal/workflow PRs omitted from the public release notes, excluding only v0-only items) and identify every external user to notify once the release and changelog go live:

- Secrets are stored in Infisical under `projectId=bdd280e2-259c-4750-9b16-a8597a67214c` (see `.infisical.json`) and `environment=dev-changelog-ops`.
- Check every PR, referenced Linear issue, GitHub issue, and Discord thread using local `gh auth login`, `LINEAR_API_KEY`, and `DISCORD_OPSBOT_BOT_TOKEN`.
- Identify every external user who:
  - opened or contributed to a GitHub PR included in this release,
  - opened a GitHub issue fixed (partially or completely) in this release, or
  - started a Discord thread addressed by this release.
- Write `typescript2/app-website/blog-releases/<YYYY-MM-DD>-baml-<version>.todo.md` next to the release post.
  - Give it YAML frontmatter with `isPublished: false` and keep `isPublished: false` permanently so `get-posts.ts` never lists or serves the checklist as a blog post.
  - Include an `# Agent instructions` section at the top so the oncall engineer's agent can execute the checklist after release publication (verifying `https://pkg.boundaryml.com/manifest/v1/canary.json`, the live release post, and existing comments to avoid duplicates before posting).

Template for `typescript2/app-website/blog-releases/<YYYY-MM-DD>-baml-<version>.todo.md`:

````markdown
---
title: BAML <version> contributor follow-ups
date: <YYYY-MM-DD>
isPublished: false
---

# Agent instructions

Keep `isPublished: false` permanently. This file is internal and must never appear on the blog.

Send these messages only after the release is live:

1. Verify the canary release workflow succeeded and `https://pkg.boundaryml.com/manifest/v1/canary.json` resolves to `<version>`.
2. Verify the release post is merged and publicly visible at `https://boundaryml.com/blog/baml-<version>` (and via `https://boundaryml.com/changelog`).
3. Before posting each comment, fetch existing comments/messages to avoid duplicate announcements, and do not close or reopen issues.
4. Post each scoped response below and record the posted link.

# GitHub PR: <link>

> Quote from the external user

```text
(The response to post, referencing what shipped in BAML <version> and linking to https://boundaryml.com/changelog.)
```

# GitHub issue: <link>

> Quote from the external user

```text
(The response to post, referencing what shipped in BAML <version> — noting partial fixes accurately — and linking to https://boundaryml.com/changelog.)
```

# Discord thread: <link>

> Quote from the external user

```text
(The response to post, referencing what shipped in BAML <version> and linking to https://boundaryml.com/changelog.)
```
````
