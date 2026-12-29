# Data-Race Prevention Landscape: Approaches & Alternatives to `ReadOnly<T>`

> Companion notes on [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md).
> Surveys the broader programming-language landscape for preventing data races — spanning battle-tested successes, active experiments, and notable failures — and compares them against BAML's proposed `Single-Owner + ReadOnly<T>` model.

---

Every data race requires three things simultaneously: **concurrency**, **aliasing (sharing)**, and **unsynchronized mutability**. Every approach in PL history prevents data races by breaking at least one of those three — statically, dynamically, or architecturally.

In [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md), BAML's proposed `Single-Owner + ReadOnly<T>` model sits in the **static ownership + transitive immutability** family (essentially a simplified descendant of Microsoft Midori / Rust / Blood, tailored to avoid lifetimes and enable deleting the tracing GC).

Below is a broad landscape of the other options — spanning battle-tested successes, active experiments, and notable failures — and how they compare to BAML's goals.

---

## 1. Value Semantics & Immutability (Eliminate Shared Mutability Globally)

### A. Mutable Value Semantics + Copy-on-Write — **Successful (Swift) / Experimental (Hylo)**
* **How it works:** Every assignment (`let b = a`) *logically* copies — no two variables ever alias mutable state. Under the hood, values are reference-counted and mutate in place when `rc == 1`, only copying on write when `rc > 1` (Swift's `Array`/`Dictionary`/`struct`, Hylo/Val's `let`/`inout`/`sink`).
* **Why it's the closest rival to `ReadOnly<T>`:**
  * **No `T` vs `ReadOnly<T>` type split** and **no "use of moved value" errors**. Sharing a value across tasks is just passing it; as long as nobody mutates it, it's O(1) refcount-shared automatically.
  * Still keeps the heap acyclic (outside `Mutex`/handles), so it **still lets you delete the tracing GC** (Swift/Perceus RC).
* **Trade-offs:** Silent O(N) performance cliffs when code accidentally mutates a value with `rc > 1` (especially inside closures); doesn't force AI/humans to notice unintended aliasing the way a compile error does.

### B. Immutable-by-Default + Persistent Data Structures — **Successful (Clojure, Haskell, Erlang/Elixir, Lean 4)**
* **How it works:** *Everything* is effectively `ReadOnly` by default. Updates return new versions using structural sharing (HAMTs/trees), or — in **Lean 4 / Koka (Perceus)** — the runtime checks `rc == 1` and mutates in place invisibly. Shared mutable state only exists via explicit cells (`Atom`, `Agent`, `ETS`, `Mutex`).
* **Pros:** Zero type qualifiers, zero aliasing bugs, trivial O(1) snapshots for `btel` telemetry, and Perceus-style RC gives GC-free execution.
* **Cons:** Ergonomically foreign to imperative/OOP patterns (updating deeply nested fields requires lenses or copy-update syntax), higher allocation churn when not uniquely owned, and LLMs trained mostly on Python/TS/JS write idiomatic imperative code much more reliably.

### C. Shared-Nothing Actors + Copy-on-Send — **Successful (Erlang/Elixir, Web Workers, early Akka)**
* **How it works:** Each task/actor has an isolated private heap. Messages between actors are deep-copied (except ref-counted immutable blobs like Erlang binaries).
* **Pros:** Zero type-system complexity; per-actor heaps eliminate global STW GC pauses naturally; great fault isolation.
* **Cons:** Copy tax for large structured data (Erlang had to add ETS shared tables and off-heap binaries as escape hatches); awkward for shared caches or in-place parallel fan-out.

---

## 2. Static Aliasing, Ownership & Capability Type Systems

### A. Ownership + Borrow Checking + Lifetimes — **Successful (Rust), Precursor (Cyclone)**
* **How it works:** Compile-time Aliasing XOR Mutability (`&T` vs `&mut T`), lifetime parameters (`'a`), plus `Send`/`Sync` marker traits.
* **Pros:** Gold standard for zero-cost memory and race safety without GC.
* **Cons:** Lifetime parameters leak into struct definitions, traits, and return types — causing the exact multi-turn refactor friction BAML's design explicitly wants to avoid for AI-authored code.
* **Stealable idea:** `Send`/`Sync`-style auto-traits are independent of lifetimes and cleanly separate thread-safe types from thread-local handles (like unsynchronized FFI handles).

### B. Reference Capabilities — **Experimental / Cult-Successful (Pony), Discontinued (Midori/M#)**
* **Pony (`iso`, `trn`, `ref`, `val`, `box`, `tag`):** Encodes mutability, aliasing, and cross-actor sendability in a 6-point capability matrix, plus `recover` blocks that safely promote a local mutable graph (`ref`) into an isolated (`iso`) or immutable (`val`) one without copying.
  * *Why it struggled for adoption:* 6 capabilities + viewpoint adaptation (`a->b`) + ephemeral types (`iso^`) creates a brutal cognitive wall.
* **Midori / M# (`mutable`, `readonly`, `isolated`, `immutable`):** Proven at OS scale inside Microsoft (project later cancelled). Required permission polymorphism (`<permission P>`, `readable+`) to avoid duplicating code across permissions. BAML's `ReadOnly<T>` design is essentially Midori boiled down to its minimal viable core.

### C. Region-Based Isolation & Cowns — **Actively Shipping (Swift 6) / Experimental (Microsoft Verona)**
* **Swift 6 (`actor` + `Sendable` + SE-0414 Region-Based Isolation):** Lets you write normal aliased mutable classes locally; the compiler computes connected object graphs ("regions") and allows transferring a whole disconnected mutable graph across tasks (`sending`) without requiring `Sendable` or freezing it.
  * *Cautionary tale:* Swift 6's rollout has been notoriously painful — viral `Sendable` annotations across closures/generics, actor reentrancy logic bugs (memory-safe, still semantically racy), and opaque region-merging diagnostics.
* **Project Verona (Regions + Cowns):** Groups arbitrary mutable graphs (including cycles!) into an **isolated region** owned by a **cown** (concurrent owner), accessed via deadlock-free multi-cown `when (a, b) { ... }`.
  * *Why it's interesting:* Solves strict single-ownership's main weakness (graphs / cyclic mutable structures) without forcing `Mutex` on every node.

### D. Modal / Qualifier Systems for GC'd Languages — **Experimental / Production-Niche (OxCaml)**
* **OxCaml (Jane Street's OCaml 5 extensions):** Adds orthogonal *modes* (`uncontended`/`shared`/`contended`, `portable`/`nonportable`, `unique`/`aliased`, `local`/`global`) on top of standard GC'd OCaml. Sequential code stays aliased and mutable with zero move errors; data-race checks (`contended`/`portable`) kick in only at parallelism boundaries.
* **Trade-off for BAML:** Great sequential ergonomics, but keeping arbitrary single-threaded mutable aliasing means **you cannot delete the tracing GC**, and single-threaded silent-aliasing bugs remain possible.

### E. Region-Effect Disjointness & Fractional Permissions — **Mostly Academic (DPJ, Boyland, Chalice)**
* **Deterministic Parallel Java (DPJ):** Annotates fields with named regions and methods with `reads R, writes R` effects; the compiler proves parallel branches touch disjoint regions (yielding both race-freedom and determinism).
* **Fractional Permissions:** Splits a write permission (`1.0`) into read fractions (`0.5 + 0.5`) across threads and rejoins them back to `1.0` to mutate again — solving `ReadOnly<T>`'s "one-way freeze" limitation.
* **Why they stayed academic:** Heavy annotation burden; structured concurrency (`scope` borrowing) already captures ~90% of temporary read-splitting without explicit fractions.

### F. Transitive Qualifiers Without Uniqueness — **Cautionary Failure (D's `shared`/`immutable`/`const`)**
* **What D tried:** Thread-local globals by default + deep `immutable` + `shared` for cross-thread mutable state.
* **Why it failed in practice:**
  1. **Qualifier explosion:** Functions had to be templated or use `inout` wildcards to handle mutable/`const`/`immutable` variants.
  2. **Unsound `shared` escape hatch:** Without ownership transfer or lock-coupled capabilities, locking a `shared` mutex had no safe way to strip `shared` from the guarded data — forcing unsafe `cast()`.
  3. **Hard to create `immutable`:** Without single-ownership/uniqueness, safely transitioning a freshly-built mutable object to `immutable` required fragile `pure` heuristics or `assumeUnique`.
* **Direct lesson for BAML:** Single-ownership solves #3, and `Mutex<T>.with((mut x) -> ...)` solves #2. Watch #1 carefully — specifically whether `self` vs `self: ReadOnly<Self>` or `(A) -> B` vs `mut (A) -> B` causes API duplication on containers and higher-order functions.

### G. Shallow / Alias-Permitting Const — **Failed for Race Safety (C++ `const`, Java `final`, TS `Readonly<T>`)**
* Only promises *"this alias won't write"*, not *"nobody else is writing."* Completely unsound for data-race prevention. (Also underscores Open Question #1 in [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md): naming BAML's deep, alias-safe qualifier `ReadOnly<T>` risks colliding with C++/TS/Midori mental models where `readonly`/`const` allows concurrent writers.)

---

## 3. Concurrency-Model & Runtime Approaches (Minimal Type-System Complexity)

### A. Single-Threaded Event Loop / Cooperative Async — **Wildly Successful (JS/Node, Python `asyncio`, Lua)**
* **How it works:** User code runs on one thread; tasks only interleave at `await`.
* **Pros:** Eliminates low-level memory data races with zero ownership friction.
* **Cons:** No multi-core CPU parallelism without separate isolates; **does not prevent logical races across `await` boundaries** (two tasks mutating the same `Order` across an LLM/HTTP call — very common in AI-authored code); doesn't help drop the tracing GC.

### B. Software Transactional Memory (STM) — **Successful in FP (Haskell, Clojure), Failed in Imperative Languages (C++, Java, C#)**
* **How it works:** Shared mutations run inside optimistic `atomically { ... }` transactions; conflicting commits retry automatically.
* **Why it failed in imperative languages:** Cannot safely roll back I/O (`http.post`, logging, FFI calls); poor performance on large read/write sets; livelock under contention. Only really works when side effects are statically forbidden inside transactions (Haskell's `STM` monad).

### C. Runtime Freezing / Dynamic Ownership — **Niche / Struggling (Ruby Ractors, Python Subinterpreters)**
* **How it works:** Objects are deeply frozen (`obj.freeze` / `Ractor.make_shareable`) or invalidated on move at runtime when crossing task boundaries.
* **Pros:** Zero static type friction.
* **Cons:** Bugs surface in production instead of at compile time; deep-freezing walks the object graph in O(N) at runtime; Ruby Ractors hit severe ecosystem friction because libraries implicitly mutated global state.

### D. Dynamic Race Detection — **Successful Pragmatic Compromise (Go `-race`, TSan)**
* **How it works:** Allow shared mutable state in the language; rely on programmer discipline + channels + an instrumented race detector during tests.
* **Pros:** Dead-simple language design.
* **Cons:** Only catches races on executed test schedules; too expensive (2x–10x overhead) for always-on production; lets AI-generated races compile cleanly and fail later.

### E. Static Lock-Set Checking — **Moderately Successful as a Linter (Clang `-Wthread-safety` / `GUARDED_BY`, Race-Free Java)**
* **How it works:** Annotate fields with `GUARDED_BY(mu)`; compiler checks the lock is held on every access.
* **Pros:** Scales well on legacy aliased-mutable codebases (used heavily at Google).
* **Cons:** Easily subverted by pointer aliasing unless paired with ownership; verbose; doesn't eliminate GC.

### F. Automatic Lock-Per-Argument / Monitors & Concurrent Revisions — **Niche / Experimental (SCOOP/Eiffel, MSR Concurrent Revisions)**
* **SCOOP:** Automatically acquires locks on all `separate` arguments before entering a method. Simple in theory, unpredictable contention/deadlocks in practice.
* **Concurrent Revisions:** Forking a task forks versioned memory snapshots; joining merges conflicting writes with user-defined merge functions (like Git for heap memory). Neat for deterministic simulations, impractical for general application code.

---

## Summary: Where BAML's Design Sits & Key Alternatives to Weigh

| Approach | Compile-time Race Free? | No Lifetimes? | Enables Deleting GC? | Main Risk / Cost |
|---|---|---|---|---|
| **BAML Proposal (`Single-Owner + ReadOnly<T>`)** | Yes | Yes | Yes (Drop + RC + small cycle collector) | `T` vs `ReadOnly<T>` split; one-way freeze; no cyclic mutable graphs |
| **Mutable Value Semantics + CoW (Swift / Hylo)** | Yes | Yes | Yes (RC + CoW) | Silent O(N) copies on accidental sharing; hides aliasing mistakes |
| **Immutable-by-Default + Perceus RC (Lean 4 / Clojure)** | Yes | Yes | Yes | Unfamiliar imperative ergonomics for LLMs & JS/Python devs |
| **Modal Qualifiers / Region Isolation (OxCaml / Swift 6)** | Yes | Yes | **No** (single-thread cycles remain) | Complex inference/diagnostics; viral `Sendable`/mode bounds |
| **Actors + Copy-on-Send (Erlang)** | Yes | Yes | Per-actor GC (no global STW) | Copy overhead; awkward shared read-heavy state |
| **Event Loop (JS / Python)** | Memory only (logical races remain) | Yes | **No** | Interleaving bugs across `await`; single-core bound |

### Key Takeaways for Pressure-Testing `ReadOnly<T>`

If we want to pressure-test `ReadOnly<T>` before locking it into a BEP, the **two most serious alternative designs** that still satisfy *all* of BAML's constraints (compile-time race freedom + zero lifetimes + path to deleting the tracing GC) are:

1. **Mutable Value Semantics + CoW (Swift/Hylo style)** — trades BAML's explicit `ReadOnly<T>` + move errors for simpler types at the cost of implicit copies when mutating shared values.
2. **Immutable-by-Default + Perceus-style in-place reuse** — flips the default so everything is `ReadOnly` and mutation is opt-in/local, eliminating the `T` vs `ReadOnly<T>` split at the cost of imperative ergonomics.

And if we stick with `Single-Owner + ReadOnly<T>`, the biggest historical pitfalls to guard against are **D's qualifier-duplication trap** (around `self` vs `self: ReadOnly<Self>` and generic collections) and **C++/TS's `readonly` naming confusion** (since BAML's `ReadOnly<T>` is actually *deeply immutable modulo `Mutex`*, not just a read-only view of someone else's mutable object).
