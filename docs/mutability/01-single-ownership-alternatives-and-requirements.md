# Single-Ownership Alternatives to `ReadOnly<T>` & Derived Language Requirements

> Companion note to [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md), [`01-data-race-prevention-landscape.md`](./01-data-race-prevention-landscape.md), [`01-mut-impl-spike-findings.md`](./01-mut-impl-spike-findings.md), and [`01-readonly-covariance-soundness.md`](./01-readonly-covariance-soundness.md).
> Evaluates the concrete alternatives to the proposed `ReadOnly<T>` qualifier under BAML's constraints (**single ownership + no lifetimes + compile-time data-race freedom + path to deleting the tracing GC**), and maps the full set of language requirements mathematically forced by those constraints.

---

## 1. Why `ReadOnly<T>` Broke Down

The implementation spike ([`01-mut-impl-spike-findings.md`](./01-mut-impl-spike-findings.md)) and covariance audit ([`01-readonly-covariance-soundness.md`](./01-readonly-covariance-soundness.md)) exposed three compounding problems with `ReadOnly<T>` as a zero-box, erased, deep type qualifier:

1. **Zero-box erasure clashes with BAML's runtime narrowing and reified tags:** Blocking `ReadOnly<T> <: unknown` eliminated BAML's top type, yet generics, containers (`Box<ReadOnly<Order>>`, `ReadOnly<Order>[]`), interface auto-satisfaction, and mixed unions still laundered `ReadOnly<T>` back into mutable `T`. Meanwhile, `ReadOnly<Dog[]>` covariance + `.clone()` broke reified runtime container tags (`ArrayObject.ty`).
2. **Viral `T` vs. `ReadOnly<T>` split:** Splitting every type into mutable `T` and `ReadOnly<T>` forced `self` vs. `self: ReadOnly<Self>` receiver modes, split container signatures, and saw almost no uptake in `baml_std/` (only 35 occurrences, all in `sap/`), while the rest of the stdlib defaulted to **363 `.clone()`s**.
3. **One-way freeze:** Deep field projection (`let xs = order.items` outliving `order`) makes thawing back to mutable `T` impossible without `.clone()`, even when `order.rc == 1`.

If we keep **single ownership** and **eschew lifetimes**, we still need a way for multiple long-lived owners (caches, structs, escaping closures, detached tasks) to share data without deep-copying. Below are the concrete alternatives on the table.

---

## 2. Alternatives to `ReadOnly<T>`

### Option 1: Nominal `Shared<T>` / `Arc<T>` Class (Shallow, Reified, Non-Qualifier)

*Rust `Arc<T>` / Blood `Shared<T>` — see [`00-ownership-scenarios-comparison.md`](./00-ownership-scenarios-comparison.md) and [`01-readonly-covariance-soundness.md` §5](./01-readonly-covariance-soundness.md).*

Drop `ReadOnly<T>` as a built-in deep type qualifier completely. Keep single-owner mutable `class`/`T[]`/`map`/`set`, and add a normal nominal generic handle `Shared<T>` (analogous to `Mutex<T>`) that only exposes read-borrow access (`s.with((x) -> ...)` or auto-deref to read-borrow) plus `Shared.try_unwrap(move s) -> T | Shared<T>`.

- **Pros:**
  - **Completely sound with `unknown`, interfaces, and `match`/`is`:** `Shared<Order>` carries its own distinct runtime type tag (`Shared<Order> != Order`) and can never downcast to mutable `Order`.
  - **Dramatically simpler type system:** No qualifier algebraic laws, no `ReadOnly` covariance rules, no `self: ReadOnly<Self>` receiver mode.
  - **Restores O(1) thawing (`try_unwrap`):** Because inner fields cannot escape with independent refcounts, `rc == 1` proves exclusive ownership.
- **Cons:**
  - **Shallow sharing:** Returning a nested field (`order.items`) in O(1) requires pre-wrapping that field as `Shared<Item[]>` inside `Order`.
  - Does not by itself eliminate `.clone()` churn on immutable DTO/config getters.

### Option 2: Declaration-Site Immutability (`immutable class` / Immutable-by-Default Data)

*Flagged in [`01-mut-impl-spike-findings.md` §6](./01-mut-impl-spike-findings.md) and [`01-data-race-prevention-landscape.md` §1B](./01-data-race-prevention-landscape.md).*

Instead of a *use-site* qualifier splitting every type into `T` vs. `ReadOnly<T>`, make immutability a **property of the type declaration**:

- **Flavor 2a — Mutable single-owner default + opt-in `immutable class`:** Mutable `class` stays single-owner; `immutable class Config { ... }` (all fields immutable or synchronized handles) is permanently immutable and O(1) RC-shared everywhere.
- **Flavor 2b — Immutable-by-default + explicit single-owner `mut class` / `MutArray<T>`:** Motivated by the spike's forensic finding that most of `baml_std/`'s 363 `.clone()`s occurred on *data that is never mutated after construction* (configs, provider options, DTOs, `FunctionSpec`, ASTs, JSON). Plain `class` is O(1) RC-shared by default; mutable state opts into single-owner `mut class` / mutable builders (or `Mutex<T>`).

- **Pros:**
  - **Zero `unknown`/interface laundering:** An immutable `Config` has no mutable counterpart at runtime or compile time.
  - **No `T` vs. `ReadOnly<T>` split** and no `self` vs. `self: ReadOnly<Self>`.
  - Getters on immutable DTOs return nested fields in O(1) without cloning.
  - Keeps the zero-GC path intact (immutable DAGs use RC; single-owner mutable objects use deterministic drop).
- **Cons:**
  - Incremental construction ("build mutable `Order`, mutate it, then share it") requires either a separate builder type, copy-update syntax (`Order { ...o, id: "2" }`), or Perceus-style in-place reuse when `rc == 1`.
  - Flavor 2a still needs a story for sharing arrays/maps (e.g., `FrozenArray<T>` or pairing with Option 1 `Shared<T>`); Flavor 2b is a bigger departure from Python/TS imperative defaults.

### Option 3: Single-Ownership + Copy-on-Write (Explicit `.share()` or Full MVS+CoW)

*Surveyed in [`01-data-race-prevention-landscape.md` §1A](./01-data-race-prevention-landscape.md), CleverLang in [`00-ownership-scenarios-comparison.md`](./00-ownership-scenarios-comparison.md), and [`rev1-notes.md`](./rev1-notes.md).*

Every mutable value stays logically single-owner (no shared mutable aliasing ever), and sharing uses **the exact same type `T`** backed by reference-counted Copy-on-Write:

- **Flavor 3a — Explicit `.share()` CoW (CleverLang style):** `let b = a` still **moves** (so accidental aliasing/copies remain compile errors). Calling `let b = a.share()` bumps `rc` in O(1) while keeping type `T`. If neither holder mutates, it stays zero-copy forever; if one mutates while `rc > 1`, CoW clones the mutated path; once the other drops (`rc == 1`), mutation is zero-copy in place again.
- **Flavor 3b — Implicit Mutable Value Semantics + CoW (Swift / Hylo style):** `let b = a` implicitly O(1)-shares via RC and copies on write (no move errors; `x` / `mut x` / `move x` exist for in-place updates and optimization).

- **Pros:**
  - **Eliminates `ReadOnly<T>` from the type system entirely:** `unknown`, interfaces, generics, reflection, getters, and caches all use plain `T`.
  - **Deep O(1) projection (`order.items.share()`) AND automatic O(1) thawing** when `rc` drops back to 1.
  - Eliminates the bulk of the stdlib's 363 `.clone()`s while preserving the acyclic, GC-free runtime path.
- **Cons:**
  - **Potential hidden O(N) clone cliffs** when mutating a value with `rc > 1` (much less surprising in Flavor 3a where sharing is explicit, and optionally observable via a CoW-copy counter/lint).
  - **Mixed `App { cfg: Config, db: Mutex<DbPool> }`:** Pure data fields copy-on-write while synchronized handle fields copy as shared handles; nested path writes (`a.b.c = 1`) must copy any shared ancestor along the path.
  - Runtime `rc > 1` check on writes (though statically unshared locals in Flavor 3a can elide the check).

### Option 4: Minimalist Tree Ownership (`T` + `scope` + `Mutex<T>` / `RwLock<T>`, No Shared Read-Only Type)

Drop shared read-only types altogether:
- Temporary concurrent sharing already works zero-copy via `scope { spawn { ... } }` read-borrows.
- Long-lived shared state across caches, detached tasks, and escaping closures uses `Mutex<T>` / `RwLock<T>` or explicit `.clone()`.
- **Trade-off:** Simplest possible model (and `baml_std/` only used `ReadOnly` in `sap/`), but long-lived shared configs (`App { cfg }`) must either clone or lock on reads — so in practice this pairs naturally with **Option 1 (`Shared<T>`)** or **Option 2a (`immutable class`)**.

### Option 5: Reified `ReadOnly<T>` or Runtime Freezing (Boundary Comparison)

- **Reified `ReadOnly<T>`** (runtime `is_readonly` header bit + reified `ReadOnly` in `TypeObject` + static-type re-tagging on `.clone()`): closes the `unknown`/interface/covariance soundness holes ([`01-readonly-covariance-soundness.md` §5](./01-readonly-covariance-soundness.md)), **but** preserves the viral `T` vs. `ReadOnly<T>` split, one-way freeze, and `self: ReadOnly<Self>`.
- **Runtime-only freeze / CAS mode switch** ([`rev1-notes.md`](./rev1-notes.md)): removes the type split, **but** turns compile-time race freedom into runtime panics.

---

### Comparison Matrix

| Option | Removes `T` vs. `ReadOnly<T>` split? | Sound with `unknown` & `is`/`match`? | Deep O(1) field sharing? | O(1) thaw back to mutable? | Preserves zero-GC path? | Primary downside |
|---|---|---|---|---|---|---|
| **Current erased `ReadOnly<T>`** | No | Broken | Yes | No | Yes | Viral qualifier split; breaks `unknown` unless reified |
| **1. Nominal `Shared<T>`** | Mostly (explicit box) | Yes | No (shallow) | Yes (`try_unwrap`) | Yes | Must pre-wrap shareable fields; DTO getters still clone |
| **2a. Mutable + `immutable class`** | For nominal types | Yes | Yes (for immutable types) | No (builder → immutable) | Yes | Still needs a story for immutable arrays/maps |
| **2b. Immutable-by-default + `mut class`** | Yes | Yes | Yes | Via Perceus RC reuse | Yes | Less Python/TS-like for imperative mutation |
| **3a. Single-owner + explicit `.share()` CoW** | **Yes** | **Yes** | **Yes** | **Yes (auto at `rc == 1`)** | **Yes** | Runtime CoW check + possible hidden O(N) copy on write |
| **3b. Pure MVS + CoW (Swift/Hylo)** | **Yes** | **Yes** | **Yes** | **Yes (auto at `rc == 1`)** | **Yes** | Drops explicit move errors; silent O(N) copy cliffs |
| **4. Only `T` + `scope` + `Mutex`/`RwLock`** | **Yes** | **Yes** | No | N/A | **Yes** | Clones or locks for long-lived shared configs |

### Narrowing the Choice

- If the main objection to `ReadOnly<T>` is **qualifier complexity & `unknown` erasure**, while wanting zero hidden copies: **Option 1 (`Shared<T>`) + Option 2a (`immutable class`)**.
- If the main objection is **having two types for the same data (`T` vs. `ReadOnly<T>`)**, while wanting O(1) getters, deep sharing, and thawing: **Option 3a (Single-Ownership + explicit `.share()` CoW)**.
- If the spike's takeaway is that **most BAML data is immutable DTOs/configs anyway**: **Option 2b (Immutable-by-default + `mut class`)**.

---

## 3. Requirements Mathematically Forced by `(Single Ownership) + (No Lifetimes)`

Once **(1) single ownership for mutable values** and **(2) no lifetimes** are fixed alongside BAML's runtime model (`unknown`, reflection, unwinding, concurrency), **seven structural requirements** follow automatically — regardless of what replaces `ReadOnly<T>`.

### 1. Two Distinct Sharing Mechanisms
- **Bounded concurrent sharing:** Reading a still-mutable `Order` across concurrent `spawn`s without cloning requires **structured concurrency** (`scope { spawn { ... } }`) as a lexical join barrier — which forces forbidding scoped `spawn` closures from escaping (closing `Plan.body` and `with Root` leaks — [`01-soundness-surface-and-counterexamples.md` #9](./01-soundness-surface-and-counterexamples.md)).
- **Unbounded multi-owner sharing:** Detached tasks, caches, globals, and escaping handlers still require both a **shared data mechanism** (Options 1–3 above or `.clone()`) and **synchronized mutable handles** (`Mutex<T>` / `RwLock<T>` / channels) backed by a **first-class declaration marker** rather than ad-hoc compiler allowlists.

### 2. Non-Lifetime Replacements for Returned Borrows (`&'a T` / `&'a mut T`)
Without lifetimes, no function can return a reference borrowing from a mutable parameter:
- **No borrowing pull iterators:** `Iterable.iter(self) -> Iterator` is unsound without lifetimes ([#6](./01-soundness-surface-and-counterexamples.md)). Iteration must use **built-in place-projection loops** (`for x in xs / mut xs / move xs`), **push (`ForEach`) callbacks**, and **owning pull streams** (`Cursor<T>`).
- **Place-based or callback-based container access:** Mutating entries in place requires direct place indexing (`users["ada"].age += 1`) or inline `mut` callbacks (`users.with_mut("ada", (mut u) -> ...)`).
- **In-place container ownership ops:** Explicit `swap`, `take`, `replace`, `remove`/`pop` are required so algorithms like `Array.sort_by` do not deep-clone `O(n log n)` times.
- **A getter/DTO ergonomics story:** Public fields, immutable/CoW data, callbacks, or explicit `.clone()`.

### 3. Closure Stratification
Because inline callbacks replace returned borrows, closures must stratify along two axes:
- **Borrowed (non-escaping) vs. owned (escaping):** Inline callbacks (`for_each`, `mutex.with`, `with_mut`) must borrow outer locals (including `mut`) without lifetimes and therefore cannot escape into structs, arrays, returns, or detached tasks. Escaping closures must own or share all captures.
- **Immutable `() -> T` vs. mutable single-owner `mut () -> T`:** An escaping closure owning mutable state is single-owner and cannot be copied or called concurrently; one capturing only shareable state is copyable and race-free.
- **Higher-order + `spawn` & tear-off rules:** Real stdlib idioms (`calls.map((c) -> spawn { ... })`, bound method tear-offs `relay.next_event`) need explicit scope and capture rules.

### 4. Ownership-Aware Core Language Boundaries
- **Pass modes (`read`, `mut`, `move`) + exclusivity checks:** Including aliasing through interface field links (`items as raw_items` + `upcast<I>()` — [#3](./01-soundness-surface-and-counterexamples.md)) and compound assignment evaluation order (`a[f(mut a)] = g(mut a)`).
- **Non-copyable `Future<T, E>` (when `T` or `E` is mutable):** Double `await` cannot duplicate owned mutable values ([#8](./01-soundness-surface-and-counterexamples.md)).
- **No aliasing patterns or shallow spreads:** Chained alias patterns (`let a: let b = order`, `let whole: Order { items } = order` — [#4](./01-soundness-surface-and-counterexamples.md)) and shallow spreads (`Order { ...o1 }`, `[...xs]` — [#5](./01-soundness-surface-and-counterexamples.md)) must consume (`move`) or require shareable fields/elements.
- **Moving `match`/`if let` & constructor ergonomics:** The spike hit ~145 clones from borrowed-by-default constructors and ~34 clones from `match`/`if let` always borrowing named locals ([`01-mut-impl-spike-findings.md` §4.2](./01-mut-impl-spike-findings.md)). Moving pattern matches (`match (move x)` or dead-local auto-move) and a constructor convention are needed under *any* single-ownership model.

### 5. CFG-Level Move & Unwinding Analysis (`throw` / `catch` / `defer` / `mut`)
- **CFG dataflow tracking:** Moves across `break`/`continue`, short-circuit ops (`&&`/`||`/`??`), and throwing edges into `catch` ([#19](./01-soundness-surface-and-counterexamples.md), [`01-mut-impl-spike-findings.md` §5](./01-mut-impl-spike-findings.md)).
- **`defer` + move interaction:** A local read by `defer` cannot be moved before block exit (including `return move x` — [#17](./01-soundness-surface-and-counterexamples.md)). Resource construction that returns on success and closes on error wants `errdefer` or scoped cleanup to avoid `Mutex` workarounds (`mcp.Connection.connect`).
- **Exception-safe `mut` parameters:** Vacating a `mut` parameter across a fallible call leaves the caller's slot uninitialized on unwind ([#18](./01-soundness-surface-and-counterexamples.md)).

### 6. Dynamic-Boundary Soundness (BAML-Specific)
- **No runtime erasure of sharing/mutability across `unknown` & interfaces:** Whatever separates shared/read-only values from uniquely-owned mutable values must survive widening to `unknown`/interfaces and runtime `is`/`match` narrowing.
- **Reified `PassMode` & closure mutability:** Dynamic invocation (`reflect.call_any`, `Package.get_function`, host FFI) must preserve `mut`/`move` pass modes and `mut (A) -> B` vs. `(A) -> B` so runtime calls cannot corrupt ABIs or race ([#13](./01-soundness-surface-and-counterexamples.md), [`01-mut-impl-spike-findings.md` §2](./01-mut-impl-spike-findings.md)).
- **Ownership-safe `reflect.*` & globals:** `AnyClass.get<T>` cannot hand out mutable aliases from a read-borrow; `Field._owner` cannot escape a read-borrow; top-level globals (and `Package.get_global<T>`) must hold only shareable/synchronized values ([#10–#12](./01-soundness-surface-and-counterexamples.md)).
- **Compiler-desugared constructs, builtins & FFI:** Tagged templates (`values: unknown[]`), `<Fn>@spec`, `$trace`/`btel`, `uint8array`, `reflect.class.Builder`, container intrinsics (`Array.filled`, `Array.at`, `Map.get_or_insert`), and mutable handles crossing Python/TS/Go FFI all require explicit ownership/snapshot/guard semantics ([#14–#16](./01-soundness-surface-and-counterexamples.md)).

### 7. Tree-Only Mutable Graphs (and Cycle Story If Dropping GC)
- Single ownership enforces a strict tree on mutable values: cyclic mutable structures require **arena + integer indices** or **synchronized handles (`Mutex`)**.
- If deleting the tracing GC remains a goal, `Mutex<T>` and dynamic `BEP-066` `Package` globals (`Package -> global -> instance/closure -> Package`) can still form cycles, requiring a targeted cycle collector or `Weak<T>`.

---

### Summary: Invariant vs. Choice-Dependent Requirements

Requirements **#2a–c, #3, #4, #5, #6b–d, and #7** are **invariant** — forced by single ownership + no lifetimes under *every* option. Replacing `ReadOnly<T>` specifically changes **#1b (long-lived sharing)**, **#2d (getter/DTO ergonomics)**, and **#6a (soundness across `unknown`/interfaces/narrowing)** — which is where Options 1–3 above differentiate themselves.
