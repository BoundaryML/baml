---
name: baml-core
description: "Use when writing, editing, or reviewing BAML code. BAML is a statically-typed, expression-oriented language with typed LLM calls: TypeScript-like syntax, snake_case methods, Rust-like strictness. Covers the CLI, the language and its traps, LLM calls, tests, and style guidelines. Useful for building ai workflows, agents, evals."
metadata:
  baml-toolchain-version: "{{BAML_TOOLCHAIN_VERSION}}"
---

# baml

BAML is a statically-typed, expression-oriented *language* with `snake_case` methods, `name: type,` fields, enums, interfaces, generics, closures, optional chaining, backtick strings with `${...}` interpolation, `.to_string()` on any value, a real stdlib. LLM calls are library values (`ai.FunctionSpec<Out>`, run by `ai.Agent`), so a model's structured output is just a typed return value.

It largely behaves like something between TypeScript and Rust: the syntax reads like TypeScript, and the semantics are stricter, closer to Rust (exhaustive `match`, typed errors). Write it in Rust's functional style: expressions instead of statements, `map`/`filter`/`reduce` instead of loops that mutate an accumulator, and `match` instead of `if` chains. Errors are thrown and declared with `throws`, which plays the role of Rust's `Result`; don't return sentinel values or error fields.

**ALWAYS follow the [Style guidelines](#style-guidelines)**, in new code and in edits. The [Examples](#examples) follow them too.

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
baml test --list && baml test    # run every test/testset block
baml fmt baml_src/main.baml      # canonicalize the project's formatting
baml codequality --functions     # complexity per function, worst first
baml <command> --output-format json  # one JSON document on stdout, status on stderr
                                 #   (`baml run` also passes the program's own output through)
```

`baml describe <name>` prints the **full source body** of stdlib functions. It's the fastest way to verify behavior, and the only path for embedded builtins like `assert` (no on-disk file). Pure functions need no test/client; check them with `baml run -e 'add(2, 3)'`. For anything not shown here (signatures, niche stdlib, advanced features), run `baml describe <name>`; never guess the stdlib.

**Workflow: sketch → `baml run -e` / `baml check` constantly → `baml describe` anything unfamiliar → `baml test` → `baml codequality` → `baml fmt` when a feature is done.**

**Check code quality as you go, not just at the end.** Run `baml codequality --functions` each time you finish a function or a piece of a feature, and look for anything that stands out: a function far more complex, more nested, or longer than the rest. Simplify those while the code is fresh, keeping the tests passing. Don't hill-climb the numbers: the metrics point at code worth a second look, and they aren't a score to lower. Splitting a function or moving logic around just to shrink a metric makes the code worse. `baml help codequality` explains each metric.

- `baml build` can create a standalone native executable (or `--vm` / `--wasm` / `--recipe cloudflare-workers`).
- **Call BAML from another language.** Declare `[bridge.<name>]` in `baml.toml` (or run `baml bridge add`), then `baml bridge build` to emit a typed `baml_sdk` and compiled native shared library. See [Bridges](#bridges) below and `baml help bridge`. Keep AI-related things and workflow logic in BAML as much as possible.

## Workspaces

Use one for several BAML packages, or to add BAML to a repo with several parts. One package needs only `baml init`.

```text
baml.workspace.toml              # marks the top; may be empty
apps/triage/{baml.toml,baml_src/}      # things you run; nothing can depend on an app
packages/tickets/{baml.toml,baml_src/} # code that packages share
web/  data/  packages/ui-kit/    # other code can sit anywhere, and is ignored
```

```bash
baml init --workspace            # at the top; also creates a first package, named like the folder: in apps/,
                                 #   or in packages/ next to code in another language (package.json, go.mod, ...)
baml new tickets                 # packages/tickets/
baml new --app triage            # apps/triage/
baml init                        # inside an existing folder of packages/ or apps/: makes it a package
```

- **Names** have lowercase letters, digits and `_`. `baml new my-tools` makes the folder `my-tools` and the package `my_tools`.
- **Dependencies** go in the `baml.toml` of the package that uses them, and code uses that name: `tickets.Ticket`.

```toml
[dependencies]
tickets = { path = "../../packages/tickets" }   # from an app; from a package: "../tickets"
```

  To write a path once, list it in `[dependencies]` of `baml.workspace.toml` (`tickets = { path = "packages/tickets" }`) and use `tickets = { workspace = true }` in each package.
- **Inside its own code a package is `root`**, never its name: `root.Ticket` or just `Ticket` in `tickets`, `tickets.Ticket` (not `root.tickets.Ticket`) in the packages that depend on it. There are no imports.
- **Only `baml_src/` is read.** A `.baml` file in no package is an error (move it, delete it, or ignore it with `.gitignore`); one next to a `baml_src/` is skipped with a warning.
- **From the top**, `baml check`, `test` and `fmt` cover every package; `-p <package>` picks one. `baml run`, `build`, `bridge build`, `bridge add`, `codequality`, and `describe` for a package's own names need `-p <package>`. Inside a package's folder, all of them act on that package.
- **Results start with the package**, as in `triage root::sorts`. The selector is the part after it: `baml test -p triage -i "root::sorts"`.
- **`baml build -p triage`** writes the binary to the current folder; `-o <path>` puts it elsewhere.
- **Paths.** A bridge's `destination` is relative to its package's `baml.toml`. Relative paths in a program resolve from the folder where the command runs, also with `-p`.
- **Recordings.** `baml run` and `baml test` write to `.baml/` in each package. Add `.baml/` to `.gitignore`.

## Bridges

Bridges let host code in Python, TypeScript (Node), Go, or Rust call BAML functions through a generated, typed `baml_sdk` package backed by a compiled native shared library (`baml build --shared`).

```bash
baml bridge add --language python --destination ../app        # adds [bridge.<name>] to baml.toml
baml bridge build                                             # builds SDK sources + native shared library for every [bridge.*]
baml bridge build --language python --destination ../app      # ad-hoc, without editing baml.toml
baml bridge build --sdk-only                                  # emit SDK sources without compiling the shared library
```

```toml
[bridge.py]
language = "python"                # python | python/pydantic | python/pydantic/v1 | typescript | typescript/node | go | rust
naming_convention = "language"     # "language" or "preserve-case"
client_mode = "async"              # "async" or "sync" (required on python*, typescript*, rust; omit on go)
destination = "../app"             # relative to baml.toml; defaults to "."
package_name = "baml_sdk"          # optional; supported on python*, typescript*, go, and rust (defaults to "baml_sdk")
```

- **Required fields & target rules.** Every `[bridge.<name>]` requires `language` and `naming_convention`: `go` requires `"language"`; `typescript` / `typescript/node` requires `"preserve-case"`; `python*` and `rust` accept either. `python*`, `typescript*`, and `rust` also require `client_mode = "async"` or `"sync"` (each mode emits only that mode's bindings—no duplicate `_sync` twins); `go` rejects `client_mode` and requires `sdk_import_path`, whose last path segment must match `package_name` (default `baml_sdk`).
- **Self-contained SDKs, shared libraries & host dependencies.** `baml bridge build` compiles your BAML program AOT into a host-architecture shared library and installs it in the SDK output directory (`baml_<pkg>[_<package_name>].<dylib|so|dll>` for Python/TypeScript, `lib<pkg>[_<package_name>].<ext>` for Go, and `lib<crate>.<ext>` / `<crate>.dll` for Rust). No language requires installing any BoundaryML bridge package, Go module mirror, or crates.io runtime crate:
  - **Python:** needs only Pydantic v2 (`pydantic>=2`, including for `python/pydantic/v1`, which emits the same native v2 SDK; `cffi` is optional for faster calls and falls back to stdlib `ctypes`). Auto-loads its shared library from the generated package directory on first call, or override with `$BAML_NATIVE_LIBRARY` / `init_native(path)`.
  - **TypeScript (`typescript/node`):** needs only `koffi`. Auto-loads its shared library from beside the runtime module on first call (if `tsc` emits to a separate `outDir`, copy the shared library beside the emitted runtime or set `$BAML_NATIVE_LIBRARY` / `initNative({ path })`).
  - **Go:** embeds the pure-Go native runtime directly under `<sdk_import_path>/baml_go` with zero protobuf dependency; needs only `github.com/ebitengine/purego` (or zero external Go modules when built with `-tags bamllib_cgo`) on `darwin`/`linux` (`amd64`/`arm64`). Auto-locates its shared library beside the running executable or embedded SDK directory, or override with `$BAML_LIBRARY` / `native.Load(path)`.
  - **Rust:** generates a self-contained crate with the native bridge runtime embedded in `src/baml_bridge/` (depends only on standard crates.io deps in the generated `Cargo.toml`). Auto-locates its shared library beside the running executable or crate, or override with `init_with_path(path)` / `$<PACKAGE_NAME_UPPER>_LIBRARY` (e.g. `$BAML_SDK_LIBRARY` for `package_name = "baml_sdk"`).
- **Calling conventions & discovery.** Functions that run an LLM call via `ai.Agent` and return supported domain types are directly callable through the generated SDK; functions that take or return `ai.FunctionSpec` directly (such as a `*_spec` helper) are skipped on targets that cannot represent it (e.g. Go), so expose an entry point with supported parameter and return types instead. Run `baml help bridge build` for CLI options, or `baml describe python` / `baml describe typescript` / `baml describe baml_sdk` for generated type/surface conventions. Keep prompts, schemas, retries, and workflow logic in BAML rather than re-implementing them in the host language.

## Language essentials

The silent traps first. These compile and quietly do the wrong thing, or fail where TypeScript wouldn't:

- **Arithmetic is type-driven, not TS-style.** `int / int` is **truncating integer division** (`285 / 100 == 2`, NOT `2.85`) and `%` is the remainder (`285 % 100 == 85`); this compiles fine and just gives a quietly-wrong number, so it's the highest-value gotcha. Mix in a float to get float division (`285 / 100.0 == 2.85`, `285.0 / 100 == 2.85`); any mixed `int`/`float` op promotes to `float` (`5 + 2.0 == 7.0`). There is **no `.to_float()`**; convert an int with `n * 1.0` (or divide by a float). An `int` result does **not** auto-coerce to `float` on assignment (`let x: float = 285 / 100` is a compile error).
- **`+` is numeric-only.** String concat needs both sides already `string` (`"n=" + 5` won't compile). ``score=${n}`` stringifies any value (implicit `.to_string()`); call `.to_string()` for the string alone.
- **No ternary: `if/else` is the expression.** There's no `cond ? a : b`; `if (cond) { a } else { b }` *is* an expression that returns a value, so assign it directly: `let label = if (x > 3) { "big" } else { "small" };`. Each branch is a block whose last expression is its value (no `return`).
- **`T?` does NOT make an argument optional.** Unlike TS `b?: T`, a `b: T?` param is still *required* (you must pass `null`, else `expected N argument(s), got …`); add `= null` to make it omittable. A class literal is different: it may leave out a field typed `T?`, and that field is then `null`. `Options { open: true }` is correct when the other fields are optional, and a `field: null,` line adds nothing.
- **Args: defaults with `=`, keyword calls with `=` (never `:`).** Declare a default in the signature: `function f(a: int, b: int = 10)`; call `f(1)` or `f(1, b = 2)`. A **defaulted param must be passed by name**: `f(1, 2)` is an error (`defaulted parameter 'b' must be passed by name`). Any param (even required) may be passed by name (`f(a = 1, b = 2)`), and you can skip a middle default to set a later one (`f(1, c = 9)`). Keyword syntax is `name = value`; `name: value` won't parse (`:` is for types/fields). Built-ins follow this: `baml.http.fetch(url, timeout = baml.time.Duration.from_seconds(10))`.
- **Narrowing: locals only.** `v is T`, `v != null` / `v == null` and a truthy test narrow `v` only when `v` is a **local** (a `let` or a parameter) that **no closure captures**: in the guarded `if` / `while` branch, after an early exit (`if (!(v is T)) { return … }`), and on the right side of `&&` (left side true) and `||` (left side false), as in `v is T && v.f == 1`, `s == null || s.length() == 0`. NOT narrowed: a captured local, a **field path** (`h.v is T && h.v.f` → `E0007`) and an index path (`xs[0] is T`). Tasks can interleave between statements, so another task or an alias can change a field between the test and the read. For a field write `let v = h.v;` first, or `if let v: T = h.v { … }`, or `match (h.v) { let v: T => … }` (each reads the field one time). An assignment to the local replaces the fact with the assigned type. `baml describe is`.
- **Subscript panics on a missing index/key.** Use `.at(i)`/`.get(k)` (→ `T?`), reach through with `?.`, default with `??` (parenthesize: `(m.get(k) ?? 0) + 1`).
- **Classes are reference types.** `find`/`at(i)`/subscript return a *live alias*, not a copy, so mutating the result mutates that element inside the array (`xs.find(p)?.n += 1` updates `xs`), and a class passed to a function can be mutated by the callee.
- **Enums are plain variants: no methods, no associated data** (`E.A.foo()` won't compile). `enum E { A, B }`, access `E.A`. For variants that carry data, use a union of classes (`type Shape = Circle | Rect;`).

The rest of the language:

- **Blocks are expressions**: the last expression is the value (no `;`); `return x;` for early exit. A side-effect-only function returns `void` (another spelling of `null`, the unit type) and may omit its final expression or `return;`. A value left as the final expression of such a body is an error, not discarded: end it with `;` (`xs.push(x);`, since `push` returns the new length). `for (let x in xs)` iterates VALUES; `while (cond) { … }` loops; `while let PATTERN = expr { … }` loops until the pattern fails (e.g. draining a `T?`-returning `.pop()`).
- **Conditions use truthiness.** `if`, `while`, match guards, `&&`, `||`, and `!` accept any value. Falsy values are `false`, `null`, numeric zero, empty strings, empty arrays/maps, and empty bytes; everything else is truthy. `&&` and `||` still return `bool`, not an operand value; they short-circuit. A truthy optional local narrows in the taken branch and on the right side of `&&` (`s && s.length() > 0`).
- **Locals.** `let` bindings are reassignable (`x = x + 1`), with no `mut` keyword (it's TS `let`, not Rust); inside a body `const` currently means the same as `let`, so use `let` for locals. An empty `{}` or `[]` takes its type from later use (`m.set("a", 1)`); annotate it (`let m: map<string, int> = {};`) when nothing pins it (E0155).
- **Global variables = top-level `const`.** `const MAX_RETRIES = 3;` / `const TAGS: string[] = ["a"];` at file scope (a top-level `let` is an error). Evaluated **once at startup**, in dependency order (forward references are fine; a cycle is E0181). Visible bare in its namespace; elsewhere `root.<ns>.NAME`. The binding is **immutable** (`X = …` is E0179), but its contents are shared by every call: `X.field = v` / `X.push(…)` mutate one engine-wide value. Initializers can't `return` (E0180); an uncaught throw stops startup (warning E0183; `catch` it). Locals/params shadow globals.
- **Classes.** Fields are `name: type,` (the colon is required; the older `name type` is an error); construct with `Type { field: val }`. Methods take a bare `self`; a function in a class without `self`, such as `function new(...) -> Self`, is static and is called as `Type.new(...)`. **Fields are mutable** (like TS): `obj.field = v` and `obj.field += n` work, and a `self` method can mutate in place (a side-effect method returns `void`). Struct-update spread is supported: `User { ...u, tier: Tier.Free }`. **Empty classes are legal** (`class Marker {}`), handy as union variants.
- **Interfaces = shared behavior + dynamic dispatch.** `interface I { function m(self) -> T throws never; }`; each method declares its `throws` clause. A method with a body is a default implementation, which an implementor may override. A class opts in via `implements I { … }` inside the class; a value typed `I` (or `I[]`) dispatches to the implementor at runtime. Interfaces can also declare associated types and generic bounds. `baml describe interfaces`.
- **Operators are interfaces, like Rust's traits.** `<`, `>`, and sorting need `baml.ops.Compare` (`cmp` returns a `baml.ops.Ordering`); `+`, `-`, `*`, `/`, and `%` call `baml.ops.Add<Rhs>`, `Subtract`, `Multiply`, `Divide`, and `Remainder`, each with a `type Output`; `==` compares structurally (deep, across classes/arrays/maps) unless the type implements `baml.ops.Equals`. `${}` uses `baml.ToString`, and json uses `baml.ToJson` / `baml.FromJson`. Implement them on your own classes to get the operator. `baml describe baml.ops`.
- **`requires`, not inheritance.** BAML has no inheritance: a class can't extend a class. `interface Pet requires Animal, Named { … }` makes those interfaces prerequisites of `Pet`. `Pet`'s default bodies can call their methods, and a value typed `Pet` exposes them. Every `Pet` implementor also writes its own `implements Animal` and `implements Named` blocks (E0125 otherwise). A diamond of `requires` compiles, and the shared interface is implemented once; a cycle is an error. When two interfaces on one class declare the same method name, an unqualified call is an error (E0121); call `obj.upcast<I>().m()` instead.
- **Pattern matching.** `match (v) { … }` over values/types; arms are `pattern => expr`: literals, `let x: T` (bind + narrow), class destructure `T { f: let y }`, or-patterns `A | B`, guards `… if cond`, `_`; must be exhaustive. Also `v is T` → bool (narrows), which takes any pattern (`k is Kind.A | Kind.B`), and `if let x: T = v { … } else { … }`. `baml describe patterns`.
- **Closures** `(x) -> { ... }` infer param/return from context (annotate `(x: T) -> R` only when ambiguous; the `->` is required).
- **Stdlib methods are snake_case, called on a value.** Some return new, some mutate in place, a few do both (`sort_by_key` sorts the receiver *and* returns it). To read the docs, run `baml describe <word/type/identifier/keyword/etc>`.
- **Arrays have a JS-like method set**: `map`/`filter`/`filter_map`/`reduce`/`find`/`some`/`every`/`flat_map`/`slice`/`concat`/`join`/`includes`/length(), plus in-place `push`/`pop`/`shift`/`unshift`/`sort_by`/`sort_by_key`/`take_all` (returns the contents and leaves the array empty; maps have it too). Most take closures that can `throws`. `.map`/`.filter` return arrays directly (no `.collect()`). `baml describe Array` gives more info.
- **Spread in list and map literals.** `[0, ...xs, 3]` builds a new list with the elements of `xs` copied in at that position, and `{ ...defaults, "type": 3 }` builds a new map with the entries of `defaults` copied in. A literal can hold several spreads in any position (`[...a, ...b]`, `{ ...a, "k": 1, ...b }`). The copy is shallow: the new container holds the same element and value references, so a class instance or nested list is shared with the operand. The operand is never changed, and the result is never an alias of it. Members are evaluated left to right, each operand once. In a map, a later member overrides an earlier one with an equal key; the key keeps the position where it first appeared, as with `m.set`. The operand of a list spread must have a list type and the operand of a map spread a map type, known at compile time (E0190 otherwise). A nullable container (`T[]?`), `unknown`, `baml.json.json`, any other union, and a class instance are rejected. Handle `null` first (`[...(xs ?? [])]`, `{ ...(m ?? {}) }`) or narrow with `match`. Because the result is a new container, an operand's elements only need to fit the result's element type: `let animals: Animal[] = [...dogs];` compiles although a `Dog[]` is not an `Animal[]`. In a `match` arm or an `if` body, `{` opens a block, so parenthesize a map literal there: `_ => ({ ...m, "k": 1 })`.
- **Tuples.** `let pair: (int, string) = (1, "a");` groups values with fixed, individually typed slots. Read with `pair.0` / `pair.1`, or destructure with `let (let n, let s) = pair;`. Slots cannot be reassigned. A one-element tuple needs a trailing comma: `(int,)` / `(1,)`.
- **Strings.** Backtick strings interpolate `${...}`; the old `#" "#` syntax is removed. Escape with `` \` `` / `\${`; nest with extra backticks.
- **Namespaces = folders, no imports.** A project's `.baml` files are in its `baml_src/`, and only there. Files directly in `baml_src/` are the `root` namespace, and every folder of BAML files inside it is a namespace named exactly like the folder: `baml_src/billing/` is `root.billing`, `baml_src/billing/stripe/` is `root.billing.stripe`. So folder names must be BAML names, and not keywords (`tests/`, not `test/`). A folder starting with `_` is not a namespace: its files belong to the namespace around it. A folder with its own `baml.toml` is a separate package. Same namespace = same scope: files share definitions with no import. To reach *another* namespace, use the **absolute** path `root.<ns>.<name>` (for example, `root.llm.Response`). Run a target by its namespace-relative path (`baml run agent.main`), but `baml run -e` evaluates in the root scope, so reach in with the absolute form: `baml run -e 'root.agent.main()'`. Keep namespaces as flat as practical, like Go packages.
- **Logging.** BAML has `log.info(..)`, `log.debug(..)`, `log.warn(..)`, and `log.error(..)`.
- **Reflection.** BAML has full reflection: `reflect.Type.of<T>()`, function signatures, `reflect.call_any`, and classes and enums built at runtime. `reflect.Package.current().globals()` maps each global (clients included) to its value; `get_global<T>(name)` / `find_global<T>(name)` read one by name. Explore it with `baml describe reflect`.

## Errors

- **Raise** with `throw baml.errors.InvalidArgument { message: "…" }` or an instance of your own class (error types are ordinary classes; the builtins are `baml.errors.*`: `InvalidArgument`/`ParseError`/`Io`/`Timeout`/…; `baml describe baml.errors`). Errors propagate implicitly; callers needn't re-declare.
- **`throws` is inferred.** Leave it off a function, a lambda, or a function-typed parameter (`f: () -> int` throws whatever the argument throws) and the compiler works it out. Write it to pin a contract (guideline 19): `-> T throws ErrType`, or `throws ErrType | _` to pin some types and infer the rest. It must be written on interface methods and on stored function types (a class field, an alias body, a list or map element).
- **`catch` for some, `catch_all` for all.** `expr catch (e) { baml.errors.ParseError => fallback }` handles a *specific* error and lets the rest propagate; `expr catch_all (e) { baml.errors.ParseError => fallback, _ => … }` must cover every error, for a workflow top / entrypoint. Don't return a default from a `_` arm: that hides a failure nobody planned for. Record `e` or rethrow it. Convert an error to text (`e.to_string()`) only where it is stored or shown; until then pass the value, so callers can still match on it.
- **Declare the errors callers must handle; avoid `throws unknown`.** Where a clause must be written (a stored function type, an interface method), declare the error type implementors must throw: `run: (string) -> string throws ToolFailed`. An implementor converts its own errors to that type, and a caller matches it with named arms. `throws unknown` is an anti-pattern: a caller can still let the error propagate, but the one that handles it needs a `_` arm, and a new error compiles silently. On a function with a body or a function-typed parameter, leave the clause off rather than write `throws unknown`. See guideline 30.
- **`baml.errors.UnknownError` is a fallback** for an error of unknown type that reaches you anyway, from code you don't control. Convert it at that boundary: `f(input) catch_all (e) { _ => throw baml.errors.UnknownError.from<ToolFailed>(e) }` throws `ToolFailed | baml.errors.UnknownError`. `from<T>(e)` returns a `T` unchanged, unwraps an `UnknownError` that holds a `T`, and wraps anything else; `T` can be a union (`from<A | B>`). `with_message<T>(e, "…")` also adds context, and `u.data` is the wrapped value. Prefer a declared error type where you can.
- **Pick the error type by how much is known.** A union when the set is known (`throws NotFound | Timeout`); a class generic over its error type when there is one per instance (`class Step<E> { run: () -> string throws E, }`); an associated type when there is one per implementor (`interface Store { type Error = never; function get(self, key: string) -> string throws Self.Error; }`, as `ai.Runner` does).
- **A panic is not an error.** `baml.sys.panic("…")` and runtime faults like a missing subscript raise a `baml.panics.*` value. It is not part of `throws`, and a `_` arm does not catch it, in `catch_all` either; only an arm that names a `baml.panics.*` class does (`baml.panics.Panic` names them all). `await` re-raises a spawned task's panic in the awaiter, and `all_settled` reports it as `Panicked`. For cleanup that must run, use `defer`: it runs on a panic too.
- **Error context.** `catch (e, ctx)` binds a **`baml.errors.Context`** alongside the error. An error thrown while handling another chains onto it, so `ctx.root_cause()` / `ctx.cause` walk back to the original failure and `ctx.to_string()` renders the whole chain (Python `__context__`-style).
- Throw for failures; return a union of classes when every outcome is a normal result, like the states of a job. See the [Style guidelines](#style-guidelines).

## Concurrency and resources

- **Concurrency = green threads.** `spawn { … }` returns a `Future`; `await` collects it. Combine many with `baml.future.all` / `all_settled` / `race` / `any`. `all_settled` returns `Success<T>`, `Failure<E>`, or `Panicked` for each input; input cancellation is a `Panicked` outcome. A task that throws or panics with nobody awaiting it is still reported: it fails `baml test` (as `testing::unhandled_spawn_error`) and `baml run`. Configure a spawn with a `with` clause: `spawn with limit, token { … }`. Each value listed is a `baml.spawn.Modifier` that transforms the plan the spawn builds, left to right. `baml.sync.Semaphore.new(n)` caps concurrency (excess spawns queue; a running task takes a slot with `sem.with(fn)`), `baml.spawn.CancelToken.new()` makes a token: `tok.cancel()` cancels every task spawned `with tok`, and awaiting one throws `baml.panics.Cancelled` (catchable); `tok.is_cancelled()` checks it, and `CancelToken.any([a, b])` fires when any input fires (cancelling it doesn't cancel the inputs). `baml.spawn.Root.new()` detaches the task from its spawner's cancellation. Use it to parallelize LLM and HTTP calls. `scope { … }` is a block that ends only when every task spawned directly in it has: it throws the error of a task nobody awaited, and cancels and waits for the tasks when an error leaves it. Tasks run in parallel even between awaits, so guard state they share with a `baml.sync.Semaphore.new(1)` kept beside it and `sem.with(() -> { ... })` around every use (not re-entrant: a nested `with` on the same semaphore waits forever). `baml describe spawn` / `baml describe scope` / `baml describe baml.sync` / `baml describe baml.future`.
- **Resource safety.** `defer { … }` runs a block at scope exit, LIFO, on *every* path (return / throw / panic / fall-through), like Go. A class method named `function drop(self) -> void` is a **finalizer**: it runs at most once per instance whether you call it, `defer` it, or the GC reclaims it.

## Tracing

Every `baml run` and `baml test` records what ran, and `baml local recordings query` reads it back (see [Debugging a recorded call](#debugging-a-recorded-call)).

- **Spans and timing.** A recording keeps a call as a *span* or as *timing*. A span is one row of the `spans` table, with its parent, times, status and captured values. A timing call adds to its function's totals in `profiler` and keeps no row and no values. Functions are timing by default. A root call and every `spawn` are spans of type `future`.
- **Make a function a span** with a directive above its declaration: `/// baml:$trace=trace.span`. `trace.empty_span` (a span without values), `trace.timing` and `trace.hidden` are the other choices.
- **Or choose per call.** Every function takes a hidden `$trace` parameter, passed by name: `fee(paid, $trace = trace.span())`. `trace.context(distinct_id = …, metadata = {…})` labels the call and everything it runs; `spans` serves the labels as `context_distinct_id` and `context_metadata['phase']`. Builders chain: `trace.context(…).span()`.
- **What a span captures.** `trace.span()` captures the call's inputs and output (`input_args`, `output_value`). `inputs = false` or `output = false` leaves one out, and `trace.empty_span()` leaves out both. When a call throws or panics, the innermost span the error escapes records it as `error_value`. An outer span records it again only with `error = true`, and `error = false` passes it to the next span out. A cancelled span records no error. A failed future, a failed root call included, carries the error that escaped it. `http_bodies = false` in `baml.toml` keeps every error value out, since an error can quote a response body. A timing call captures nothing.
- **Keep a value out** with `@trace.Redact` before a class field or before a class. A recording holds a marker in its place wherever the value would be captured. Redaction does not follow copies: a value copied out of a redacted field into a plain string or another field is recorded as that copy.

```baml
class Account {
    name: string,
    @trace.Redact
    api_key: string,
}

/// baml:$trace=trace.span
function charge(account: Account, cents: int) -> int {
    cents
}

function fee(cents: int) -> int {
    cents / 100
}

function checkout(account: Account) -> int {
    let paid = charge(account, 500);
    let billing = trace.context(distinct_id = account.name, metadata = {
        "phase": "billing",
    });
    paid + fee(paid, $trace = billing.span())
}

test "checkout charges and adds the fee" {
    let account = Account {
        name: "ann",
        api_key: "sk-1",
    };
    assert.equal(checkout(account), 505);
}
```

`baml describe '$trace'` / `baml describe trace` / `baml describe trace.Redact`.

## LLM calls

An LLM call is an ordinary function that builds an `ai.FunctionSpec<Out>` and runs it. There is no special syntax: a body of `client:` / `prompt:` fields and the `F@spec` / `F@stream` / `F@parse` companions were removed.

```baml
class Resume {
    name: string,
}

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    own render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> |own render| {
        render(ai.Context {
            client: ai.ContextClient {
                name: "",
                provider: "",
                default_role: "user",
                allowed_roles: ["system", "user", "assistant"],
            },
            tags: {},
            _output_format: output_format,
        })
    }
}

function Extract_spec(raw: string) -> ai.FunctionSpec<Resume> {
    ai.FunctionSpec<Resume> {
        spec_name: "Extract",
        target_function: Extract,
        args: { "raw": raw },
        default_client: openai.ResponsesClient.new(model = "gpt-6-luna"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Extract. ${ctx.output_format()}\n${raw}`),
    }
}

function Extract(raw: string, own client: ai.Client? = null) -> Resume {
    Extract_spec(raw).call(client = own client)
}
```

- **`Out` is the schema** the model must produce (`class`, `enum`, literal union, `string[]`, `T?`). Structured output is just a typed value; hand it to ordinary code.
- **Prompts are `prompt` templates with `${...}` interpolation.** `ctx` and `role(...)` are in scope. **Always inject `${ctx.output_format()}`** for a structured return. `from_prompt` above adapts a template to the spec; declare it once per project.
- **Tools** go in the spec: `toolbox: ai.tools.Toolbox.new([ai.tools.tool(lookup)])`. Pass an empty list for none.
- **A host SDK skips a function with a parameter it cannot represent**, and `ai.Client` is one. Export a function without the `client` parameter.
- **Bind a client value with `const`.** `const Fast = openai.ResponsesClient.new(model = "…", api_key = env.OPENAI_API_KEY);`. Anything implementing `ai.Client` works (`openai.ResponsesClient`, `openai.ChatClient`, `anthropic.Client`, …; constructor parameters differ by provider). `api_key` and `base_url` accept `ai.Credential`: a literal string, `null` for the provider default, or a late-bound `env.NAME` reference resolved at request time. Compose reliability by **wrapping**: `ai.clients.Retry.new(inner = c, max_attempts = 3)` and `ai.clients.RoundRobin.new(members = […])` have `.new`, but `ai.clients.Fallback { members: […] }` does **not**; construct it as a class literal. Then set `default_client: Fast` in the spec; `ai.clients.resolve("openai/gpt-6-luna")` turns a runtime string into a client. `baml describe openai` / `baml describe ai.Credential` / `baml describe ai.clients`.
- **Shape the schema with attributes, written before the field, enum variant, class or enum they annotate.** `@sap.Description(text = "…")` adds a `///` hint the model sees in `${ctx.output_format()}`; `@sap.Alias(name = "name")` renames the emitted JSON key. Stack them: `@sap.Alias(name = "labels") @sap.Description(text = "…") tags: string[]`, or one per line, which is how `baml fmt` writes them. On output types, `///` comments, `@sap.Description`, and enum names all render into `ctx.output_format()`, so editing them edits the prompt; put notes in `//` comments.

### Running a spec

An `ai.FunctionSpec<Out>` is unrun and immutable:
- `.call(client = c)` runs it: shorthand for `ai.Agent.new(client = c).run(spec).value`.
- `ai.stream.from_spec<Out>(spec, client = c)` runs it as an `ai.stream.Stream<Out>`.
- `.build_request(client = c)` returns the provider HTTP request with no I/O; use it to test prompts and clients.
- `.parse(reply)` parses a saved reply.
- `.prompt()` and `.output_type()` inspect it.

`ai.Agent.new(max_steps = 12, schema_attempts = 1, client = null, tool_errors = ai.tools.ErrorMode.Report, on_event = null)` is the default loop. It runs the model's tool calls in parallel. By default a reply that won't parse throws `ai.errors.ParseFailed` carrying that reply, after one request; pass `schema_attempts = 2` or more to re-ask with a correction first (re-asks don't count as steps). It returns `ai.RunResult { value, journal, usage }`.

`on_event` (on `Agent.new` or `.call`) receives each `ai.events.Event` as it happens:
- `RunStarted`
- `UserMessage` and `AssistantMessage`
- `ToolRequested`, `ToolCompleted`, and `ToolFailed`
- `ModelCall`, with the model's usage, its timing, and the raw HTTP request and response
- `FinalProduced`

Use it for logs, progress, and cost. A listener that throws can't fail the run (`ai.events.guard`).

To add cross-cutting behavior (metering, caching, replay, budgets), write a class that `implements ai.Runner { type Error = …; function run<Out>(self, spec: ai.FunctionSpec<Out>) -> ai.RunResult<Out> throws Self.Error }`, usually wrapping an inner `ai.Agent`. To fake or wrap a model, write one that `implements ai.Client { requested_model, provider, render, invoke }`. Pass either wherever a client or runner is taken, and keep prompts free of that plumbing.

### Debugging a recorded call

Runs record their calls. Mark a function `/// baml:$trace=trace.span` to record its inputs, output, error and type arguments (see [Tracing](#tracing)). A failed call's error is recorded on the innermost span that does not pass `error = false`, and a failed future records the error that escaped it. Neither is recorded when `baml.toml` sets `http_bodies = false` (see [Tracing](#tracing)). `baml local recordings query` answers SQL over them (`baml local recordings schema` lists the tables). To turn a failing call into a test:

```bash
# 1. Find the call.
baml local recordings query "SELECT span_id, input_args, error_value FROM spans
  WHERE span_name = 'user.Extract' AND error_value IS NOT NULL ORDER BY start_time DESC LIMIT 1"
# 2. Its types as BAML code, classes and enums built at run time included.
#    baml_code also takes an instance or enum value: input_args['row'].
baml local recordings query "SELECT baml_code(type_args['T']) FROM spans WHERE span_id = '<span_id>'"
# 3. The model's raw HTTP response, from the request under the call.
baml local recordings query "SELECT network_event_values FROM spans
  WHERE span_type = 'network_span' AND parent_span_id = '<span_id>' ORDER BY start_time"
```

`baml_code` returns a block whose value is the recorded type: bind it with `let type`. Replay the model's reply with `sap.parse`, so the test never calls the model:

```baml
class Row {
    name: string,
    qty: int,
}

test "Extract parses the recorded reply" {
    // Step 2's output: a block whose value is the recorded type.
    let t = { reflect.Type.of<Row>() };
    let type T = t;
    // Step 3's message text. `sap.parse` replays it, so the test never calls the model.
    let row = sap.parse<T>(`{"name": "widget", "qty": 3}`);
    assert.equal(row, Row {
        name: "widget",
        qty: 3,
    })
}
```

## Tests

- **Shape:** lone `test "name" { ... }` (no wrapper); `testset` only GROUPS. Asserts (only 6): `assert.equal`/`approx_equal`/`is_true`/`is_type`/`not_null`/`contains`. `assert.equal` compares **structurally** (deep, across classes/arrays/maps), and so does plain `==`, which is the bool form. `assert.equal` is *exact* on floats; use `assert.approx_equal(actual, expected, eps)` for computed ones. Last assert: no trailing `;`.
- **Running:** canonical IDs are `root::TestName` for a top-level test and `root::Testset::TestName` inside a testset. Run one with `baml test -i "root::TestName"` (`-x` to exclude); `baml test --list` prints valid selectors.
- **Test the pure code, not the model.** Unit-test orchestration/post-processing on literal data with `assert.*`. Running a spec in a `test` with a live client makes a real request. To test prompts, requests, and parsing offline, use the spec's `.prompt()`, `.build_request()` and `.parse()`, or a fake client that implements `ai.Client` (see [Running a spec](#running-a-spec)).

## Examples

### Example 1: LLM call + glue (schema, attributes, client, backtick prompt, post-processing)

```baml
// The return type IS the schema; @sap.Description/@sap.Alias shape what the model sees.
enum Priority {
    High,
    Low,
}

class LineItem {
    name: string,
    amount: float,
    priority: Priority,

    implements baml.Clone {}
}

class Invoice {
    @sap.Alias(name = "seller")
    vendor: string,
    @sap.Description(text = "invoice state")
    status: "draft" | "final",
    items: LineItem[],
    note: string?,
}

// Clients are ordinary values implementing `ai.Client`.
// `env.OPENAI_API_KEY` is a late-bound reference resolved when a request runs.
function fast_client() -> ai.Client {
    openai.ResponsesClient.new(model = "gpt-6-luna", api_key = env.OPENAI_API_KEY)
}

// Compose reliability by wrapping a client. `Retry`/`RoundRobin` have `.new(...)`;
// `Fallback` has no `.new`, so construct it as a class literal.
function reliable_client() -> ai.Client {
    ai.clients.Retry.new(inner = fast_client(), max_attempts = 3)
}

function safe_client() -> ai.Client {
    ai.clients.Fallback {
        members: [
            reliable_client(),
            anthropic.Client.new(model = "claude-sonnet-5-5"),
        ],
    }
}

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    own render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> |own render| {
        render(ai.Context {
            client: ai.ContextClient {
                name: "",
                provider: "",
                default_role: "user",
                allowed_roles: ["system", "user", "assistant"],
            },
            tags: {},
            _output_format: output_format,
        })
    }
}

function Extract_spec(raw: string) -> ai.FunctionSpec<Invoice> {
    ai.FunctionSpec<Invoice> {
        spec_name: "Extract",
        target_function: Extract,
        args: { "raw": raw },
        default_client: reliable_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Extract the invoice. ${ctx.output_format()}\n${raw}`),
    }
}

function Extract(raw: string, own client: ai.Client? = null) -> Invoice {
    Extract_spec(raw).call(client = own client)
}

// Structured output is just a typed value - hand it to ordinary code.
// Closure params/return infer from context; only the -> is required.
// `min_amount` has a default - omit it, or pass it by name (`min_amount = 10.0`).
function high_total(inv: Invoice, min_amount: float = 0.0) -> float {
    inv.items
        .filter((i) -> {
            i.priority == Priority.High && i.amount >= min_amount
        })
        .reduce((a, i) -> { a + i.amount }, 0.0)
}

test "post-process a literal Invoice - no model call" {
    let inv = Invoice {
        vendor: "Acme",
        status: "final",
        note: null,
        items: [
            LineItem {
                name: "srv",
                amount: 900.0,
                priority: Priority.High,
            },
            LineItem {
                name: "mug",
                amount: 12.0,
                priority: Priority.Low,
            },
        ],
    };
    assert.equal(high_total(inv), 900.0); // default min_amount = 0.0
    assert.equal(high_total(inv, min_amount = 1000.0), 0.0); // keyword arg
    // `Extract_spec(...)` binds the call without running it; `.parse` reads a saved reply.
    let parsed =
        Extract_spec("raw").parse(`{"seller":"Acme","status":"draft","items":[],"note":null}`);
    assert.equal(parsed.vendor, "Acme")
}
```

### Example 2: the language (methods, static constructors, interpolation, closures, maps, json, errors)

```baml
// BAML is a real language - no LLM here.
enum Tier {
    Free,
    Pro,
}

class User {
    name: string,
    mut tier: Tier,
    mut score: int,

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

    // `mut` fields can be mutated in place through `mut self`; a side-effect method returns void
    function celebrate(mut self) -> void {
        self.score += 100;
    }
}

// inferred closures; sort_by_key; optional chaining + ?? over a possibly-null .at
function top_label(mut us: User[]) -> string {
    us.sort_by_key((u) -> { 0 - u.score }).at(0)?.label() ?? "none"
}

// map<string,int>: .get ?? default; explicit .to_string()
function tier_counts(us: User[]) -> map<string, int> {
    let counts: map<string, int> = {};
    for (borrow u in us) {
        counts.set(
            u.tier.to_string(),
            (counts.get(u.tier.to_string()) ?? 0) + 1,
        );
    }
    counts
}

// baml.json: decode<T>(text) and to<T>(j) read, stringify(v) and from(v) -> json write.
// Options by name: naming = baml.json.Naming.Aliased (use @sap.Alias names), indent = 2 or "\t",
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
    own us = [User.new("ada", 90), User.new("bo", 30)];
    log.info(us);
    assert.equal(top_label(mut us), "ADA:90");
    assert.equal(tier_counts(us).get("Pro") ?? 0, 2);
    own kit = User.new("kit", 5);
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

### Example 3: interfaces (shared behavior, default method, dynamic dispatch, `requires`)

```baml
interface Animal {
    function sound(self) -> string throws never;
    // default method
    function describe(self) -> string throws never {
        `${self.sound()}!`
    }
}

// Every Pet is an Animal, so Pet's defaults can call Animal's methods.
interface Pet requires Animal {
    function pet_name(self) -> string throws never;
    function greet(self) -> string throws never {
        `${self.pet_name()}: ${self.describe()}`
    }
}

class Dog {
    name: string,
    implements Animal {
        function sound(self) -> string {
            "woof"
        }
    }
    // needs `implements Animal` too
    implements Pet {
        function pet_name(self) -> string {
            self.name
        }
    }
}

class Cat {
    indoor: bool,
    implements Animal {
        function sound(self) -> string {
            "meow"
        }
        // override
        function describe(self) -> string {
            `quiet ${self.sound()}`
        }
    }
}

// an Animal[] holds any implementor; calls dispatch dynamically
function chorus(animals: Animal[]) -> string {
    animals.map((a) -> { a.describe() }).join(" ")
}

test "interfaces" {
    let animals: Animal[] = [Dog { name: "Rex" }, Cat { indoor: true }];
    assert.equal(chorus(animals), "woof! quiet meow");
    let pet: Pet = Dog { name: "Rex" };
    assert.equal(pet.greet(), "Rex: woof!");
    assert.equal(pet.sound(), "woof") // Animal's methods, through Pet
}
```

### Example 4: pattern matching (`match` over values + types, `is`, `if let`)

```baml
// One class per state; a union of them is matched exhaustively.
class Queued {}

class Retrying {
    attempt: int,
}

class Done {
    result: string,
}

type Job = Queued | Retrying | Done;

const MAX_ATTEMPTS = 3;

function status(job: Job) -> string {
    match (job) {
        Queued => "queued", // class pattern, no binding
        Done { result: "" } => "done, empty", // literal field
        borrow d: Done => `done: ${d.result}`, // typed binding (matches + narrows)
        Retrying { attempt: borrow n } if n >= MAX_ATTEMPTS => "giving up", // destructure + guard
        Retrying { attempt: borrow n } => `retry ${n}`,
    }
}

function classify(n: int) -> string {
    match (n) {
        0 => "zero",
        1 | 2 | 3 => "small", // or-pattern
        borrow x if x < 0 => "neg", // binding + guard
        _ => "big", // wildcard
    }
}

// `is` -> bool (and narrows)
function finished(jobs: Job[]) -> int {
    jobs.reduce(
        (n, j) -> {
            if (j is Done) {
                n + 1
            } else {
                n
            }
        },
        0,
    )
}

// `if let PATTERN = expr { } else { }` binds and narrows in one step
function result_or_empty(job: Job) -> string {
    if let d: Done = job {
        d.result
    } else {
        ""
    }
}

test "patterns" {
    assert.equal(status(Queued {}), "queued");
    assert.equal(status(Done { result: "" }), "done, empty");
    assert.equal(status(Done { result: "ok" }), "done: ok");
    assert.equal(status(Retrying { attempt: 3 }), "giving up");
    assert.equal(status(Retrying { attempt: 1 }), "retry 1");
    assert.equal(classify(2), "small");
    assert.equal(classify(-5), "neg");
    assert.equal(
        finished([Queued {}, Done { result: "a" }, Done { result: "b" }]),
        2,
    );
    assert.equal(result_or_empty(Done { result: "ok" }), "ok");
    assert.equal(result_or_empty(Queued {}), "")
}
```

### Example 5: resource safety + structured concurrency (defer, drop, error context, spawn options, futures, while-let)

```baml
class DbConn {
    log: baml.sync.Mutex<string[]>,
    // `baml.Drop` runs deterministically when the owned value leaves scope.
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.with((mut xs) -> {
                xs.push("closed");
            });
        }
    }
}

function use_conn() -> string[] {
    let log = baml.sync.Mutex.new<string[]>([]);
    {
        let c = DbConn { log: log.clone() };
        defer {
            c.log.with((mut xs) -> {
                xs.push("commit");
            });
        } // deferred blocks run LIFO at scope exit,
        c.log.with((mut xs) -> {
            xs.push("query");
        });
    };
    log.with((mut xs) -> { xs.clone() }) // ["query", "commit", "closed"]
}

function fail_a() -> string {
    throw baml.errors.Io {
        message: "disk full",
    };
}

function fail_b() -> string {
    throw baml.errors.InvalidArgument {
        message: "bad retry config",
    };
}

// `catch (e, ctx)` binds the error AND its baml.errors.Context; throwing while handling
// chains the new error onto the one being handled, so root_cause() walks to the origin.
function root_cause_demo() -> string {
    fail_a() catch (e, ctx) {
        baml.errors.Io => {
            fail_b() catch (e2, ctx2) {
                baml.errors.InvalidArgument => {
                    match (ctx2.root_cause().error) { // ctx.to_string() renders the full chain
                        borrow io: baml.errors.Io => io.message, // "disk full" - the original cause
                        _ => "unknown",
                    }
                },
            }
        },
    }
}

// spawn returns a Future inside a `scope`; baml.future.all/all_settled/race/any combine many.
function concurrent_squares(xs: int[]) -> int {
    scope {
        // all run concurrently
        own futures = [];
        for (let x in xs) {
            futures.push(spawn { x * x });
        }
        let squares = await baml.future.all(own futures);
        squares.reduce((a, b) -> { a + b }, 0)
    }
}

// The same shape parallelizes HTTP and LLM calls: results come back in order.
function fetch_all(urls: string[]) -> string[] {
    scope {
        own futures = [];
        for (let u in urls) {
            futures.push(spawn { baml.http.fetch(u).text() });
        }
        await baml.future.all(own futures)
    }
}

// Each value after `with` is a `baml.spawn.Modifier`: a Semaphore caps concurrency (excess
// spawns queue), a CancelToken cancels cooperatively, a Root detaches from the spawner.
function rate_limited() -> int {
    scope {
        let g = baml.sync.Semaphore.new(2);
        let a = spawn with g { 1 };
        let b = spawn with g { 2 };
        (await a) + (await b)
    }
}

// Cancelling a token cancels its tasks; awaiting one throws baml.panics.Cancelled.
function cancel_demo() -> int {
    scope {
        let tok = baml.spawn.CancelToken.new();
        let slow = spawn with tok {
            baml.sys.sleep(baml.time.Duration.from_seconds(60n));
            42
        };
        tok.cancel();
        (await slow) catch (e) {
            baml.panics.Cancelled => 0,
        }
    }
}

// while-let drains an optional-returning source; the loop exits when the pattern fails.
function drain(own stack: string[]) -> string {
    let out: string[] = [];
    while let item: string = stack.pop() {
        out.push(item);
    }
    out.join("")
}

test "resources + concurrency" {
    assert.equal(use_conn(), ["query", "commit", "closed"]);
    assert.equal(root_cause_demo(), "disk full");
    assert.equal(concurrent_squares([1, 2, 3]), 14);
    assert.equal(rate_limited(), 3);
    assert.equal(cancel_demo(), 0);
    assert.equal(drain(["a", "b", "c"]), "cba")
}
```

## Style guidelines

ALWAYS follow these guidelines. Each entry shows a bad form and a good form. **Gap** marks a workaround for something BAML doesn't have yet.

Entries 12, 14, 17, 18, and 22 add structure. Apply them where the structure removes duplication or encodes an invariant the program relies on, not to one-off code.

### 1. Name repeated values

Repeated literals drift apart, and readers can't tell which ones are the same.

Bad:

```baml
function page(xs: string[]) -> string[] {
    xs.slice(0, 25)
}

function is_full(xs: string[]) -> bool {
    xs.length() >= 25
}
```

Good:

```baml
const PAGE_SIZE = 25;

function page(xs: string[]) -> string[] {
    xs.slice(0, PAGE_SIZE)
}

function is_full(xs: string[]) -> bool {
    xs.length() >= PAGE_SIZE
}
```

### 2. Throw instead of returning error fields

Callers can ignore an `error` field. They can't ignore `throws`.

Bad:

```baml
class Result {
    value: string?,
    error: string?,
}

function lookup(domain: string) -> Result {
    if (!domain.includes(".")) {
        return Result {
            value: null,
            error: "bad domain",
        };
    }
    Result {
        value: domain,
        error: null,
    }
}
```

Good:

```baml
function lookup(domain: string) -> string throws baml.errors.InvalidArgument {
    if (!domain.includes(".")) {
        throw baml.errors.InvalidArgument {
            message: "bad domain",
        };
    }
    domain
}
```

### 3. Prefer a functional style, especially on containers

Transform arrays with `filter`, `map`, and friends instead of looping and mutating
an accumulator. Each step says what it does, and there's no state to track.

Bad:

```baml
class User {
    name: string,
    active: bool,
}

function active_names(users: User[]) -> string[] {
    let out: string[] = [];
    for (borrow u in users) {
        if (u.active) {
            out.push(u.name);
        }
    }
    out
}
```

Good:

```baml
class User {
    name: string,
    active: bool,

    implements baml.Clone {}
}

function active_names(users: User[]) -> string[] {
    users.filter((u) -> { u.active }).map((u) -> { u.name })
}
```

### 4. Use `match` instead of `if` chains

`match` is exhaustive, so a new variant is a compile error instead of a silent fallthrough.

Bad:

```baml
enum Color {
    Red,
    Green,
}

function hex(c: Color) -> string {
    if (c == Color.Red) {
        "#f00"
    } else {
        "#0f0"
    }
}
```

Good:

```baml
enum Color {
    Red,
    Green,
}

function hex(c: Color) -> string {
    match (c) {
        Color.Red => "#f00",
        Color.Green => "#0f0",
    }
}
```

### 5. Use truthiness

`null`, `false`, `0`, and empty strings and collections are falsy.

Bad:

```baml
function greet(name: string?) -> string {
    if (name != null && name.length() > 0) {
        return `hi ${name}`;
    }
    "hi"
}
```

Good:

```baml
function greet(name: string?) -> string {
    if (name) {
        return `hi ${name}`;
    }
    "hi"
}
```

### 6. Use template strings instead of `+`

Bad:

```baml
function greet(name: string) -> string {
    "hi " + name + "!"
}
```

Good:

```baml
function greet(name: string) -> string {
    `hi ${name}!`
}
```

### 7. Prefer the standard library to handwritten code

The stdlib is tested, and readers already know what it does. A local helper has to be read
to be trusted.

Bad:

```baml
function has_prefix(s: string, prefix: string) -> bool {
    s.length() >= prefix.length() && s.slice(0, prefix.length()) == prefix
}

function is_secure(url: string) -> bool {
    has_prefix(url, "https://")
}
```

Good:

```baml
function is_secure(url: string) -> bool {
    url.starts_with("https://")
}
```

### 8. Say what a regex matches

At minimum, a comment with what it matches and an example. For long regexes, verbose mode
(`(?x)`) lets you split it up and comment each part.

Bad:

```baml
function is_ticket_id(text: string) -> bool {
    baml.regex.new(`^[A-Z]{2,5}-\\d+$`).has_match(text)
}
```

Good:

```baml
function is_ticket_id(text: string) -> bool {
    // A ticket ID like "BAML-1024": 2 to 5 capital letters, a dash, then digits.
    baml.regex.new(`^[A-Z]{2,5}-\\d+$`).has_match(text)
}
```

### 9. Use a class instead of a joined string

Bad:

```baml
function contact_key(name: string, email: string) -> string {
    `${name}|${email}`
}
```

Good:

```baml
class ContactKey {
    name: string,
    email: string,
}
```

### 10. Use a closed type for fixed sets of values

`string` accepts typos. Use an enum or a literal union.

Bad:

```baml
class Ticket {
    status: string,
}

function is_open(t: Ticket) -> bool {
    t.status == "open"
}
```

Good:

```baml
enum Status {
    Open,
    Closed,
}

class Ticket {
    status: Status,
}

function is_open(t: Ticket) -> bool {
    t.status == Status.Open
}
```

### 11. Use literal unions for raw values, enums for concepts

Use a literal union when the strings themselves are the data: wire formats, protocol values,
or a small option on one function. Use an enum for a concept that shows up across the
codebase, or that needs methods or interfaces. Both work with `match`.

Bad:

```baml
enum Method {
    Get,
    Post,
}

function request_line(method: Method, path: string) -> string {
    let verb = match (method) {
        Method.Get => "GET",
        Method.Post => "POST",
    };
    `${verb} ${path}`
}
```

Good:

```baml
function request_line(method: "GET" | "POST", path: string) -> string {
    `${method} ${path}`
}
```

### 12. Throw error classes with data, not strings

Callers can match on a class and read its fields. Put the data that explains the failure in
fields, and build the message in `to_string` instead of storing it.

Bad:

```baml
function load(users: map<string, string>, id: string) -> string {
    users.get(id) ?? throw `no user with id ${id}`
}
```

Good:

```baml
class UserNotFound {
    id: string,

    implements baml.ToString {
        function to_string(self) -> string {
            `no user with id ${self.id}`
        }
    }
}

function load(users: map<string, string>, id: string) -> string throws UserNotFound {
    users.get(id) ?? throw UserNotFound { id: id }
}
```

### 13. Use time methods instead of nanoseconds

Bad:

```baml
function elapsed_ms(start: baml.time.Instant) -> bigint {
    (baml.time.Instant.now().to_timestamp_nanoseconds() - start.to_timestamp_nanoseconds())
        / 1000000n
}
```

Good:

```baml
function elapsed_ms(start: baml.time.Instant) -> bigint {
    start.elapsed().to_milliseconds()
}
```

### 14. Validate in a constructor

Check once, then pass the validated type around.

Bad:

```baml
function record(score: float) -> string {
    if (score < 0.0 || score > 1.0) {
        return "invalid";
    }
    `recorded ${score}`
}
```

Good:

```baml
class Score {
    value: float,

    function new(value: float) -> Self throws baml.errors.InvalidArgument {
        if (value < 0.0 || value > 1.0) {
            throw baml.errors.InvalidArgument {
                message: "score out of range",
            };
        }
        Score { value: value }
    }
}

function record(score: Score) -> string {
    `recorded ${score.value}`
}
```

### 15. Throw instead of returning sentinel values

`-1`, `""`, and `null` meaning "failed" look like real values, so callers forget to check.

Bad:

```baml
function parse_port(text: string) -> int {
    int.parse(text) catch (e) {
        _ => -1,
    }
}
```

Good:

```baml
function parse_port(text: string) -> int throws baml.errors.ParseError {
    int.parse(text)
}
```

### 16. Catch where you can recover

Don't let one bad item fail the whole batch.

Bad:

```baml
class NotFound {
    id: string,
}

function lookup(id: string) -> string throws NotFound {
    if (!id) {
        throw NotFound { id: id };
    }
    id
}

function lookup_all(ids: string[]) -> string[] throws NotFound {
    ids.map((id) -> { lookup(id) })
}
```

Good:

```baml
class NotFound {
    id: string,
}

function lookup(id: string) -> string throws NotFound {
    if (!id) {
        throw NotFound { id: id };
    }
    id
}

function lookup_all(ids: string[]) -> string[] {
    ids.filter_map((id) -> {
        lookup(id) catch (e) {
            NotFound => null,
        }
    })
}
```

### 17. Put functions in classes

Most functions belong to a class: the one whose data they work on. Keep free functions for
small utilities shared across classes. Functions that take the same arguments are a sign
of a missing class.

Bad:

```baml
function save(dir: string, name: string, body: string) -> void throws baml.errors.Io {
    baml.fs.write(`${dir}/${name}`, body);
}

function load(dir: string, name: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.read(`${dir}/${name}`)
}
```

Good:

```baml
class Store {
    dir: string,

    function path(self, name: string) -> string {
        `${self.dir}/${name}`
    }

    function save(self, name: string, body: string) -> void throws baml.errors.Io {
        baml.fs.write(self.path(name), body);
    }

    function load(self, name: string) -> string throws baml.errors.Io | baml.errors.ParseError {
        baml.fs.read(self.path(name))
    }
}
```

### 18. Implement builtin interfaces instead of ad-hoc methods

Implement `ToString`, `Compare`, `ToJson`, `FromJson`, and the others instead of inventing
method names. Then `<`, `${}` interpolation, and `sort` work on your type like they do on
builtins. Write the `implements` block inside the class, next to the data it uses.

Bad:

```baml
class Version {
    major: int,
    minor: int,

    function label(self) -> string {
        `${self.major}.${self.minor}`
    }

    function older_than(self, other: Version) -> bool {
        self.major < other.major || (self.major == other.major && self.minor < other.minor)
    }
}
```

Good:

```baml
class Version {
    major: int,
    minor: int,

    implements baml.ToString {
        function to_string(self) -> string {
            `${self.major}.${self.minor}`
        }
    }

    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering {
            if (self.major != other.major) {
                self.major.cmp(other.major)
            } else {
                self.minor.cmp(other.minor)
            }
        }
    }
}
```

### 19. Pin `throws` on your public API

The errors a function throws are part of its contract, like its return type. If `throws` is
inferred, a change deep in the call tree can add a new error that reaches your users with no
change to the signature. Pin it on functions other packages or the generated SDK call, so
that change is a compile error instead. Leave it inferred on internal helpers.

Pin explicit types, never `throws unknown`: it accepts every later change, which is what
pinning is there to prevent (guideline 30).

Bad:

```baml
function parse_age(text: string) -> int {
    int.parse(text)
}
```

Good:

```baml
function parse_age(text: string) -> int throws baml.errors.ParseError {
    int.parse(text)
}
```

### 20. Model states as a union, not optional fields

Optional fields that are "only set when..." allow combinations that make no sense, like a
job with both a result and an error. One class per state makes them unrepresentable.

Bad:

```baml
class Job {
    result: string?,
    error: string?,
}

function describe(job: Job) -> string {
    let result = job.result;
    let error = job.error;
    if (error) {
        `failed: ${error}`
    } else if (result) {
        `done: ${result}`
    } else {
        "running"
    }
}
```

Good:

```baml
class Running {}

class Done {
    result: string,
}

class Failed {
    error: string,
}

type Job = Running | Done | Failed;

function describe(job: Job) -> string {
    match (job) {
        Running => "running",
        borrow d: Done => `done: ${d.result}`,
        borrow f: Failed => `failed: ${f.error}`,
    }
}
```

### 21. Use one generic function instead of copies that differ by output type

Bad:

```baml
class Summary {
    text: string,
}

class Outline {
    points: string[],
}

function parse_summary(reply: string) -> Summary {
    sap.parse<Summary>(reply)
}

function parse_outline(reply: string) -> Outline {
    sap.parse<Outline>(reply)
}
```

Good:

```baml
function parse_reply<Output>(reply: string) -> Output {
    sap.parse<Output>(reply)
}
```

### 22. Put per-type behavior in an interface, not a `match`

When several classes each compute something their own way, give each class a method through
a shared interface. Each class's logic stays with the class, and a new class is one new
implementation instead of a new arm in every `match`.

Bad:

```baml
class Square {
    side: float,
}

class Rect {
    width: float,
    height: float,
}

function area(shape: Square | Rect) -> float {
    match (shape) {
        borrow s: Square => s.side * s.side,
        borrow r: Rect => r.width * r.height,
    }
}
```

Good:

```baml
interface Shape {
    function area(self) -> float throws never;
}

class Square {
    side: float,

    implements Shape {
        function area(self) -> float {
            self.side * self.side
        }
    }
}

class Rect {
    width: float,
    height: float,

    implements Shape {
        function area(self) -> float {
            self.width * self.height
        }
    }
}
```

### 23. Exit early instead of nesting

`?? throw` and `?? return` handle the missing case on one line, and the rest of the function
stays flat.

Bad:

```baml
class UserNotFound {
    id: string,
}

class BadEmail {
    email: string,
}

function email_domain(emails: map<string, string>, id: string) -> string
    throws UserNotFound | BadEmail
{
    let email = emails.get(id);
    if (email) {
        let domain = email.split("@").at(1);
        if (domain) {
            domain
        } else {
            throw BadEmail { email: email };
        }
    } else {
        throw UserNotFound { id: id };
    }
}
```

Good:

```baml
class UserNotFound {
    id: string,
}

class BadEmail {
    email: string,
}

function email_domain(emails: map<string, string>, id: string) -> string
    throws UserNotFound | BadEmail
{
    let email = emails.get(id) ?? throw UserNotFound { id: id };
    email.split("@").at(1) ?? throw BadEmail { email: email }
}
```

### 24. Catch the errors you can handle, not everything

`_` also catches failures you didn't plan for. Name the errors you can recover from and let
the rest propagate. Where a `_` arm is needed, record or rethrow the error in it; don't return
a default.

Bad:

```baml
const DEFAULT_SETTINGS = "{}";

function load_settings(path: string) -> string {
    baml.fs.read(path) catch (e) {
        _ => DEFAULT_SETTINGS,
    }
}
```

Good:

```baml
const DEFAULT_SETTINGS = "{}";

function load_settings(path: string) -> string throws baml.errors.ParseError {
    baml.fs.read(path) catch (e) {
        baml.errors.Io => DEFAULT_SETTINGS,
    }
}
```

### 25. End with the result; use `return` only to exit early

Bad:

```baml
function label(n: int) -> string {
    if (n < 0) {
        return "negative";
    }
    return `${n}`;
}
```

Good:

```baml
function label(n: int) -> string {
    if (n < 0) {
        return "negative";
    }
    `${n}`
}
```

### 26. Write multi-line strings as indented backtick literals

The compiler strips the common indentation and the leading and trailing blank lines, so the
string reads the way it prints.

Bad:

```baml
function usage() -> string {
    "usage: tool [options]\n  -h  show help\n  -v  verbose"
}
```

Good:

```baml
function usage() -> string {
    `
        usage: tool [options]
          -h  show help
          -v  verbose
    `
}
```

### 27. Throw on invalid input instead of substituting a default

A placeholder like `"untitled"` hides the bug and spreads bad data.

Bad:

```baml
class Tag {
    name: string,

    function new(name: string) -> Self {
        if (!name) {
            return Tag { name: "untitled" };
        }
        Tag { name: name }
    }
}
```

Good:

```baml
class Tag {
    name: string,

    function new(name: string) -> Self throws baml.errors.InvalidArgument {
        if (!name) {
            throw baml.errors.InvalidArgument {
                message: "tag name is empty",
            };
        }
        Tag { name: name }
    }
}
```

### 28. Use `is` with an or-pattern instead of `==` chains

`is` takes any pattern, so one test covers several values. The subject is written and read once.

Bad:

```baml
enum UserKind {
    Admin,
    Moderator,
    Helper,
    Member,
}

class User {
    name: string,
    kind: UserKind,
}

function is_staff(user: User) -> bool {
    user.kind == UserKind.Admin || user.kind == UserKind.Moderator || user.kind == UserKind.Helper
}
```

Good:

```baml
enum UserKind {
    Admin,
    Moderator,
    Helper,
    Member,
}

class User {
    name: string,
    kind: UserKind,
}

function is_staff(user: User) -> bool {
    user.kind is UserKind.Admin | UserKind.Moderator | UserKind.Helper
}
```

### 29. Don't write functions that only forward their arguments

A function whose body is one call with the same arguments adds a name to learn and nothing else. Call the target directly. A wrapper earns its place when it does something: fixes an argument, converts a type, or handles an error.

Bad:

```baml
function shipping_cost(weight_kg: float, distance_km: float) -> float {
    2.5 + weight_kg * 0.8 + distance_km * 0.01
}

function calculate_shipping(weight_kg: float, distance_km: float) -> float {
    shipping_cost(weight_kg, distance_km)
}

function order_total(subtotal: float, weight_kg: float, distance_km: float) -> float {
    subtotal + calculate_shipping(weight_kg, distance_km)
}
```

Good:

```baml
function shipping_cost(weight_kg: float, distance_km: float) -> float {
    2.5 + weight_kg * 0.8 + distance_km * 0.01
}

function order_total(subtotal: float, weight_kg: float, distance_km: float) -> float {
    subtotal + shipping_cost(weight_kg, distance_km)
}
```

### 30. Declare the error type implementors must throw

When you write a function type or interface method that others implement, declare the error
type they must throw. Each implementor converts its own errors to it, and a caller handles it
with `catch_all` and one named arm per type. Adding an error type later is then a compile
error in that caller. `throws unknown` gives up all of this: a caller can let the error
propagate, but whichever one handles it needs a `_` arm, and a `_` arm keeps compiling when a
new error appears.

Bad:

```baml
class Tool {
    name: string,
    run: (string) -> string throws unknown,
}

function answer(tool: Tool, input: string) -> string {
    (tool.run)(input) catch_all (e) {
        _ => "tool failed",
    }
}
```

Good:

```baml
class ToolFailed {
    tool: string,
    reason: string,
}

class Tool {
    name: string,
    run: (string) -> string throws ToolFailed,
}

function double_tool() -> Tool {
    Tool {
        name: "double",
        run: (input: string) -> string {
            let n = int.parse(input) catch (e) {
                baml.errors.ParseError => throw ToolFailed {
                    tool: "double",
                    reason: e.to_string(),
                },
            };
            `${n * 2}`
        },
    }
}

function answer(tool: Tool, input: string) -> string {
    (tool.run)(input) catch_all (e) {
        ToolFailed => `${e.tool} failed: ${e.reason}`,
    }
}
```

If an error of unknown type reaches you anyway, from code you don't control, convert it where
it enters with `baml.errors.UnknownError.from<ToolFailed>(e)` and declare
`throws ToolFailed | baml.errors.UnknownError`. Use this as a fallback, not as the contract.

### Project layout and conventions

1. For a multi-step LLM workflow, you can mirror its steps in the tree: one folder per step (`extract/`, `classify/`) and a top function that only calls the steps in order.
2. Every folder is a namespace, so add one for a part of the program that deserves its own name, not to tidy up. When a folder only gets crowded (past about 8 files), group related files in a folder starting with `_` (`_parsing/`), which adds no namespace.
3. Functions that build specs, and their output classes, go in `<name>_prompt.baml` with no logic; the code around them in `<name>.baml`; tests in `<name>_test.baml`, or at the bottom of the source file, as in Rust.
4. Entry points take `client: ai.Client? = null` and pass it to every call; tests run offline on saved replies (`extract_spec(args).parse(reply)`) or a fake client.
5. Mark the main steps of a workflow with `//#` comments; the BAML visualizer shows them. Annotate the flow, not every line:

```baml
function hello() -> string {
    //# Start loading data
    let greeting = "hello";
    //# Return the result
    greeting
}
```
