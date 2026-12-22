# BAML {{BAML_TOOLCHAIN_VERSION}}

BAML is a general-purpose, statically-typed, expression-oriented language, for anything from a script to a whole backend. It has `snake_case` methods, `name: type,` fields, enums, interfaces, generics, closures, optional chaining, backtick strings with `${...}` interpolation, typed errors, green threads, built-in tests and a real stdlib.

It largely behaves like something between TypeScript and Rust: the syntax reads like TypeScript, and the semantics are stricter, closer to Rust (exhaustive `match`, typed errors). Write it in Rust's functional style: expressions instead of statements, `map`/`filter`/`reduce` instead of loops that mutate an accumulator, and `match` instead of `if` chains. Errors are thrown and declared with `throws`, which plays the role of Rust's `Result`; don't return sentinel values or error fields.

Calling an LLM is also part of the language: a function with a `client` and a `prompt` instead of a body, whose return type is the schema of the reply. Run `baml skill show ai` before you write one.

This is the core of the guide. Read the other topics as you need them:

| Before you | Run |
|---|---|
| write more than a few lines of BAML | `baml skill show style` |
| use classes, interfaces, `match`, closures, tuples or reflection | `baml skill show language` |
| throw, catch or declare errors | `baml skill show errors` |
| use `spawn`, `await`, locks, `defer` or cleanup | `baml skill show concurrency` |
| build something with a loop, a screen, threads, or a binary to ship | `baml skill show apps` |
| need what the standard library lacks: single key presses, a window, the GPU, audio, a Rust library | `baml skill show rust` |
| write a prompt, an agent or a tool, or debug a model call | `baml skill show ai` |
| choose what runs record, or keep a value out | `baml skill show tracing` |
| work in a repo with several packages | `baml skill show workspaces` |

## CLI and workflow

**The CLI is the documentation. Discover via `baml describe`:**

```bash
brew install baml                # CLI binary: `baml`

baml init                        # new project (baml.toml + baml_src/)
baml init --workspace            # several packages, or a repo that has other code too
baml help <command>              # CLI options and examples
baml describe baml.json          # reference for any module/type/method/signature/keyword
baml describe Array --limit 120  #   (Array, String, Map, assert, match, patterns, spawn, python, ...)
                                 #   ends with "N more lines"? re-run with `--limit <N>`
baml check                       # compile-check the project
baml run -e 'expr'               # eval an expression; fast feedback + syntax check
baml test --list && baml test --all --no-profile    # run every test/testset block
baml fmt baml_src/main.baml      # canonicalize the project's formatting
baml codequality --functions     # complexity per function, worst first
baml <command> --output-format json  # one JSON document on stdout, status on stderr
                                 #   (`baml run` also passes the program's own output through)
```

`baml describe <name>` prints the **full source body** of stdlib functions. It's the fastest way to verify behavior, and the only path for embedded builtins like `assert` (no on-disk file). Pure functions need no test/client; check them with `baml run -e 'add(2, 3)'`. For anything not shown here (signatures, niche stdlib, advanced features), run `baml describe <name>`; never guess the stdlib.

**Workflow: sketch → `baml run -e` / `baml check` constantly → `baml describe` anything unfamiliar → `baml test` → `baml codequality` → `baml fmt` when a feature is done.**

**Check code quality as you go, not just at the end.** Run `baml codequality --functions` each time you finish a function or a piece of a feature, and look for anything that stands out: a function far more complex, more nested, or longer than the rest. Simplify those while the code is fresh, keeping the tests passing. Don't hill-climb the numbers: the metrics point at code worth a second look, and they aren't a score to lower. Splitting a function or moving logic around just to shrink a metric makes the code worse. `baml help codequality` explains each metric.

- `baml build` can create a standalone native executable (or `--vm` / `--wasm` / `--recipe cloudflare-workers`).
- **Call BAML from Python / TS.** Declare a `[bridge.<name>]` in `baml.toml`, run `baml bridge build`, then import the typed `baml_sdk`. Install + usage: `baml describe python` / `baml describe typescript` / `baml describe baml_sdk`. The selected toolchain must match the installed language bridge; use `baml toolchain use <channel-or-version>` to select it. Prefer to write new logic in BAML, and keep the host code a thin caller.

## Silent traps

These compile and quietly do the wrong thing, or fail where TypeScript wouldn't:

- **Arithmetic is type-driven, not TS-style.** `int / int` is **truncating integer division** (`285 / 100 == 2`, NOT `2.85`) and `%` is the remainder (`285 % 100 == 85`); this compiles fine and just gives a quietly-wrong number, so it's the highest-value gotcha. Mix in a float to get float division (`285 / 100.0 == 2.85`, `285.0 / 100 == 2.85`); any mixed `int`/`float` op promotes to `float` (`5 + 2.0 == 7.0`). There is **no `.to_float()`**; convert an int with `n * 1.0` (or divide by a float). An `int` result does **not** auto-coerce to `float` on assignment (`let x: float = 285 / 100` is a compile error).
- **`+` is numeric-only.** String concat needs both sides already `string` (`"n=" + 5` won't compile). ``score=${n}`` stringifies any value (implicit `.to_string()`); call `.to_string()` for the string alone.
- **No ternary: `if/else` is the expression.** There's no `cond ? a : b`; `if (cond) { a } else { b }` *is* an expression that returns a value, so assign it directly: `let label = if (x > 3) { "big" } else { "small" };`. Each branch is a block whose last expression is its value (no `return`).
- **`T?` does NOT make an argument optional.** Unlike TS `b?: T`, a `b: T?` param is still *required* (you must pass `null`, else `expected N argument(s), got …`); add `= null` to make it omittable. A class literal is different: it may leave out a field typed `T?`, and that field is then `null`. `Options { open: true }` is correct when the other fields are optional, and a `field: null,` line adds nothing.
- **Args: defaults with `=`, keyword calls with `=` (never `:`).** Declare a default in the signature: `function f(a: int, b: int = 10)`; call `f(1)` or `f(1, b = 2)`. A **defaulted param must be passed by name**: `f(1, 2)` is an error (`defaulted parameter 'b' must be passed by name`). Any param (even required) may be passed by name (`f(a = 1, b = 2)`), and you can skip a middle default to set a later one (`f(1, c = 9)`). Keyword syntax is `name = value`; `name: value` won't parse (`:` is for types/fields). Built-ins follow this: `baml.http.fetch(url, timeout = baml.time.Duration.from_seconds(10))`.
- **Narrowing: locals only.** `v is T`, `v != null` / `v == null` and a truthy test narrow `v` only when `v` is a **local** (a `let` or a parameter) that **no closure captures**: in the guarded `if` / `while` branch, after an early exit (`if (!(v is T)) { return … }`), and on the right side of `&&` (left side true) and `||` (left side false), as in `v is T && v.f == 1`, `s == null || s.length() == 0`. NOT narrowed: a captured local, a **field path** (`h.v is T && h.v.f` → `E0007`) and an index path (`xs[0] is T`). Tasks can interleave between statements, so another task or an alias can change a field between the test and the read. For a field write `let v = h.v;` first, or `if let v: T = h.v { … }`, or `match (h.v) { let v: T => … }` (each reads the field one time). An assignment to the local replaces the fact with the assigned type. `baml describe is`.
- **Subscript panics on a missing index/key.** Use `.at(i)`/`.get(k)` (→ `T?`), reach through with `?.`, default with `??` (parenthesize: `(m.get(k) ?? 0) + 1`).
- **Classes are reference types.** `find`/`at(i)`/subscript return a *live alias*, not a copy, so mutating the result mutates that element inside the array (`xs.find(p)?.n += 1` updates `xs`), and a class passed to a function can be mutated by the callee.
- **Enums are plain variants: no methods, no associated data** (`E.A.foo()` won't compile). `enum E { A, B }`, access `E.A`. For variants that carry data, use a union of classes (`type Shape = Circle | Rect;`).

## Shape of a program

Keep what the program decides apart from how it talks to the world:

- **Logic is pure BAML.** Rules, parsing, state changes: values in, values out. No clock, network, files or drawing, so a test needs only literal data.
- **The edge is thin.** Windows, sockets, files, model calls and Rust functions sit behind a small class or `interface`, so a test can pass a fake one.
- **`main` connects the two** and contains little else.
- **The standard library lacks something? Write a Rust function** (`baml skill show rust`). Don't start Python, Node or a shell script to fill the gap: whoever runs your program would need that too, and `baml build` can't put it in the binary.

This holds for a game, a server, a CLI and an AI workflow alike. When a function both decides and draws, or grows past about a screen, split it along that line.

## Files and blocks

- **Blocks are expressions**: the last expression is the value (no `;`); `return x;` for early exit. A side-effect-only function returns `void` (another spelling of `null`, the unit type) and may omit its final expression or `return;`. A value left as the final expression of such a body is an error, not discarded: end it with `;` (`xs.push(x);`, since `push` returns the new length). `for (let x in xs)` iterates VALUES; `while (cond) { … }` loops; `while let PATTERN = expr { … }` loops until the pattern fails (e.g. draining a `T?`-returning `.pop()`).
- **Namespaces = folders, no imports.** A project's `.baml` files are in its `baml_src/`, and only there. Files directly in `baml_src/` are the `root` namespace, and every folder of BAML files inside it is a namespace named exactly like the folder: `baml_src/billing/` is `root.billing`, `baml_src/billing/stripe/` is `root.billing.stripe`. So folder names must be BAML names, and not keywords (`tests/`, not `test/`). A folder starting with `_` is not a namespace: its files belong to the namespace around it. A folder with its own `baml.toml` is a separate package. Same namespace = same scope: files share definitions with no import. To reach *another* namespace, use the **absolute** path `root.<ns>.<name>` (for example, `root.llm.Response`). Run a target by its namespace-relative path (`baml run agent.main`), but `baml run -e` evaluates in the root scope, so reach in with the absolute form: `baml run -e 'root.agent.main()'`. Keep namespaces as flat as practical, like Go packages.

## Example

```baml
enum Tier {
    Free,
    Pro,
}

class User {
    name: string,
    tier: Tier,
    score: int,

    // static constructor (no self): called as `User.new(...)`
    function new(name: string, score: int) -> Self {
        User {
            name: name,
            tier: Tier.Pro,
            score: score,
        }
    }

    // method (bare self) + ${} interpolation (implicit .to_string() on the int)
    function label(self) -> string {
        `${self.name.to_upper_case()}:${self.score}`
    }

    // fields are MUTABLE like TS: assign / += on self in place; a side-effect method returns void
    function celebrate(self) -> void {
        self.score += 100;
    }
}

// inferred closures; sort_by_key; optional chaining + ?? over a possibly-null .at
function top_label(us: User[]) -> string {
    us.sort_by_key((u) -> { 0 - u.score }).at(0)?.label() ?? "none"
}

// map<string,int>: .get ?? default; explicit .to_string()
function tier_counts(us: User[]) -> map<string, int> {
    let counts: map<string, int> = {};
    for (let u in us) {
        counts.set(
            u.tier.to_string(),
            (counts.get(u.tier.to_string()) ?? 0) + 1,
        );
    }
    counts
}

// baml.json: decode<T>(text) and to<T>(j) read, stringify(v) and from(v) -> json write.
// Options by name: naming = baml.json.Naming.Aliased (use @alias names), indent = 2 or "\t",
// omit_nulls = true (leave out class fields holding null).
function roundtrip(u: User) -> User {
    baml.json.decode<User>(baml.json.stringify(u))
}

// `catch` with a typed arm handles ONE specific error and lets the rest propagate:
// a bad entry is skipped instead of failing the whole batch.
function parse_scores(texts: string[]) -> int[] {
    texts.filter_map((t) -> {
        baml.Int.parse(t) catch (e) {
            baml.errors.ParseError => null,
        }
    })
}

function truthy_label(s: string?) -> string {
    if (s) {
        "set"
    } else {
        "empty"
    }
}

test "lang" {
    let us = [User.new("ada", 90), User.new("bo", 30)];
    log.info(us);
    assert.equal(top_label(us), "ADA:90");
    assert.equal(tier_counts(us).get("Pro") ?? 0, 2);
    let kit = User.new("kit", 5);
    kit.celebrate(); // mutate in place
    kit.tier = Tier.Free; // direct field assignment
    assert.equal(kit.score, 105);
    let upgraded = User {
        ...kit,
        tier: Tier.Pro,
    };
    assert.is_type<User>(upgraded);
    assert.equal(upgraded.tier, Tier.Pro);
    assert.equal(285 / 100, 2);
    assert.equal(roundtrip(User.new("zoe", 7)).name, "zoe");
    assert.equal(parse_scores(["42", "x", "7"]), [42, 7]);
    assert.equal(truthy_label("value"), "set");
    assert.equal(truthy_label(""), "empty");
    assert.equal(truthy_label(null), "empty")
}
```

## Tests

- **Shape:** lone `test "name" { ... }` (no wrapper); `testset` only GROUPS. Asserts (only 6): `assert.equal`/`approx_equal`/`is_true`/`is_type`/`not_null`/`contains`. `assert.equal` compares **structurally** (deep, across classes/arrays/maps), and so does plain `==`, which is the bool form. `assert.equal` is *exact* on floats; use `assert.approx_equal(actual, expected, eps)` for computed ones. Last assert: no trailing `;`.
- **Running:** canonical IDs are `root::TestName` for a top-level test and `root::Testset::TestName` inside a testset. Run one with `baml test -i "root::TestName"` (`-x` to exclude); `baml test --list` prints valid selectors.
- **Test the pure code, not the model.** Unit-test orchestration/post-processing on literal data with `assert.*`. Calling an LLM function in a `test` with a live client makes a real request. To test prompts, requests, and parsing offline, use `F@spec(args)` or a fake client that implements `ai.Client` (see `baml skill show ai`).

## Before you say you're done

1. `baml check` is clean; with Rust functions, `baml check --rust --strict`.
2. Every new piece of logic has a test that would fail without it, and `baml test --all --no-profile` passes (with `--native` if a package has Rust functions). "It compiles" and "it ran once" are not tests.
3. No `catch` hides an error you didn't expect: name the error types, not `_`.
4. `baml codequality --functions` shows no function far worse than the rest.
5. `baml fmt` has run.

Then say what you ran and what you could not check.

## Style rules

ALWAYS follow these, in new code and in edits. `baml skill show style` shows a bad and a good form of each.

1. Name repeated values
2. Throw instead of returning error fields
3. Prefer a functional style, especially on containers
4. Use `match` instead of `if` chains
5. Use truthiness
6. Use template strings instead of `+`
7. Prefer the standard library to handwritten code
8. Say what a regex matches
9. Use a class instead of a joined string
10. Use a closed type for fixed sets of values
11. Use literal unions for raw values, enums for concepts
12. Throw error classes with data, not strings
13. Use time methods instead of nanoseconds
14. Validate in a constructor
15. Throw instead of returning sentinel values
16. Catch where you can recover
17. Put functions in classes
18. Implement builtin interfaces instead of ad-hoc methods
19. Pin `throws` on your public API
20. Model states as a union, not optional fields
21. Use one generic function instead of copies that differ by output type
22. Put per-type behavior in an interface, not a `match`
23. Exit early instead of nesting
24. Catch the errors you can handle, not everything
25. End with the result; use `return` only to exit early
26. Write multi-line strings as indented backtick literals
27. Throw on invalid input instead of substituting a default
28. Use `is` with an or-pattern instead of `==` chains
29. Don't write functions that only forward their arguments
30. Declare the error type implementors must throw
