# Implementation Spike Findings (`sxlijin/mut-impl`)

> Companion note to [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md), [`01-soundness-surface-and-counterexamples.md`](./01-soundness-surface-and-counterexamples.md), and [`01-readonly-covariance-soundness.md`](./01-readonly-covariance-soundness.md).
> Documents the soundness holes, architectural collisions, stdlib porting costs, and flow-analysis bugs surfaced by implementing `00-mutability-and-ownership-design.md` across the compiler, MIR/VM, runtime, test suite, and `baml_std/` (~521 modified files on branch `sxlijin/mut-impl`, based on `705b6fb626`).

---

## Executive Summary

Porting BAML's compiler, runtime, and standard library to the `00` design exposed **five distinct classes of findings**:

1. **Zero-box erased `ReadOnly<T>` breaks the type lattice while still leaking mutability.** Blocking `ReadOnly<T> <: unknown` left BAML with no top type, yet generic identity functions, containers/tuples, existential interfaces, super-interfaces/fields, and mixed-union narrowing all still launder `ReadOnly<T>` back into mutable `T`.
2. **`mut` parameter writeback (`_MutRef<T>`) collides with runtime type erasure, defaults, and `mut self`.** Every runtime type reconstructor still hardcodes `PassMode::Read`, causing ABI corruption on dynamic/reflective/FFI calls; `mut` + default parameters mismatch caller vs. callee; and `mut self` reassignments silently fail to write back.
3. **Making real BAML + `baml_std/` compile forced soundness escape hatches everywhere.** Blanket `Copy` / implicitly-shared allowlists (`Uint8Array`, `Future`, `reflect.*`), hardcoded syntax bypasses (tagged templates, `<Fn>@spec`, `$trace`), and stdlib `//baml:trust_me_bro` helpers (`_owner_handle`, shallow-copy container ops, `Mutex._get`) undermine single-ownership.
4. **Stdlib porting produced 363 `.clone()`s, 42 `Mutex`es, and only 35 `ReadOnly`s (all in `sap/`).** Crucially, these two proliferations have *different* root causes: the `Mutex`es largely reflect stateful handle APIs and shared mutable state, whereas most `.clone()`s happen on *immutable* config/DTO/AST/JSON data due to borrowed-by-default constructors, no returned borrows (and why getters cannot soundly wrap mutable fields in `ReadOnly<T>`), `match`/`if let` always borrowing named locals, and legacy pull `Iterator`s.
5. **Closures and structured concurrency (`scope`/`spawn`) remain unchecked**, real stdlib concurrency patterns conflict with the design, GC finalization required ~450 lines of VM stack-slot clearing, and the spike's flow checker (`ownership.rs`) has 7 concrete control-flow/aliasing soundness bugs.

---

## 1. Zero-Box Erased `ReadOnly<T>` Collapses Under `unknown`, Interfaces, Generics, and Narrowing

The design requires `ReadOnly<T>` to have zero runtime representation (`erase_readonly` in `baml_language/crates/baml_type/src/runtime_ty.rs:304-355` strips `ReadOnly` everywhere, including inside generic type arguments). Attempting to prevent `ReadOnly<T>` laundering purely statically broke the type lattice while leaving multiple trivial soundness bypasses:

### 1.1 BAML loses its top type

To block `ReadOnly<Dog> -> unknown -> if let d: Dog = u`, the spike forbade `ReadOnly<T> <: unknown` (`baml_language/crates/baml_type/src/normalize.rs:2336-2342`, `baml_language/crates/baml_compiler2_hir_ty/src/infer.rs:5495-5501`) and introduced `ReadOnly<unknown>`, which only accepts `ReadOnly` or copyable values (`infer.rs:5748-5753`).

**Result:** No type in BAML accepts both `Order` and `ReadOnly<Order>`. Any API accepting heterogeneous data (`map<string, unknown>`, `TaggedString.values: unknown[]`, `reflect`, JSON helpers) rejects `ReadOnly<T>`.

### 1.2 Five live `ReadOnly<T>` laundering bypasses

Even with `ReadOnly<T> <: unknown` forbidden, five separate paths still compile and allow mutating `ReadOnly` memory:

1. **Generic identity bypass:** `contains_readonly_top` (`normalize.rs:2336-2342`) returns `false` for `TypeVar`. Therefore:
   ```baml
   function launder<T>(x: T) -> unknown { x }
   let u = launder<ReadOnly<Dog>>(ro_dog);
   if let d: Dog = u { d.name = "mutated"; } // mutates ReadOnly<Dog>!
   ```
2. **Tuple / container / generic-class bypass:** `contains_readonly_top` only inspects top-level `ReadOnly` and `Union`, not `Tuple`, `List`, `Map`, or `Class<ReadOnly<T>>`. Widening `(ro_dog, 1)`, `[ro_dog]`, or `Box<ReadOnly<Dog>>` to `unknown` succeeds, and runtime narrowing to `(Dog, int)`, `Dog[]`, or `Box<Dog>` succeeds because `erase_readonly` strips `ReadOnly` from container and class type arguments. (Also see [`01-readonly-covariance-soundness.md` §2](./01-readonly-covariance-soundness.md).)
3. **Existential interface bypass (directly caused by design §1.1):** The design states that "`ReadOnly<T>` automatically satisfies any interface whose methods are all `self` or `self: ReadOnly<Self>`." Implementing this (`infer.rs:5741-5747`, `normalize.rs:2672-2675`) makes `ReadOnly<Dog> <: Named` (not `ReadOnly<Named>`):
   ```baml
   let n: Named = ro_dog;
   if let d: Dog = n { d.name = "mutated"; } // mutates ReadOnly<Dog>!
   ```
4. **Interface fields & `requires` super-interfaces:** `interface_is_readonly_compatible` (`baml_language/crates/baml_compiler2_hir_ty/src/facts.rs:760-794`) only checks direct methods on `I`. Interfaces declaring mutable fields (`interface HasItems { items: string[] }`) or inheriting a mutable super-interface (`requires MutableSuper`) are falsely treated as read-only compatible.
5. **Mixed-union narrowing bypass:** Pattern narrowing (`baml_language/crates/baml_compiler2_hir_ty/src/infer/pat.rs:677-695`) only preserves `ReadOnly` when *all* non-copyable members of the union are `ReadOnly`. Narrowing `x: ReadOnly<Dog> | Cat` with `if let d: Dog = x` strips `ReadOnly` and yields mutable `Dog`.

**Design takeaway:** Zero-box erased `ReadOnly<T>` cannot coexist soundly with BAML's runtime type-narrowing model (`is`, `match`, `if let` on `unknown` and interfaces). Fixing this requires either (a) carrying a runtime read-only bit/tag checked by downcasts, or (b) forbidding downcasts from `unknown` / interfaces / `ReadOnly` to mutable types (or changing how read-only values are represented).

---

## 2. `mut` Parameter ABI (`_MutRef<T>`) Collides With Runtime Type Erasure, `mut self`, and Defaults

The design treats `mut x: T` as a surface parameter mode, but implementing Swift-`inout`-style writeback over BAML's value/GC calling convention forced wrapping non-`self` `mut` arguments in a heap box `baml._MutRef<T>` with unwind writeback landing pads (`baml_language/crates/baml_compiler2_mir/src/lower.rs:5536-5699`, `lower.rs:9727-9859`). That introduced four architectural mismatches:

1. **Runtime `pass_mode` erasure causes ABI corruption:** Seven runtime/bridge type reconstructors hardcode `pass_mode: PassMode::Read`:
   - `baml_language/crates/bex2_runtime/src/graft.rs:1483`
   - `baml_language/crates/bex2_runtime/src/reflect/callable.rs:331`
   - `baml_language/crates/bex2_runtime/src/reflect/mod.rs:595`
   - `baml_language/crates/bex2_runtime/src/static_materialize.rs:652`
   - `baml_language/crates/bex_vm/src/vm.rs:2977`
   - `baml_language/crates/bridge_ctypes/src/ty_decode.rs:454`
   - `baml_language/crates/baml_compiler2_mir/src/parse.rs:1473`

   Consequently, invoking a `(mut T) -> R` function via `reflect.call_any`, dynamic `Package.get_function`, or host FFI passes a raw `T` where the callee expects `_MutRef<T>`, and runtime type checks (`f is (T) -> R`) wrongly match `(mut T) -> R`.
2. **MIR verifier bypass:** `baml_language/crates/baml_compiler2_mir/src/optimize.rs:3210-3213` had to exempt non-`self` `mut` arguments from type verification because the MIR signature says `T` while call sites pass `_MutRef<T>`.
3. **`mut` + default parameter ABI mismatch:** The callee skips `_MutRef` wrapping when a parameter has a default value (`lower.rs:5536-5539`), while callers still wrap provided `mut` arguments in `_MutRef`. (The design doc never specifies whether `mut x: T = default` should be legal.)
4. **`mut self` reassignment does not write back:** `lower.rs` excludes `self` from `_MutRef` (`param.name != "self"`). In-place field mutation on heap classes works, but `self = other` inside a `mut self` method (e.g., on `int`, `string`, or replacing a class instance) silently mutates only the callee's local slot.

---

## 3. Implicitly-Shared Allowlists, Compiler Escape Hatches, and Stdlib `//baml:trust_me_bro` Holes

Getting existing BAML code and `baml_std/` to compile forced punching holes across the compiler and stdlib, highlighting areas where the `00` design lacks a sound story:

### 3.1 Unsound `Copy` and `is_implicitly_shared_class` allowlists

In `baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs:40-81` and `baml_language/crates/baml_compiler2_hir_ty/src/facts.rs:660-755`:

- **`Ty::Uint8Array` is marked `Copy` / `is_implicitly_readonly`**, even though `baml_std/baml/uint8array.baml:329` is **mutable** (`arr[i] = v`, `sort(mut self)`).
- **`Ty::Future` is marked `Copy`** — awaiting a copied `Future<T, E>` twice duplicates owned mutable `T` / `E`.
- **`is_implicitly_shared_class` blanket-whitelists** all of `reflect.*` (including mutable `reflect.class.Builder`), `baml.host.Value`, `fs.File`, `net.TcpStream`, `ws.WebSocket`, `http._ResponseBody`, `ai.clients.*`, etc.
- **Duplicated VM/runtime special-casing for `Mutex`:** `deep_copy` in both `baml_language/crates/bex_vm/src/package_baml/root.rs:1077-1099` and `baml_language/crates/bex2_runtime/src/ops.rs:8504-8507` had to special-case `baml.sync.Mutex` by package/name so `.clone()` shares the mutex handle rather than deep-copying `_value`. This shows the language needs a first-class declaration-site marker for synchronized/shared handle types rather than ad-hoc compiler + VM allowlists.

### 3.2 Hardcoded compiler bypasses for BAML syntax

In `baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs`:

- **Tagged templates (`L1420-1441`):** Special-cases `"__tt_values"` to downgrade `push` from `Move` to `Read`, silently aliasing mutable interpolated values into `TaggedString.values: unknown[]`.
- **Companion `<Fn>@spec` functions (`L1027-1052`):** Downgrades `FunctionSpec { default_client, toolbox, args: { ... } }` from `Move` to `Read`, because the design does not specify how reflection/spec companions capture borrowed inputs without consuming or deep-cloning them.
- **`$trace` arguments (`L1462-1465`):** Bypass pass-mode checking completely.

### 3.3 Stdlib `//baml:trust_me_bro` aliasing holes

- **`reflect._owner_handle` (`baml_std/reflect/reflect.baml:709-716`):** Uses `_0 = copy _1` to smuggle a read-borrowed `self` into an escaping `reflect.class.Field._owner`.
- **Container operations (`baml_std/baml/containers.baml`):** `Array.filled`, `at`, `slice`, `concat`, `reverse`, `Map.get`, and `Map.get_or_insert` still shallow-copy raw pointers of generic `T`/`V`, duplicating single-owner mutable elements.
- **Iteration (`baml_std/baml/iter/iter.baml:1562-1564`, `ownership.rs:874-886`):** `Array.iter(self)` calls `self.slice(0, self.length())` (shallow-aliasing mutable elements), `Map.iter(self)` clones the whole map, and `for (let x in xs)` binds `x` as `Owned` while only read-borrowing `xs`.
- **`Mutex._get(self)` (`baml_std/baml/sync/sync.baml:722-729`):** Copies `_1.1` out without clearing the field, leaving a live alias in `_value` while the closure holds `mut T` (a double-drop hazard once the tracing GC is removed).

---

## 4. Unchecked Concurrency/Closures & Stdlib Porting Analysis

### 4.1 Closures and `scope`/`spawn` are unchecked — and real stdlib patterns conflict with the design

- `ownership.rs:1241-1273` simply saves and restores `self.env` around `Expr::Lambda`. There is **no** capture checking, no `(A) -> B` vs. `mut (A) -> B` distinction, no borrowed vs. escaping closure enforcement, and no `scope`/`spawn` lifetime checking.
- Real stdlib code already relies on concurrency/callback idioms the `00` design does not address:
  - `spawn` inside higher-order callbacks: `calls.map((call) -> { spawn { self._run_one_tool(..., tool_events) } })` (`baml_std/ai/runner.baml:406-411`).
  - Bound method tear-offs passed as escaping immutable closures: `TurnStream.from_event_source(relay.next_event)` (`baml_std/ai/clients/clients.baml:423`).
  - User-defined `baml.spawn.Modifier`s exposing `Plan.body` and `with Root` (`baml_std/baml/spawn/spawn.baml:129-176`).

### 4.2 Forensic breakdown of stdlib friction: 363 `.clone()`s, 42 `Mutex`es, 35 `ReadOnly`s

Across `baml_language/crates/baml_builtins2/baml_std/` (0 occurrences of all three in `HEAD`):

| Construct | Count | Concentration |
|---|---|---|
| `.clone()` | **363** | Spread across 62 files (top: `iter.baml` 28, `stream.baml` 27, `clients.baml` 19, `prompt_assemble.baml` 18, `registry.baml` 15, `output_format.baml` 14; 124 across provider client files) |
| `Mutex` | **42** | 6 files (~12 distinct mutex-backed fields/locals) + `sync.baml` definition |
| `ReadOnly` | **35** | **Only `sap/`** (`coerce.baml` 23, `model.baml` 9, `sap.baml` 1) + `core.baml` definition (2) |

Crucially, the `Mutex` proliferation and the `.clone()` proliferation have **different root causes**:

#### Why the 42 `Mutex` lines appeared (mostly mutability assumptions)

1. **Genuine concurrent / shared mutable state** (where `Mutex` is the right tool):
   - `RoundRobin.counter` (`baml_std/ai/clients/clients.baml:437-439`) — shared rotation state across callers of `Client.invoke(self)`.
   - `_GCP_TOKEN_CACHE` (`baml_std/ai/internal/auth_gcp.baml:37`) — module-level token cache.
   - `tool_events` (`baml_std/ai/runner.baml:406-411`) — appended concurrently from `spawn`ed tool tasks.
   - `_TestRun.state`, `_Waiter.granted`, `cutoff`, `TestRegistry.expansions` (`baml_std/testing/registry.baml:251`, `890-915`, `1025`, `1043`) — concurrent test scheduler & lazy cache.
2. **Handle-style stateful objects whose APIs take `self` (not `mut self`) or live behind escaping closures:**
   - `TurnStream._state`, `TurnStream._child_turns`, `Stream<T>._state`, and `StreamRelay._state` (`baml_std/ai/stream/stream.baml:198-213`, `840`; `baml_std/ai/clients/clients.baml:411-426`, `777-782`): `TurnStream` / `Stream<T>` methods take `self`, `EventSource` is an immutable closure `() -> Event[] | Done` capturing `relay.next_event`, and `relay` shares `_child_turns` with the outer `TurnStream`.
   - `mcp.Connection._state` (`baml_std/ai/mcp/mcp.baml:34`, `184-205`): `conn.tools(self)` returns tool closures that each call `self.call_tool(...)`.
   - `baml.Cleanup` test fixtures (`baml_tests/tests/cleanup_interface.rs:87-97`, `finalizable_instances.rs:113-122`): `baml.Cleanup.cleanup(self)` takes read-only `self` rather than `mut self`/`move self`.
3. **Ownership/`defer` workaround:**
   - `mcp.Connection.connect` (`baml_std/ai/mcp/mcp.baml:62-78`) needs `defer` to close `conn` on error while returning `conn` on success. Because `defer` cannot hold a reference to a returned local, it does `let cleanup_conn = conn.clone(); defer { if (!connected) { cleanup_conn.close(); } }` and relies on `_state` being a `Mutex` so both copies share state.

#### Why the 363 `.clone()`s appeared (mostly *not* assumed mutability)

The majority of `.clone()` calls happen on **immutable config, DTO, AST, and JSON data**:

1. **Borrowed-by-default constructors & DTO builders (~145 clones, ~40% of total; 124 in provider files alone):**
   - Default params (`x: T`) are read-borrows while struct fields require owned `T`. Keeping public constructors like `ChatClient.new(headers: map<string, string>? = null, stop: string[]? = null, ...)` (`baml_std/openai/chat.baml:83-119`, `anthropic/messages.baml`, `google/gemini.baml`, `aws/bedrock.baml`, `Toolbox.new`) non-`move` forced cloning every non-primitive field (`headers: headers.clone()`, `stop: stop.clone()`, `timeout: timeout.clone()`).
   - Same when constructing wire requests/events from borrowed configs/messages (`openai/internal/chat.baml:1332-1354`, `ai/wire/wire.baml:562-700`).
2. **No returned borrows + owned field types on getters (~50+ clones):**
   - `FunctionSpec.target()` / `arguments()` / `tools()` (`baml_std/ai/spec.baml:185-208`), `Journal.entries()` (`baml_std/ai/journal.baml:14-16`), `Toolbox.list()` (`baml_std/ai/tools/tools.baml:196-198`), `Compare.max/min(self, other)` (`baml_std/baml/ops/comparison.baml:126-141`), and `Index.index` (`baml_std/baml/ops/index.baml:47-59`) all deep-clone to return a value.
   - Reading fields out of `Mutex.with((mut st) -> ...)` (`stream.baml:706-747`, `clients.baml:785-855`) clones every non-primitive field to escape the lock closure.
3. **`match` and `if let` on named locals always borrow (~34 clones, including 10 `throw x.clone()`):**
   - `ownership.rs:1190-1201` only binds pattern variables as `BindingCap::Owned` when the scrutinee is an anonymous rvalue — never for a named local, even if the local is owned and dead after the `match` (and there is no `match (move x)` syntax).
   - Examples: `let parsed = baml.json.parse(text); match (parsed) { let obj: map<...> => obj.clone() }` (`baml_std/ai/internal/auth_gcp.baml:629-639`), `if let records: SseEventRecord[] = sse_responses { call.sse_responses = records.clone(); }` (`baml_std/ai/stream/stream.baml:745-747`), and rethrowing narrowed error arms (`let timeout: Timeout => throw timeout.clone()`).
4. **Pre-design `Iterable`/`Iterator` & missing in-place container element moves (~43+ clones):**
   - `baml_std/baml/iter/iter.baml` still uses `Iterable.iter(self)` (read-borrow, not `move self`) and pull `Iterator.next(mut self) -> T | Done` (returns owned `T`), forcing **19 `self.clone()`** `iter` impls plus `self.arr[self.idx].clone()` per element.
   - Lacking in-place `swap` / `take` / `replace`, `Array.sort_by` (`baml_std/baml/containers.baml:304-359`) deep-clones elements `O(n log n)` times during merge sort (and lost fluent `-> T[]` chaining in favor of `-> void`), while `filter` / `find` / `prompt_assemble.baml` clone out of indexed slots (`items[i].clone()`).

### 4.3 Why getters cannot simply "wrap a field in `ReadOnly<T>`"

A natural follow-up is whether getters like `Journal.entries(self)` or `FunctionSpec.arguments(self)` can avoid cloning by returning `ReadOnly<Field>` without changing anything else. There are two distinct cases:

1. **Returning `ReadOnly<Field>` from a plain `self` getter while the field itself is mutable `T`: Unsound.**
   - In `Journal` (`baml_std/ai/journal.baml:11-35`), `log: Event[]` is mutated in place by `append_all(mut self, ...)`.
   - Because `ReadOnly<T>` has **no lifetime** (it can escape, be stored in structs, or be sent to spawned tasks), minting `ro: ReadOnly<Event[]>` pointing at `j.log` from `j.entries(self)` would leave `j` mutable after the call returns: a subsequent `j.append_all(...)` would mutate memory behind `ro` (breaking immutability and enabling data races).
   - Under the `00` design, O(1) `ReadOnly` projection of a mutable field is only sound on `self: ReadOnly<Self>` (forcing the caller to freeze `j` forever via `j.readonly()`). Because the design forbids overloading `self` and `self: ReadOnly<Self>`, a `self: ReadOnly<Self>` getter cannot be called while `j` is still being mutated (which `ai/runner.baml:423` does mid-loop).
2. **Declaring the struct's field itself as `ReadOnly<Field>`: Sound & O(1), but viral.**
   - For genuinely immutable records like `FunctionSpec` (`baml_std/ai/spec.baml:140-153`), typing `args: ReadOnly<map<string, unknown>>` *does* make `spec.arguments() -> ReadOnly<map<string, unknown>>` sound and O(1).
   - However, `ReadOnly<T>` propagates virally: `Journal.new` (`baml_std/ai/journal.baml:22-25`) writes `RunStarted { arguments: spec.arguments() }`, so `RunStarted.arguments` (and every downstream event/DTO) must also become `ReadOnly<...>`, constructors must take `ReadOnly<...>` or `move`, and `ReadOnly<T>` currently cannot even be placed inside `map<string, unknown>` (see §1.1).
   - As a result, `sap/` (`_ParseModel`) was the only subsystem where the spike committed to threading `ReadOnly<T>` through internal data definitions; everywhere else defaulted to `.clone()`.

### 4.4 "Identical on today's GC" hit immediate finalization friction

The `00` design claims single-ownership semantics run identically on today's tracing GC. In practice, porting `baml.Cleanup` finalization tests required ~450 lines of liveness-based VM stack-slot clearing at `KeepAlive` and landing blocks (`baml_language/crates/baml_compiler2_emit/src/analysis.rs:1039-1470`, `emit.rs:1543-1557`) because VM frames otherwise keep dead locals rooted until function exit.

---

## 5. Concrete Flow-Analysis & Aliasing Bugs in the Spike's Checker (`ownership.rs`)

Even within the implemented subset, `baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs` has seven live soundness bugs that represent corner cases any finalized spec must formalize and test:

1. **`break` / `continue` discard moves (`L920-925`, `L247-269`):** Both set `env.diverged = true`, causing `Env::join` to drop the branch completely. Moving a local immediately before `break` or `continue` allows use-after-move after the loop or on the next iteration.
2. **`catch` ignores moves before `throw` (`L1220-1237`):** Each catch arm resets `self.env = pre.clone()`, erasing every move performed in `base` before the throw occurred.
3. **`defer` misses nested blocks & expression-position `return`/`throw` (`L908`, `L1011-1020`, `L1121`):** `defers` is tracked per `Expr::Block`, so `{ return move o; }` inside an inner block never checks an enclosing block's `defer { use(o) }`.
4. **Short-circuit operators (`&&`, `||`, `??`) are not branched (`L1001-1004`):** Both operands execute sequentially in one `Env`, so re-initializing a moved local on the RHS falsely marks it definitely `Alive` even when the RHS is skipped.
5. **Chained alias patterns (`Pattern::Bind { name, subpat }`, `L337-350`):** Binds both `name` and `subpat` as `Owned`, permitting `let a: let b = Order { ... }` and `let whole: Order { items } = ...`.
6. **Aliasing blind spots (`L210-231`, `L756-815`):** `places_overlap` compares syntactic field names only (missing interface field links `items as raw_items` + `upcast<I>()`), and `Stmt::Assign` / `AssignOp` do not check aliasing between target subexpressions and the RHS (`a[i] = mutate(mut a)`).
7. **Globals (`L398`):** Global path resolution checks `seg.ty` instead of `prev_ty` for `base_is_readonly`, and top-level globals are not restricted to copyable / `ReadOnly` / `Mutex` types (leaving `reflect.Package.get_global<T>` able to hand out shared mutable globals).

---

## 6. Summary: Design Decisions Forced by This Spike

| Spike Finding | Design Question / Requirement for Next Revision |
|---|---|
| Zero-box erased `ReadOnly<T>` breaks `unknown` & still launders (§1) | Either carry a runtime read-only bit/tag checked on downcasts, or drop zero-box erasure / rethink mutable-by-default vs. immutable-by-default (`02-mutability-and-ownership-design.md`). |
| `_MutRef<T>` ABI erased at 7 runtime/FFI boundaries (§2) | Reify `PassMode` in runtime callable types & ABI descriptors (or avoid hidden parameter-box ABI shifts), decide legality of `mut` + default args, and define `mut self` writeback. |
| Blanket allowlists & `//baml:trust_me_bro` escape hatches (§3) | Add a first-class declaration marker for shared/synchronized handle types (`Mutex`, IO handles), fix `Uint8Array`/`Future`/`reflect.class.Builder` ownership, and design sound `<Fn>@spec` / tagged-template / `$trace` capture semantics. |
| 363 `.clone()`s on immutable DTOs, `match`, and `iter` (§4.2–4.3) | Support moving `match`/`if let` on dead owned locals (`match (move x)`), migrate `iter.baml` to `ForEach`/`Cursor`, provide in-place container `swap`/`take`/`replace`, and make immutable record types ergonomic without viral `.readonly()` / `.clone()` boilerplate. |
| Unchecked closures & conflicting `spawn` / `Modifier` / tear-off idioms (§4.1) | Specify capture rules for bound method tear-offs, `spawn` inside inline callbacks (`calls.map`), and `baml.spawn.Modifier` / `Plan.body`. |
| 7 control-flow/aliasing bugs in `ownership.rs` (§5) | Perform ownership/move/alias analysis on a proper CFG (MIR or structured CFG with `break`/`continue`/`catch`/`defer`/short-circuit edges) rather than ad-hoc HIR AST walking. |
