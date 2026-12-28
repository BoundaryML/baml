# BAML Mutability, Ownership, Concurrency & Runtime Architecture

> **Status:** Converged Working Design (Pre-BEP — ready for team review & open-question resolution)
> **Design Target:** AI-authored, human-reviewed BAML code — compile-time data-race freedom, zero lifetimes, zero `linear` boilerplate, live dynamism (`reflect.Package.compile` / `BEP-087` / `btel`), and a clean path to deleting the tracing GC.

---

## Executive Summary

BAML's current model has JavaScript/Python-style aliased mutable classes and arrays on top of a Stop-The-World moving GC. That creates three compounding problems:

1. **Silent aliasing & concurrency bugs** — especially in AI-generated code, where two tasks or functions accidentally mutate the same object and only blow up in production.
2. **Closure & callback friction** — no principled distinction between inline callbacks that borrow stack locals and escaping closures stored in structs, arrays, or detached tasks.
3. **Heavy GC tax across the entire runtime** — manual `push_root`/`get_root` in every Rust builtin, STW safepoint polls on loop backedges, Cranelift stack maps, WASM safepoint site tables, `HANDLE_TABLE` bridge indirection, STW parks for hot-swapping, and moving-pointer friction with background `btel` telemetry.

This document proposes a **3-concept language model** that solves all three without dragging in Rust/Blood lifetimes (`'a` / `view T from { u }`), `linear` types (`?Discard`), or Midori's permission polymorphism (`<permission P>`):

1. **Single-owner mutable values by default** (`class`, `T[]`, `map<K, V>`, `set<T>`) + one built-in deep type qualifier **`ReadOnly<T>`** (and `Mutex<T>` as an implicitly shared handle).
2. **Three parameter modes (`x`, `mut x`, `move x`)** unified across regular values, closures (`(A) -> B` vs `mut (A) -> B`), and loops (`for x in xs` / `in mut xs` / `in move xs`).
3. **Structured concurrency by default** (`scope with ... { spawn with ... { ... } }`), with detached tasks as an ordinary stdlib function (`baml.tasks.detach(move f)`).

**Key strategic property:** These language semantics run identically on BAML's existing tracing GC on day 1, **and** unlock deleting the tracing GC afterward (`Deterministic Drop + Atomic RC + tiny Package/Mutex cycle collector`) with zero user-facing breaking changes.

---

## Part 1: The Language Model (User & AI Guide)

### 1.1 Ownership & `ReadOnly<T>`

Every mutable data structure (`class`, `T[]`, `map<K, V>`, `set<T>`) has **one owner at a time**. Primitives (`int`, `float`, `bool`, `null`), `string`, `bytes`, `Mutex<T>`, immutable closures `(A) -> B`, and `ReadOnly<T>` are **O(1) copyable** (copied by value or refcount bump, never moved).

```baml
class Order {
    id: string
    items: string[]
    customer: Customer
}

let a = Order { id: "ord_1", items: ["book"], customer: Customer { name: "Ada" } }
a.items.push("pen")              // ✅ `a` owns `Order` and its `items`

let b = a                        // Moves ownership from `a` to `b`
// a.items.push("x")             // ❌ Compile error: use of moved value `a` (fix: borrow, `.readonly()`, or `.clone()`)
```

When **two or more owners** need to hold the same object (multiple structs, caches, HTTP route handlers, detached tasks), convert it in **O(1)** (zero allocation, zero deep copy) into **`ReadOnly<T>`**:

```baml
let shared: ReadOnly<Order> = b.readonly()   // consumes `b` in O(1) — exact verb TBD (see Open Questions)
let c1 = shared                              // ✅ O(1) copy — `shared` stays alive!
let c2 = shared                              // ✅ O(1) copy — both hold the same `Order`
```

#### Algebraic laws of `ReadOnly<T>`

`ReadOnly<T>` is a **built-in compiler type qualifier** (like `T?`, `A | B`, or TypeScript's `Readonly<T>`), **not** a userland wrapper class:

| Law | Example |
|---|---|
| **Zero runtime box** | `ReadOnly<Order>` points directly to the `Order` object in memory |
| **Idempotent** | `ReadOnly<ReadOnly<T>> == ReadOnly<T>` |
| **No-op on already-shared/primitive types** | `ReadOnly<int> == int`, `ReadOnly<string> == string`, `ReadOnly<Mutex<T>> == Mutex<T>` |
| **Distributes over unions** | `ReadOnly<A \| B> == ReadOnly<A> \| ReadOnly<B>` |
| **Unambiguous with postfix `T[]` and infix `\|`** | `ReadOnly<Order[]>` (read-only list of read-only orders) vs `ReadOnly<Order>[]` (mutable list of read-only orders); `ReadOnly<A \| B>` vs `ReadOnly<A> \| B` |
| **Covariant** | `ReadOnly<Dog[]>` coerces to `ReadOnly<(Dog \| Cat)[]>` |
| **Read-borrow coercion** | `ReadOnly<Order>` passes directly to any read-borrow parameter `f(o: Order)` |

#### Dot-syntax rules on `s: ReadOnly<Order>`

Suppose `class Order { id: string, items: Item[], customer: Customer, db: Mutex<DbPool> }`:

1. **Field reads (`s.field`) & indexing (`s[i]`) → Deep `ReadOnly<...>` projection (O(1)):**
   - `s.id` → `string`
   - `s.items` → `ReadOnly<Item[]>` (O(1); can outlive `s`!)
   - `s.items[0]` → `ReadOnly<Item>` (O(1))
   - `s.db` → `Mutex<DbPool>` (still lockable via `s.db.with(...)`!)
2. **Field / index writes → Compile error:**
   - `s.id = "x"`, `s.db = other_db`, `s.items[0] = x` → ❌ compile error.
3. **Method calls (`s.method(...)`) → 4 receiver modes:**

```baml
class Order {
    id: string
    customer: Customer
    backup: Customer
    use_backup: bool

    // 1. Read-borrow: callable on BOTH `Order` and `ReadOnly<Order>`
    function id(self) -> string { self.id }

    // 2. Exclusive mut borrow: callable ONLY on mutable `Order`
    function switch_to_backup(mut self) { self.use_backup = true }

    // 3. Move receiver: consumes mutable `Order` (can move fields out in O(1))
    function into_customer(move self) -> Customer { self.customer }

    // 4. ReadOnly receiver: callable ONLY on `ReadOnly<Order>`
    //    Inside, fields project to `ReadOnly<...>` → O(1) zero-copy return!
    function primary_customer(self: ReadOnly<Self>) -> ReadOnly<Customer> {
        if self.use_backup { self.backup } else { self.customer }
    }
}
```

- **No method overloading** between `self` and `self: ReadOnly<Self>` (keeps dispatch unambiguous for humans and AI).
- **`s.clone()`** calls `clone(self) -> Order` (read-borrow) and returns a fresh **mutable** `Order`. (`let s2 = s` already shares `ReadOnly<Order>` in O(1) without `.clone()`.)
- **Interfaces:** `ReadOnly<T>` automatically satisfies any interface whose methods are all `self` or `self: ReadOnly<Self>` (e.g., `ToJson`, `Eq`, `Hash`, `ForEach<E>`), and does not satisfy interfaces with `mut self` or `move self`.

#### Shared mutable state: `Mutex<T>`

`Mutex<T>` is an **implicitly shared handle** (like `Arc<Mutex<T>>` in Rust or `Shared<Mutex<T>>` in Blood, without the outer wrapper):

```baml
let cache: Mutex<map<string, ReadOnly<Order>>> = Mutex.new({})

// Lookup releases the map lock immediately and returns ReadOnly<Order>? in O(1):
function get_cached(cache: Mutex<map<string, ReadOnly<Order>>>, k: string) -> ReadOnly<Order>? {
    cache.with((mut m) -> m.get(k))
}
```

#### No returned mutable borrows (no lifetimes!)

BAML deliberately **does not** allow functions to return borrowed references into mutable parameters (no Rust `&'a mut` or Blood `-> view T from { self }`). When accessing data inside a mutable object, use:
1. Direct field/index access (`order.items[i].qty += 1`) — zero copy
2. Fields already typed `string` / `ReadOnly<...>` / `Mutex<...>` — O(1) return from `self` methods
3. `self: ReadOnly<Self>` methods on `ReadOnly<T>` — O(1) return
4. Borrowed inline callbacks (`order.with_primary_customer((c) -> ...)`) — zero copy, zero lifetimes
5. `.clone()` or `move self`

---

### 1.2 Three Parameter Modes, Unified with Closures

Every parameter uses one of **3 modes**:

| Parameter syntax | Meaning | Works on `Order`? | Works on `ReadOnly<Order>`? |
|---|---|---|---|
| `x: T` *(default)* | Read-only borrow for duration of call | Yes (zero copy) | Yes (zero copy, 0 RC ops) |
| `mut x: T` | Exclusive mutable borrow | Yes (in-place mutation) | No (compile error) |
| `move x: T` | Takes ownership | Yes (moves `x`) | Yes (if `T` is `ReadOnly<...>`, O(1) copy) |

**Closures use the exact same rules — zero extra concepts:**

| Regular Value | Closure Equivalent | Behavior |
|---|---|---|
| `ReadOnly<Order>` (immutable, RC) | `(A) -> B` | Immutable closure — O(1) copyable, race-free, callable concurrently, storable in `((A) -> B)[]` |
| `Order` (mutable, single-owner) | `mut (A) -> B` | Mutable closure — single-owner, moves on `let`/`push(move cb)`, storable in `(mut (A) -> B)[]` |
| `x: T` / `mut x: T` (param) | `f: (A) -> B` / `f: mut (A) -> B` (param) | **Borrowed (inline):** can borrow outer locals (e.g., `total += n`) on the stack; cannot escape into structs/arrays/tasks |
| `move x: T` (param) | `move f: (A) -> B` / `move f: mut (A) -> B` (param) | **Owned (escaping):** can be stored in arrays/structs, returned, or detached |

- **No `move` on return types or struct fields:** Return types (`-> (A) -> B`) and fields (`handler: (Request) -> Response`) are always owned.
- **Bidirectional capture inference:** When a closure literal is in an escaping position (`move f`, return, array/struct literal), captures are moved/RC-copied automatically (no `move () -> ...` keyword clutter). If a moved local is used again afterward, the compiler emits a 1-line error suggesting `.readonly()`, `.clone()`, or `Mutex.new(...)`.

```baml
// Borrowed inline callback — mutates outer `total` directly, zero heap alloc:
function for_each<T>(xs: T[], f: mut (T) -> void) {
    for x in xs { f(x) }
}
let total = 0
for_each(nums, (n) -> { total += n })   // ✅ borrows `total` in place

// Array of immutable callbacks — thread-safe middleware / event handlers:
let cfg = build_config().readonly()
let handlers: ((Request) -> Response)[] = [
    (req) -> handle_a(req, cfg),
    (req) -> handle_b(req, cfg),
]

// Array of mutable closures — each uniquely owns its state:
let a = Counter { n: 0 }
let b = Counter { n: 10 }
let cbs: (mut () -> int)[] = [
    () -> { a.n += 1; a.n },            // moves `a`
    () -> { b.n += 1; b.n },            // moves `b`
]
for cb in mut cbs { print(cb()) }       // 1, then 11
```

*(Restriction: Because `T[]` owns its elements, two closures stored in an array cannot both borrow the same mutable local `count`; wrap shared state in `Mutex<int>`, which makes both closures plain immutable `() -> void`.)*

---

### 1.3 Iteration Without Lifetimes (`for` Loops, `ForEach`, `Cursor`)

Loop modes sit on the **collection**, matching call sites 1-to-1:

```baml
for x in xs      { ... }   // read-borrows `xs` → `x` is a read borrow
for x in mut xs  { ... }   // mut-borrows `xs`  → mutate `x` in place
for x in move xs { ... }   // consumes `xs`     → each `x` is owned
```

- **Built-in collections (`T[]`, `map<K, V>`, `set<T>`, ranges):** lowered directly to index/slot loops in MIR (zero callback overhead).
- **Custom containers (push / internal iteration — zero lifetimes, Go 1.23 `iter.Seq` style):**

```baml
interface baml.ForEach<T>     { function each(self, yield: mut (T) -> bool) -> void }
interface baml.ForEachMut<T>  { function each_mut(mut self, yield: mut (mut T) -> bool) -> void }
interface baml.ForEachMove<T> { function each_move(move self, yield: mut (move T) -> bool) -> void }
```

`for x in mut container` desugars `break` → `return false` and `continue` → `return true`. Because `yield` is a borrowed inline closure, BAML's whole-program MIR inliner inlines `each_mut` + the closure body down to a raw `while` loop (and recursive tree traversals use the native call stack instead of heap-allocating a cursor stack).

- **Stateful pull streams & lockstep `zip`:**

```baml
interface baml.Cursor<T> {
    function next(mut self) -> T?
}
```

Every `Cursor<T>` automatically bridges to `for` loops (`while let x = self.next() { if !yield(move x) { return } }`). Zipping arrays uses an index loop or `zip_each` / `zip_each_mut`; zipping streams uses `ZipCursor<A, B>`.

---

### 1.4 Structured Concurrency (`scope`, `spawn`, `with`)

- **`spawn` is structured by default:** lexically bound to the nearest enclosing `scope { ... }`. No named scopes, no separate `fork` keyword.
- **Zero-copy borrowing across concurrent tasks:** Because `scope` guarantees every child finishes before `scope` exits, `spawn` blocks may read-borrow outer variables declared outside `scope` — **no `.readonly()` needed for temporary fan-out!**
- **Detached background tasks** use an ordinary stdlib function (no keyword): `baml.tasks.detach(move f)` where `f: () -> void` (escaping immutable closure — cannot capture borrowed locals).
- **`with` modifiers (BEP-040)** compose on both `scope` and `spawn`:
  - `scope with Timeout(5s), ConcurrencyLimit(10) { ... }`
  - `spawn with Timeout(2s) { body }` is exact sugar for `spawn { scope with Timeout(2s) { body } }`.
- **Combinators remain plain library functions** over `Future<T, E>[]` (`baml.future.all`, `race`, `any`, `all_settled`) — no hardcoded `race {}` syntax that breaks on dynamic arrays.
- **Cancellation semantics (handle-driven, reuses existing BAML machinery):**
  - Normal `scope` exit waits for all spawned children to settle.
  - Deliberate `fut.cancel()` is **not** a scope-killing error (enabling clean `race` / `any`).
  - Unhandled `throw`, `Timeout`, or outer cancellation cancels all remaining children via BAML's existing `CancelToken` (`baml.panics.Cancelled`, non-swallowed by wildcard `catch`), runs **shielded `defer`** blocks (already implemented in `baml_compiler2_mir/src/lower.rs`), and waits for all children to finish settling before propagating out of `scope`.

```baml
function fetch_dashboard(order: Order, urls: string[]) -> Response[] {
    scope with Timeout(10s), ConcurrencyLimit(8) {
        let tasks: Future<Response>[] = []
        for url in urls {
            // Borrows `order` read-only across concurrent tasks — zero `.readonly()`, zero `.clone()`!
            tasks.push(spawn { http.get(url, order.id) })
        }
        return baml.future.all(move tasks)
    }
}
```

---

## Part 2: Runtime Architecture — GC Today, Zero-GC Tomorrow

### 2.1 Why Single-Ownership Makes the Tracing GC Optional

Once mutable values are single-owner and shared values are `ReadOnly<T>`, almost the entire heap is **cycle-free by construction**:

| Value Kind | Can form cycles? | Zero-GC Strategy |
|---|---|---|
| Mutable `class`, `T[]`, `map`, `set` | **No** (strict tree) | **Deterministic drop** at scope exit — **0 atomics, 0 RC ops** (alloc writes plain `rc = 1`, drop frees directly) |
| `ReadOnly<T>` (no `Mutex`), `string`, `bytes`, `Image`, immutable closures | **No** (strict DAG — children frozen before parent) | **Atomic RC** (`atomic_inc` only on store/project/copy; borrowed params `x: T` do **0 RC ops**; static/global literals use `rc = IMMORTAL` → **0 atomic writes**) |
| `Mutex<T>`, `Channel<T>`, dynamic `Package` (`BEP-066`) | **Yes** | Atomic RC + **tiny Bacon-Rajan cycle collector** scoped *only* to `Package` and `Mutex` containers |

#### How O(1) `.readonly()` works with RC (no graph walk)

1. Every heap object reserves a 4-byte `rc` header initialized with a **non-atomic store `1`** at allocation.
2. While mutable, the compiler knows statically `rc == 1`: mutation, borrows, moves, and drops execute **zero atomic instructions** (dropping a mutable object frees directly, only running `atomic_dec` on any `ReadOnly<...>` / `Mutex<...>` fields inside it).
3. `.readonly()` is an **O(1) compile-time type transition** (no runtime walk). Once `ReadOnly<T>`, copying or projecting a nested field (`let xs = o.items`) runs `atomic_inc(&xs.rc)`, and dropping runs `atomic_dec` (recursively `atomic_dec`ing heap fields on `0`).

### 2.2 Concrete Impact Across BAML's Subsystems

```mermaid
flowchart LR
    Lang["Single-Owner + ReadOnly + scope"] --> Runtime["Drop + Atomic RC + Package/Mutex Cycle Collector"]
    Runtime --> Rust["Safe Rust Builtins & SDK (&T, &mut T, BamlBox, BamlArc)"]
    Runtime --> Wasm["Smaller WASM & Cranelift (No Safepoints / Stack Maps)"]
    Runtime --> Tel["O(1) Async btel Telemetry on Pure ReadOnly Data"]
    Runtime --> Swap["Lock-Free RCU SwapTable (BEP-087, No STW Park)"]
    Runtime --> Bridge["Direct RC Bridge Handles (No Global HANDLE_TABLE)"]
```

1. **Rust builtins & Rust SDK (`std_*`, `reflect`, `bex2_embed`):**
   - Deletes all manual `w.push_root(...)` / `w.get_root(...)` ceremony (no moving pointers!).
   - Clean 1-to-1 safe Rust mapping:
     - `x: T` → `&T` (`&str`, `&[u8]`, `&Order`)
     - `mut x: T` → `&mut T` (**sound!** BAML single-ownership literally satisfies Rust's `&mut` no-aliasing rule)
     - `move x: T` → `BamlBox<T>` (`Send`, `!Clone`, deterministic `Drop`)
     - `ReadOnly<T>` / `string` / `bytes` → `BamlArc<T>` (`Clone + Send + Sync` — pass straight to Tokio/Hyper)
     - `(A) -> B` / `mut (A) -> B` → `Arc<dyn Fn + Send + Sync>` / `Box<dyn FnMut + Send>`
2. **Always-on `btel` telemetry:**
   - **Pure-data `ReadOnly<T>`, `string`, `Image`, `bytes`** (`has_interior_mut == false` on `TypeDescriptor`): hot thread does **one O(1) `atomic_inc`** on the root (~5–10 ns — cheaper than the `btel_ringbuffer` push itself!) and hands the stable pointer to the background `btel_processor` thread. Zero hot-path deep copy, zero GC pinning, zero STW pause distortion in `btel_clock` spans.
   - **Mutable classes passed to traced calls:** still snapshot their mutable shell on the hot thread (required even *with* a GC, because mutability would otherwise race), while O(1)-retaining all immutable `string`/`Image`/`ReadOnly<T>` leaves — and because mutable objects are strict trees, the walker needs no cycle visited-table.
   - **Cleanup safety:** Delaying *RAM* freeing for background telemetry is desirable; external OS resources (`File`, `Socket`, `DbConn`) stay closed deterministically via `defer` / `with` (and `btel` never retains `Mutex`/`Resource` handles via RC).
3. **`reflect.Package.compile` (`BEP-066`) — the critical cycle catch:**
   - Static AOT `TypeDescriptor`s are `IMMORTAL` (0 RC cost). Dynamic `Package` classes/closures hold a strong RC ref to their `Package`, satisfying **P-9** (reachability) and `munmap`ing JIT code immediately on `rc == 0`.
   - **Subtle snag caught during design:** Any `$init` global in a dynamic `Package` that holds an instance of its own class (`let DEFAULT = Config { x: 1 }.readonly()`) or a closure referencing its own functions (`let CB = () -> helper()`) creates an unavoidable **`Package → global → instance/closure → Package` cycle** even with zero `Mutex`es!
   - **Fix:** Either keep a tracing GC, or pair Drop + Atomic RC with a small **Bacon-Rajan trial-deletion cycle collector** tracking *only* `Package` and `Mutex` roots (no stack maps, no STW heap scan).
4. **Hot-swapping (`BEP-087`) & dynamic telemetry control plane:**
   - Replaces STW thread parks and moving-GC redirect repointing with an immutable `SwapTable` / `TelemetryPolicy[]` behind a single `AtomicPtr` (RCU / Epoch-Based Reclamation). Multi-function swaps land atomically in one pointer store; old JIT pages `munmap` as soon as in-flight calls return.
5. **Erased generics + packed fields:**
   - Keep **erased generics + witness tables** by default (fast cold builds, tiny WASM, runtime `BEP-066` types work with pre-compiled generics with zero runtime monomorphization, 1-slot `BEP-087` hot-swaps), paired with packed concrete non-union fields inside classes, packed `bytes`/`int[]`/`float[]`, and opportunistic MIR inlining of tiny hot generics (`map`, `each_mut`).
6. **Host bridges (Python / TS / Go / WASM):**
   - Existing static boundary rule in [program.rs](file:///Users/vaibcode/.gemini/antigravity/worktrees/baml/vm_native_cranelift_parity/baml_language/crates/bex2_boundary/src/program.rs#L1743-L1757) stays unchanged: plain data `class`es cross by value; `ClassKind::RUST` + `Function` + `Future` cross as handles.
   - RC handles (`ReadOnly<T>`, `Package`, `Image`, `Mutex<T>`, `(A) -> B`) pass the stable pointer directly with `atomic_inc` / `baml_handle_release` (eliminating the global `HANDLE_TABLE` lock & GC root table). Any unsynchronized mutable handle crossing FFI carries a lightweight runtime borrow/moved guard (`PyRefCell`-style).

### 2.3 Why This Is Built for AI-Authored Code

- **Python/TS/Go fail AI** by letting shared-mutable races and task leaks compile silently and fail in production.
- **Rust/Blood fail AI** by trapping LLMs in multi-turn global lifetime (`&'a mut` / `view T from { u }`) and `linear` (`?Discard` / `Shared.release`) death spirals.
- **This model** turns `reflect.Package.compile` into a real **soundness gate** where every ownership error has a 1-line local fix (`mut`, `move`, `.readonly()`, `.clone()`, `Mutex.new(...)`).

---

## Part 3: Raw Design Thoughts & Trade-Off Log

*(Preserved raw reasoning from our design exploration so teammates can see **why** we rejected alternatives and where the real tensions live.)*

### 3.1 `ReadOnly<T>` vs. `Shared<T>` vs. `Frozen<T>` (The Naming & Interior-Mutability Tension)

We bounced between three names and caught a real semantic distinction:

- **`Shared<T>` (Blood / Rust `Arc<T>`) != `Frozen<T>` (Midori `immutable T`) in 4 concrete ways:**
  1. **Interior mutability (`Mutex` / `Atomic`):** Suppose `class App { cfg: Config, routes: Route[], db: Mutex<DbPool>, hits: Atomic<int> }`. Calling `Frozen<App>` "frozen" is a semantic lie because `app.db` and `app.hits` can still mutate!
  2. **Strict `Frozen<T>` (banning `Mutex` inside):** Airtight data invariant (100% pure, always hashable, always acyclic, always safe for O(1) telemetry), **but** forces you to either `.clone()` a handle-bag `App { cfg: Frozen<Config>, db: Mutex<DbPool> }` struct on every handler, OR invent a *second* qualifier `Shared<T>` anyway.
  3. **Thawing (`try_unwrap`):** Blood's shallow `Shared<T>` box can O(1)-thaw back to mutable `T` when `rc == 1` because inner fields can't escape on their own. A deep-projecting qualifier (`let xs = order.items` outliving `order`) is **one-way** — `order.rc == 1` doesn't guarantee `order.items.rc == 1`, so thawing requires `.clone()`.
  4. **Box vs. qualifier:** Blood's `Shared<T>` is a nominal linear heap box (`Shared<int>` allocates; `Shared<Shared<T>> != Shared<T>`). Ours is a zero-wrapper built-in type qualifier.

- **Why we landed on ONE deep qualifier — preferring the name `ReadOnly<T>`:**
  - One concept handles both pure data (`ReadOnly<Order>`) and service/world containers (`ReadOnly<App>` where `app.cfg` becomes `ReadOnly<Config>` and `app.db` stays `Mutex<DbPool>`).
  - You **don't** lose any safety invariant of strict `Frozen<T>`:
    - `Mutex<T>` doesn't implement `Hash` / `Eq`, so `ReadOnly<App>` is still rejected as a `map` key while `ReadOnly<Order>` works.
    - A 1-bit `has_interior_mut` flag on `TypeDescriptor` lets `btel` O(1)-retain pure `ReadOnly<Order>` without ever retaining `Mutex`es.
    - Pure `ReadOnly<Order>` still never touches the cycle collector.
  - **Naming preference:** `ReadOnly<T>` feels more intuitive than `Shared<T>` (avoids confusion with Blood's `linear Shared<T>` box) and more honest than `Frozen<T>` when interior `Mutex<T>` is allowed (though note the remaining nuance below: in Midori, `readonly` meant *"someone else might still hold a `mutable` alias!"*, whereas our `ReadOnly<T>` guarantees **no** unsynchronized mutable alias exists anywhere — only `Mutex`/`Atomic`!).

### 3.2 Affine vs. `linear` Types (Why Blood Uses `linear` and Why BAML Shouldn't)

- **Affine ("at most once"):** compiler auto-drops unused values at scope exit and during unwind.
- **Linear ("exact once"):** Blood makes `Fd`, `KvDb`, `Task`, `Shared<T>` `linear` (consumed by destructuring `priv` fields inside the defining module, e.g. `match fd { Fd { raw } => ... }` in [std/os.blood](file:///Users/vaibcode/repos/references/blood/std/os.blood#L323-L333), paired with `defer` / `errdefer`).
- **Why Blood chose `linear`:** Blood refuses hidden `Drop` destructors and hidden RC, wants `close(move fd)?` errors to propagate instead of being swallowed in `Drop`, and wants static leak-freedom even for resources stored in long-lived structs. It works in Blood *only* because Blood has **no exceptions** and its traps **abort the process (`exit 101`, skipping `defer`)**.
- **Why BAML stays affine:** BAML runs embedded inside Python/Node/Go servers and executes dynamic code, so panics (`baml.panics.*`, `Cancelled`) **must unwind the task cleanly**. Linear types clash violently with unwinding exceptions and infect every erased generic with Blood's `?Discard` split (`Vec.new_linear`, `Shared.release_with`). Scoped inline closures (`db.transaction((mut tx) -> ...)`) + `scope` + shielded `defer` give BAML ~95% of the safety at ~10% of the friction.

### 3.3 Systems Language (Blood/Rust) vs. Application Language (BAML)

Stripping away ergonomics (like `A | B` unions) and LLMs (people write games, servers, and tools in BAML too), only **3 real non-ergonomic walls** separate Blood from BAML:

1. **Contiguous unboxed layout + monomorphization** (Blood/Rust — strictly higher raw CPU/SIMD ceiling) **vs.** **uniform reflectable objects + erased generics** (BAML — unlocks `BEP-066` runtime types plugging into pre-compiled code, 1-slot `BEP-087` hot-swap, universal `btel` reflection without `@derive`, fast cold compiles, tiny WASM).
2. **Zero hidden work** (Blood — `linear Shared<T>`, `view T from { u }`, inline-only closures + `service`/`layer`) **vs.** **invisible RC + escaping closures** (BAML — zero lifetimes, first-class closures, `ReadOnly<T>`).
3. **Process-aborting traps** (Blood) **vs.** **task-isolated unwinding** (BAML — mandatory for embedding in host processes).

BAML isn't trying to beat Blood/Rust on raw unboxed CPU throughput — it occupies the gap neither Blood/Rust nor Python/TS/Go fills: **live dynamism + reflection + hot-swap + safe embedding + first-class closures** *with* **compile-time race freedom, native speed, and no GC**.

---

## Part 4: Open Questions Still to Figure Out

1. **Exact conversion verb & naming clarity for `ReadOnly<T>`:**
   - What is the method on `T` that creates `ReadOnly<T>`? (`x.readonly()`, `x.freeze()`, `x.seal()`, or `ReadOnly.from(move x)`?)
   - Sanity-check whether any teammate coming from Midori/TypeScript/C++ gets confused by `ReadOnly<T>` meaning *"permanently shared / no unsynchronized mutable alias exists anywhere"* vs. C++/Midori's `readonly` meaning *"read-only view while someone else might still mutate it."*
   - Confirm whether `ReadOnly<App>` **should** allow `Mutex<T>` inside (1-qualifier Option A) or if we ever want a strict `Pure` / `Frozen` constraint on generics (e.g., `T: Pure` or `T: Hash + Eq`).

2. **`let` vs. `let mut` on local variables:**
   - **Option A (Blood style):** No `let mut` — all `let x` locals are mutable; mutability is governed solely by `x`/`mut x`/`move x` at call/loop boundaries and `ReadOnly<T>` on types.
   - **Option B (Rust style):** `let x` is non-reassignable / non-mutating unless written `let mut x`.

3. **Explicit `mut` and `move` at call sites & assignments:**
   - Free functions: require `add_item(mut order, "x")` and `submit(move order)` at call sites (huge readability win when humans review AI code)?
   - Method receivers: keep bare (`order.add_item("x")`, `order.readonly()`)?
   - Assignments / struct literals (`let b = a`, `Agent { order: a }`): implicit move (Rust style) or explicit `move a`?

4. **Checked exhaustive errors (`throws E` / Blood's `fails { E }`) + `SilentCatch` lint:**
   - Blood's #1 remaining compiler guarantee we haven't adopted here is checked error rows + flagging `catch { _ => () }` silent swallows — huge for AI-written code. Keep as a separate sibling BEP, or align now?

5. **User-defined unboxed `value` structs (for games / tight numeric arrays):**
   - Is v1 fine with uniform `class` (with packed non-union fields) + built-in packed `bytes`/`int[]`/`float[]`, leaving user-defined unboxed `struct`/`value class` (like C# `struct` vs `class`) for later?

6. **Zero-GC runtime migration & cycle collection:**
   - Confirm staged rollout: ship the language semantics on `bex2_runtime`'s existing GC first, then swap to `Drop + Atomic RC + Bacon-Rajan cycle collector (Package & Mutex only)` afterward.
   - Benchmark hot-loop allocation churn and `IMMORTAL` / biased-RC behavior on dynamically-created `ReadOnly<Config>` under high RPS + always-on `btel`.
   - Decide whether to expose `Weak<T>` (or rely solely on the `Package`/`Mutex` cycle collector).

7. **Bridge ergonomics for mutable single-owner handles:**
   - Confirm that host-facing stateful `ClassKind::RUST` types (`Session`, `Collector`, `Client`) stay internally synchronized (pure RC handles), and spec the runtime borrow/moved error if an unsynchronized mutable handle (like `mut (A) -> B`) crosses Python/TS/Go FFI.

---

## Part 5: Prior Art & Reading List for the Team

If you're reviewing this design and want the deeper PL/systems context behind each piece, here's what to look into:

1. **Microsoft Midori / M# (Reference Immutability & Uniqueness)**
   - Colin S. Gordon, Matthew J. Parkinson, Jared Parsons, Aleks Bromfield, Joe Duffy — *"Uniqueness and Reference Immutability for Safe Parallelism"* (OOPSLA 2012).
   - Joe Duffy — *"15 Years of Concurrency"* & the *"Blogging about Midori"* series (`joeduffyblog.com`).
   - **What to look for:** The 4-permission lattice (`mutable`, `readonly`, `isolated`, `immutable`), viewpoint adaptation (`outer ▷ field`), and why Midori needed `<permission P>` / `readable+` — which BAML avoids by collapsing `mutable` + `isolated` into single-ownership and banning returned borrows.

2. **Blood (Reference Repo — Parameter Modes, Ownership, Effects, `linear`)**
   - Local reference docs: [ownership-spec.md](file:///Users/vaibcode/repos/references/blood/docs/features/ownership-spec.md), [ownership.md](file:///Users/vaibcode/repos/references/blood/docs/guide/ownership.md), [effects.md](file:///Users/vaibcode/repos/references/blood/docs/guide/effects.md), [concurrency.md](file:///Users/vaibcode/repos/references/blood/docs/guide/concurrency.md), [traps.md](file:///Users/vaibcode/repos/references/blood/docs/guide/traps.md), [blood-defaults.md](file:///Users/vaibcode/repos/references/blood/docs/blood-defaults.md).
   - Code worth reading: [shared.blood](file:///Users/vaibcode/repos/references/blood/std/sync/shared.blood) (atomic-RC `linear Shared<T>` + `?Discard`), [os.blood](file:///Users/vaibcode/repos/references/blood/std/os.blood#L323-L333) (destructuring `priv` fields to consume `linear`), [silent_catch_tests.blood](file:///Users/vaibcode/repos/references/blood/compiler/lint/silent_catch_tests.blood) (`SilentCatch` / `EmptyCatchSwallow` lints).
   - **What to look for:** `x`/`mut x`/`move x`, `for x in mut/move xs`, `defer`/`errdefer`, capability `needs`/`caps`, and the exact trade-offs of `linear` types + `view T from { u }`.

3. **Hylo (formerly Val — Mutable Value Semantics)**
   - *"Mutable Value Semantics"* (Racordon et al.) — `let` / `inout` / `sink` parameter conventions without Rust lifetimes.

4. **Swift 5.9+ Ownership & Lean 4 / Perceus (Borrow-by-Default RC)**
   - Reinking et al., *"Perceus: Garbage Free Reference Counting with Reuse"* (PLDI 2021).
   - Swift Evolution proposals for `borrowing`, `consuming`, `~Copyable`, and immortal objects.
   - **What to look for:** How borrow-by-default + unique-owner drop eliminates ~90% of atomic RC traffic and closes the throughput gap with tracing GCs.

5. **Go 1.23 Iterators (`iter.Seq` / `range`-over-func)**
   - **What to look for:** Push/internal iteration desugaring (`break` → `return false`), why it inlines cleanly and works cleanly with locks/trees without lifetimes, and `iter.Pull` via coroutines.

6. **Python Trio & Structured Concurrency**
   - Nathaniel J. Smith — *"Notes on structured concurrency, or: Go statement considered harmful"*.
   - **What to look for:** Why `scope` join-barriers make concurrency composable and sound for borrowing outer stack state.

7. **Bacon & Rajan Cycle Collection (If Dropping the GC)**
   - David F. Bacon & V.T. Rajan — *"Concurrent Cycle Collection in Reference Counted Systems"* (ECOOP 2001).
   - **What to look for:** Trial-deletion cycle collection scoped strictly to cycle-capable containers (`Package` globals from `BEP-066` and `Mutex<T>`).

8. **Austral (Linear Types & Capability Security)**
   - Fernando Borretti — *"Introducing Austral"* (`austral-lang.org`).
   - **What to look for:** Cleanest primer on destructuring-based linear types and package-level capability security (useful contrast with BAML's affine choice + `BEP-063`/`BEP-072`).

9. **Related BAML BEPs & Code**
   - [BEP-029](file:///Users/vaibcode/repos/company/all-beps/BEP-029-mutability-semantics/README.md) (mutability), [BEP-034](file:///Users/vaibcode/repos/company/all-beps/BEP-034-concurrency-via-spawn-await/README.md) (spawn/cancellation), [BEP-040](file:///Users/vaibcode/repos/company/all-beps/BEP-040-middleware-blocks/README.md) (`with` modifiers), [BEP-066](file:///Users/vaibcode/repos/company/all-beps/BEP-066-runtime-definitions-evaluation-type-construction-a/README.md) (`reflect.Package.compile`), [BEP-072](file:///Users/vaibcode/repos/company/all-beps/BEP-072-typed-contextual-requirements/README.md) (typed contextual requirements), [BEP-087](file:///Users/vaibcode/repos/company/all-beps/BEP-087-function-hot-swapping/README.md) (hot-swapping).
