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
