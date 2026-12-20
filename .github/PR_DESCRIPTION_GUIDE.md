# How to write a PR description

## The one rule that matters most

A PR description shows **what a user of BAML sees before this change and what they see
after it**. A "user" is whoever meets the change: someone writing BAML code, someone
running the CLI, someone using an SDK, or a developer whose CI was failing.

The reviewer can read the diff for how it works. The description exists to show
what is different, and to prove it with real output.

So every PR description is mostly:
1. A small program or command a user would actually write or run.
2. What it printed before (copied from a real run on the base commit).
3. What it prints after (copied from a real run on this branch).

Implementation detail (function names, which crates changed, how the algorithm works)
is secondary. Keep it short and put it after the outcomes, or leave it out.

---

## Structure

```
<Stacked on #1234.>                       <- only if stacked

## Why

<1-3 plain sentences: what a user couldn't do, or what went wrong for them.>

1. <Outcome 1, as a full sentence about what a user can now do / no longer hits.>
2. <Outcome 2.>

Every program and result below is copied from a real run: before is `<sha>`, the
tip of `canary`, and after is this branch.

## 1. <Outcome 1 short title>

<The program / command.>

- Before: <what happened, copied>
- After: <what happens now, copied>

<Optional: 1-3 sentences on why, only if the reader needs it to believe the result.>

## 2. <Outcome 2 short title>
...

## Notes
- <Who is NOT affected. What breaks for existing code, with the new error text.>
- <What you left out on purpose, and why.>
```

---

## BAD vs GOOD: the before/after itself

### BAD: before/after about the compiler's internals

This is what a weak description looks like. Every sentence is about code, not about
what a user sees:

````
## 1. Cross-parameter associated-type bounds

At `163c3dacca`, all five bound-lowering sites (`impl_generic_bounds`,
`class_generic_bounds`, `function_generic_bounds`, `interface_scope_bounds` in
`crates/baml_compiler2_hir_ty/src/lower.rs`, and `impl_facts` in
`crates/baml_compiler2_hir_ty/src/impls.rs`) constructed
`lower_ctx_for_file(...).with_frame(frame)` with an empty `ctx.bounds`...

All five sites now go through one shared helper, `lower_generic_bounds_fixpoint`:
- Pass 0 lowers every parameter's bounds silently against the outer-scope `seed`...
- Subsequent passes (bounded by `params.len() + 2`) re-lower bounds...

```diff
-                    if !self.implements_holds(&judged, &interface) {
+                    let normalized_interface = self.normalize_interface_projections(&interface);
```
````

Problems:
- A reader can't tell what BAML code failed before or what it does now.
- No user-visible "before" is shown at all. The only before/after is a Rust diff.
- It walks through the diff, which the reviewer can already read.

### GOOD: the same change, shown as user outcomes

The good version shows the BAML a user writes, the error they got, and what happens now.
(The bracketed parts stand for real output you must copy from your own runs.)

````
## Why

You couldn't bound one type parameter by an associated type of another, and type
aliases couldn't take type parameters.

1. A bound can use another parameter's associated types (`W extends Writer<S.Action, S.State>`), in either parameter order.
2. `type` aliases can take type parameters: `type Message<T> = Response | T`.
3. A generic alias that refers to itself directly is a compile error (`E0068`). Recursion through a class still works.

## 1. A bound can use another parameter's associated types

```baml
interface Session {
    type Action;
    type State;
}

interface Writer<A, S> {
    function write(self, a: A, s: S) -> void;
}

function run<S extends Session, W extends Writer<S.Action, S.State>>(s: S, w: W) -> void {
    ...
}
```

- Before: [the exact compiler error, copied from `baml-cli` on the base commit]
- After: compiles, and `run(my_session, my_writer)` prints [real output].

Swapping the order to `<W extends Writer<S.Action, S.State>, S extends Session>` also
works now. Before: [error]. After: [output].

A writer of the wrong type still gets a clear error:

```diff
-[old error text, if any]
+[new error text, e.g. "... does not implement Writer<int, bool>"]
```

## 2. Generic type aliases

```baml
type Message<T> = Response | T

function handle(m: Message<Event>) -> string { ... }
```

- Before: [parse error copied from the run]
- After: compiles and returns [real output]. `Message<Event>` is the same type
  as `Response | Event`: `reflect.Type.of` gives equal results for both.
````

Notice what's missing from the good version: crate names, helper function names, fixpoint
passes, `ty_family!` axes. If a reviewer wants those, they're in the diff.

---

## More GOOD examples from real merged PRs

### A rename that breaks old code: show the user's program and the new error

````
```diff
 class OutOfStock {
     item: string

-    implements baml.errors.Panic {}
+    implements baml.panics.Panic {}
 }
```

- Before: returns `caught OutOfStock { item: "tea" }`.
- After: returns `caught OutOfStock { item: "tea" }`.

The old name is gone, with no alias. This is what the old program gets now:

```diff
-caught OutOfStock { item: "tea" }
+panic_old.baml:4:16-4:33 error[E0002]: unresolved type: baml.errors.Panic
```
````

### A wrong-result bug: show the program and the wrong vs right answer

````
```baml
function f(xs: (int | string)[]) -> string {
    match (xs) {
        [let n: int, ..] => `int ${n}`,
        _ => "not an int",
    }
}

function main() -> string { f(["a"]) }
```

- Before: the VM returns `not an int`. Native returns `int 4298832320`: the
  address of `"a"`, read as an `int`.
- After: both return `not an int`.
````

### A flaky test: the "user" is a developer whose CI failed, so show the CI output

````
Before (CI, [run 49113094434](link), passed on rerun):
```
--- FAIL: Test_host_callable_late_... (5.14s)
    finalized callback identities = 47, want 48
```
Locally, with six busy loops loading the CPU, it failed in about 13% of runs.

After (local, same load): 0 failures in 100 runs.
````

### A crash: a table of runs

```
| build (x86-64, 200 runs) | pass | SIGSEGV |
|---|---|---|
| canary | 0 | 200 |
| this PR | 200 | 0 |
```

---

## When to talk about the implementation

Only add implementation detail when the reader needs it to trust the result, and keep it
to a few sentences per outcome. Usually that's one of these:
- A low-level bug where the mechanism IS the story (a register clobber, a race).
  Explain it in 2-4 sentences, show only the 3-5 diff lines that are the fix, and say
  which line matters.
- A design choice a reviewer would question, e.g. "Generic aliases are removed before
  runtime, so the runtime and native backends don't change." One sentence.

BAD: a paragraph per crate listing every function that changed.
GOOD: "Generic aliases are expanded away before runtime, so `bex2_runtime` and
`baml_cranelift` don't change."

---

## Hard rules

- Every before and after output is copied from a command you actually ran. Name the
  base commit. Never write output you didn't see. If you couldn't run "before", say so
  plainly and still show "after".
- Lead with what users see. If your first section starts with a function or crate
  name instead of a BAML program, a command, or an error message, rewrite it.
- Keep facts apart from guesses ("this is an inference").
- Tests you changed: say what they still catch. Don't just say "fixed flaky tests".
- Title: `type(scope): <what users can now do or no longer hit>`.
  GOOD: `feat(compiler): let type aliases take type parameters`.
  BAD: `feat(compiler): add generic_alias axis and fixpoint bound lowerer`.
- Plain English, short sentences. Banned: robust, comprehensive, seamless, enhance,
  leverage, streamline, "This PR aims to", "ensures proper".
- No "Files changed" lists, no list of the crates you touched, no walking through
  the diff.
- No "Verification" or "Tests run" lists (e.g. `cargo test ...: passed`). CI already
  runs everything. Only show test output when the test or CI failure itself is the
  user-visible outcome (for example, fixing a flaky test or crash).
- Length test: if the implementation text is longer than the before/after text,
  cut the implementation.
