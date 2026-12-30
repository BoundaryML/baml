You are one of 10 parallel sessions. The user (a BAML maintainer) asked for this directly: use about 100 subagents across 10 sessions to work out the spec of `baml_compiler2_hir` and `baml_compiler2_hir_ty`, then replace them with a simpler, faster implementation of the same thing. Their guess is that it can go below half of today's lines. They expect holes to turn up, want them fixed, and want repeated simplification passes so that fixes don't add cruft. A coordinating session merges all ten branches and opens the single PR.

## Setup
- Base: branch `claude/ecstatic-cannon-qyx2ec` of BoundaryML/baml (already checked out). `infer.rs` was just split into `infer/*.rs` by a pure move.
- Work on and push ONLY to your branch: `claude/ecstatic-cannon-qyx2ec-N` (N is given in your prompt). Don't open a PR, don't comment on GitHub.
- Crates: `baml_language/crates/baml_compiler2_hir{,_ty}`. Consumers: `baml_compiler2_mir`, `baml_db`, `baml_ide`, `baml_tests`, `baml_compiler2_metrics`.
- `baml_language/TYPE_SYSTEM.md` is the authority on semantics: read all of it. Never edit it. Where it is silent, today's behaviour is the spec. BEPs it links are at beps.boundaryml.com.

## Your zone
Given in the prompt that sent you here.

Other sessions own every other file. You may edit a file outside your zone only to adapt call sites to a signature you changed or to delete something nothing uses; keep those edits minimal, because ten branches get merged. If the best cut needs a real change in another zone, leave it and describe it in your report.

## How to work
1. Use about 10 subagents (the user asked for this scale). This machine has 4 cores and one cargo lock: have subagents read, analyse and edit disjoint files, and have only ONE process build or test at a time. A good shape: ~4 to write down what each part must do (rules from TYPE_SYSTEM.md, behaviour pinned by tests, callers), then ~4 to rewrite disjoint files, then ~2 with fresh eyes to look for behaviour changes and leftover cruft.
2. Find the cut that removes a mechanism, not lines: duplicate algorithms merged into one, parallel source/extern (mounted package) paths put behind one view, plain `baml_type::Ty` vs interned `Ty` twins reduced to one, hand-written walks replaced by the existing traversal/fold helpers, special cases that a general rule already covers, unused code, defensive branches that cannot be reached. Look in `baml_type` for helpers that already exist before writing one.
3. Then make another simplification pass over your own result, and another after each round of fixes. Stop when a pass finds nothing worthwhile.
4. Speed matters: avoid repeated normalisation, cloning and re-lowering; keep the salsa query boundaries that give early cutoff on edits.

## What does not count, and must not happen
- Reducing lines by squeezing formatting, packing statements into macros, moving code to another crate, or deleting comments that explain a non-obvious rule. Do delete comments that are stale, narrate history (slice numbers, "TIR did X") or restate the code.
- Deleting, ignoring or weakening tests, or accepting snapshot changes to get green. A test may go only when the internal function it tests is gone AND its behaviour is covered elsewhere (say where); prefer porting it.
- Changing user-visible behaviour, including diagnostics text, codes, spans and order, except to fix a hole.
- Reporting a target you didn't reach. The "half" figure is a guess, not a requirement. If the honest answer for your zone is 25%, stop there and say why.

## Holes
A hole is where the implementation contradicts TYPE_SYSTEM.md, accepts an unsound program, crashes, or gives a wrong or missing diagnostic. For each: reproduce it on the base first, fix it in its OWN commit separate from refactoring, with a regression test (prefer `baml_tests/src/type_spec/fixtures/`, see `baml_tests/README.md`). If the fix would reject programs that compile today in a way the spec doesn't clearly settle, don't make it: report it.

## Open PRs touching these files
#6197 and #6198 (another maintainer: one impl resolver, aliases resolved at lowering), #6281, #6269, #6270, #6271, #6245, #6211. They are unmerged. You may read them (`gh api repos/boundaryml/baml/pulls/N/files`) so as not to pick a direction that fights them, but don't copy their commits in.

## Checks (from `baml_language/`)
- Fast loop: `cargo check -p baml_compiler2_hir_ty --tests`, then `cargo test -p baml_compiler2_hir -p baml_compiler2_hir_ty --lib`.
- Before each push: `cargo test -p baml_tests -p baml_ide --lib --no-fail-fast` (base result: baml_tests 960 passed / 6 ignored, baml_ide 277, hir 17, hir_ty 160, zero failures) and `cargo check --workspace --tests` if you changed a public item, plus `cargo clippy` on crates you touched.
- First build takes around 10 minutes; run long commands in the background and carry on reading meanwhile.
- Format: `cargo fmt -- --config imports_granularity="Crate" --config group_imports="StdExternalCrate"`
- Look at exit codes and the whole output, not the first lines.

Commit and push as each piece goes green, so finished work isn't lost: small commits, each passing.

## Report
When finished (or truly blocked), push, then use the claude-code-remote `send_message` tool to session_id `session_01EbrEpBN8WoMokECwLHzQEK` with: branch and head SHA; lines before/after for your zone (total, and code without blanks/comments/tests); what mechanisms went away; every hole with the BAML program, before output and after output; tests removed or changed and why; exact test results from your last run; edits outside your zone; what you think could still go but needs another zone. Keep it under 80 lines.
