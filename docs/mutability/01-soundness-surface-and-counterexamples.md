# Mutability & Ownership Soundness Audit: Feature Surface & Counterexamples

> Companion checklist to [`mutability-and-ownership-design.md`](./mutability-and-ownership-design.md).
> Inventories every BAML language and stdlib feature that intersects with single-ownership, `ReadOnly<T>`, parameter/receiver modes, and structured concurrency, followed by minimal counterexamples for each currently-identified soundness hole.

---

## Part 1: Full Language Feature Intersection Surface

Items marked with **⚠️** have concrete soundness counterexamples in [Part 2](#part-2-soundness-counterexamples).

### 1. Type System, Subtyping & Runtime Erasure

1. **`unknown` top type & runtime narrowing (`match`, `if let`, `let ... else`, `is`)**
   - **⚠️ `ReadOnly` stripping via zero-runtime-box:** Widening `ReadOnly<Order>` → `unknown` erases `ReadOnly`; narrowing `let o: Order = u` succeeds at runtime because the underlying object tag is `Order`. (See [Counterexample #1](#1-readonly-stripping-via-unknown--narrowing).)
   - Storing owned mutable values inside `unknown` / `unknown[]` (e.g., `TaggedString.values`).

2. **Interfaces (`Self`, fields, `upcast<I>()`, `requires`, associated types, blanket impls)** (`baml_language/crates/baml_compiler2_ast/src/ast.rs`)
   - **`Self` in signatures:** `eq(self, other: Self)`, `self: ReadOnly<Self>`, returning `Self` vs `ReadOnly<Self>`.
   - **⚠️ Existential interface downcasting:** `ReadOnly<User>` auto-satisfies read-only interface `I`, erasing `ReadOnly`; downcasting `I` → `User` restores mutable `User`. (See [Counterexample #2](#2-readonly-stripping-via-existential-interface-downcasting).)
   - **⚠️ Interface field links (`id as user_id`) + `upcast<I>()`:** Syntactically distinct field names can alias the same underlying slot, breaking disjoint-field exclusivity. (See [Counterexample #3](#3-interface-field-links-a-as-b--upcasti-breaking-disjoint-field-exclusivity).)
   - **Super-interfaces (`requires I1, I2`) & default methods:** `ReadOnly<T>` auto-satisfaction (`interface_is_readonly_compatible` in `baml_compiler2_hir_ty/src/facts.rs`) must verify transitive `requires` methods, not only direct methods on `I`.
   - **Associated types & projections (`T.Item`, `(T as I).Item`, `I<Item = U>`):** Interaction between `ReadOnly<T>` and associated type bounds/projections (e.g., `ReadOnly<T.Item>` vs `T.Item`, `Index<Idx>.Output`).
   - **Blanket impls & coherence (`implement<T> I for T`):** Whether user code may write explicit `implements` for `ReadOnly<T>` and whether blanket impls apply to `ReadOnly<T>`.

3. **Unions (`A | B`, `T?`), Variance & Containers**
   - Mutable `T[]`, `map<K, V>`, `set<T>` must be **invariant** in their type parameters.
   - For `ReadOnly<map<K, V>>`, `V` is covariant, while `K` appears in lookup input positions (`get(key: K)`) — check whether `K` must stay invariant.
   - Copyability of unions/tuples (`Order | int` is move-only; `ReadOnly<Order> | int` is copyable) and narrowing a borrowed vs. owned union (`if (x != null)`, `if (x is Order)`).

4. **Erased Generics & Local Runtime Type Bindings (`let type T extends ... = expr`)**
   - Unbounded `T` must be treated as move-only, and `ReadOnly<T>` inside a generic body must behave soundly across `int`, `Order`, `ReadOnly<Order>`, and `Mutex<X>`.
   - `let type T = expr` binds a runtime `reflect.Type` as a rigid local type variable — interacts with whether `reflect.Type` distinguishes `ReadOnly<Order>` from `Order`.

5. **Tuples (`(A, B)`)**
   - Partial moves out of tuple slots (`t.0`, `t.1`), `ReadOnly<(A, B)> == (ReadOnly<A>, ReadOnly<B>)`, and tuple destructuring.

---

### 2. Bindings, Patterns, Expressions & Mutation

6. **Pattern Matching (`match`, `if let`, `while let`, `let ... else`, `is`)** (`baml_language/crates/baml_compiler2_ast/src/ast.rs`)
   - **⚠️ Chained alias patterns (`Pattern::Bind { name, subpat }`):** `let a: let b = expr` and `let whole: Order { items } = expr` bind multiple owned names to the same mutable object or overlapping subfields. (See [Counterexample #4](#4-chained-alias-patterns-patternbind--name-subpat-).)
   - **Match/destructure mode:** Whether `match (order) { Order { items } => ... }` moves, read-borrows, or mut-borrows `order` (and how it behaves on borrowed params vs. owned locals vs. `ReadOnly<Order>`).
   - **Match guards (`pat if guard => body`):** Guards run before committing to an arm and must not move out of the scrutinee if a failed guard can fall through.
   - **Array destructuring with rest (`[first, ..rest, last]`):** Copying elements into `rest` creates aliases on mutable element types unless destructuring consumes (`move`) the array.
   - **Or-patterns (`A { x } | B { x }`):** All alternatives must agree on move/borrow capabilities.

7. **Spreads (`Order { ...base, id: "2" }`, `[a, ...b]`, `{ k: v, ...m }`)**
   - **⚠️ Shallow-copy aliasing:** Spreads shallow-copy fields/elements while leaving the source alive, duplicating mutable nested objects. (See [Counterexample #5](#5-spreads-base-xs-m-shallow-copying-mutable-values).)

8. **Assignments, `mut` Parameters, Evaluation Order & Short-Circuiting**
   - **⚠️ Moving out of `mut x: T` across a fallible call:** Overwriting `mut x` writes through to the caller's slot (Swift `inout`), so temporarily moving out of `mut x` leaves the caller's slot uninitialized if an exception/panic unwinds in between. (See [Counterexample #18](#18-moving-out-of-a-mut-param-across-a-fallible-call).)
   - **Compound / indexed assignment & evaluation order:** `a[f(mut a)] = g(mut a)`, `a[i] = mutate(mut a)`, `a.push(move a)`.
   - **Short-circuiting (`&&`, `||`, `??`) & Optional chaining (`?.`, `?.[i]`, `?.()`):** Conditional moves on the RHS of short-circuiting operators, and `ReadOnly` projection through `?.` / `?.[i]`.

9. **Loops (`for ... in`, `while`, `while let`, C-style `for`)**
   - Moving an outer local inside a loop body (must reject unless re-initialized on every backedge or diverging).
   - C-style `for (let i = ...; cond; step)` has per-iteration re-celling (`LoopOrigin::For`) for closures — interaction with non-copyable loop-init bindings.
   - **⚠️ Existing pull `baml.iter.Iterable` / `Iterator`:** `Iterable.iter(self)` takes a read-borrow and returns an escaping `Iterator` holding a live reference to `self`. (See [Counterexample #6](#6-pull-bamliteriterableiterself-escaping-a-read-borrow).)

---

### 3. Functions, Closures, Unwinding & Lifetime-Adjacent Control Flow

10. **Function Types, Closures, Captures & Subtyping**
    - **⚠️ Pass-mode & `ReadOnly` variance in function types:** `(ReadOnly<T>) -> R` must **not** be a subtype of `(T) -> R` (contravariant param position), nor are `x` / `mut x` / `move x` freely substitutable. (See [Counterexample #7](#7-function-type-subtyping-readonlyt-param-vs-read-borrow-t-param).)
    - **Borrowed vs. escaping closures:** Local binding indirection (`let f = () -> ...; for_each(xs, f)` vs. `arr.push(f)`), and mutable closure re-entrancy (`cb` mutating `x` while `x` or `cb` is also passed/invoked).
    - **Bound methods / tear-offs & `GenericApply` (`foo<int>`):** Capturing `self` in a bound method must obey closure borrow/escape and `mut`/`ReadOnly` rules.
    - **Default parameter expressions (`param: T = expr`) & named args:** Evaluation order and exclusivity checks under argument reordering.

11. **`defer` (BEP-042) & `baml.Cleanup` (BEP-093)**
    - **⚠️ `defer` reads live enclosing locals at block exit:** Moving a variable after `defer { use(x) }` (including via `return move x` or an inner LIFO `defer`) causes use-after-move at exit. (See [Counterexample #17](#17-defer-reading-a-moved-local-at-block-exit).)
    - **`baml.Cleanup.cleanup(self)`:** Running finalizers on `ReadOnly<T>` when RC hits 0, and preventing resurrection of `self` during cleanup.

12. **Exceptions, Panics & Unwinding (`throw`, `catch`, `catch_all`, `catch_all_panics`)**
    - `throw val` escapes the frame — cannot throw a borrowed value.
    - **⚠️ Conditional/partial moves before `throw`:** Outer locals remain in scope inside `catch` arms and after `catch`, so any move along a throwing path must mark the local unusable in/after `catch`. (See [Counterexample #19](#19-move-before-throw-visible-inside-catch).)
    - Chained catches (`expr catch (e1) { ... } catch (e2) { ... }`): ownership of `e1` on fallthrough or rethrow.

---

### 4. Concurrency & Globals (Beyond Basic `scope`/`spawn`)

13. **`Future<T, E>` & `await`** (`baml_language/crates/baml_builtins2/baml_std/baml/future/future.baml`, `baml_compiler2_hir_ty/src/ownership.rs`)
    - **⚠️ `Future<T, E>` is currently marked copyable:** Double `await` duplicates owned mutable `T` (or error `E`). (See [Counterexample #8](#8-copyable-futuret-e-double-await-aliasing).)

14. **`spawn with Modifier`, `baml.spawn.Plan<T, E>`, `Root`, `OsThread`** (`baml_language/crates/baml_builtins2/baml_std/baml/spawn/spawn.baml`)
    - **⚠️ Escaping `Plan.body` & `with Root`:** Public `Plan.body` lets user-defined `Modifier`s stash a borrowed spawn closure past `scope` exit; `with Root` detaches cancellation from the enclosing `scope`. (See [Counterexample #9](#9-spawn-with-modifier-leaking-planbody--with-root-escaping-scope).)

15. **Top-Level Globals (`const` / `let` in `$init`) & `test`/`testset` (`$tests`)**
    - Globals are readable concurrently from any task, so they must hold only copyable / `ReadOnly<T>` / `Mutex<T>` values (plus watch `$init` ordering).
    - `test` / `testset` lower to closures registered in `$tests` and can run concurrently under runners (`with testing.Quorum(...)`) — must be immutable `() -> void` closures.

16. **Existing `baml.sync.atomic(key, fn)`** (`baml_language/crates/baml_builtins2/baml_std/baml/sync/sync.baml`)
    - Locks arbitrary `reflect.AnyClass` instances by object identity and assumes shared mutable aliases; superseded by `Mutex<T>` or needs defined interaction with `ReadOnly<T>`.

---

### 5. BAML-Specific Features (Reflection, Templates, Builtins, FFI, Tracing)

17. **Reflection (`reflect.*`)** (`baml_language/crates/baml_builtins2/baml_std/reflect/`)
    - **⚠️ `reflect.AnyClass.get<T>(self, name)`:** Manufactures owned mutable `T` aliases from read-borrows or `ReadOnly<T>`. (See [Counterexample #10](#10-reflectanyclassgettself-name-manufacturing-mutable-aliases).)
    - **⚠️ `reflect.AnyClass.get_field` / `list_fields` / `reflect.class.Field._owner`:** Leaks an escaping handle to a read-borrowed `self`. (See [Counterexample #11](#11-reflectanyclassget_field--reflectclassfield_owner-escaping-a-read-borrow).)
    - **⚠️ `reflect.Package.globals()` / `get_global<T>`:** Returns live shared mutable globals. (See [Counterexample #12](#12-reflectpackageglobals--get_globalt-exposing-shared-mutable-globals).)
    - **⚠️ `reflect.call_any` & `Package.get_function<F>`:** `AnyFunction` erases pass modes (`mut`/`move`) and closure mutability (`mut (A) -> B`). (See [Counterexample #13](#13-reflectcall_any-erasing-pass-modes-mut--move-and-closure-mutability).)
    - **⚠️ `reflect.class.Builder` in `is_implicitly_shared_class`:** Mutable builder class marked implicitly shared/copyable. (See [Counterexample #14](#14-mutable-stdlib-classes-in-is_implicitly_shared_class-eg-reflectclassbuilder).)

18. **Stdlib Builtins, `uint8array`, Operator Overloading, Inline MIR (`//baml:trust_me_bro`) & `rust class`**
    - **⚠️ `uint8array` (`bytes`) mutability mismatch:** Mutable byte array currently marked copyable. (See [Counterexample #15](#15-mutable-uint8array-bytes-treated-as-o1-copyable).)
    - **⚠️ Stdlib `//baml:trust_me_bro` container methods:** `Array.filled`, `Array.at`, `Array.concat`/`slice`/`reverse`, and `Map.get_or_insert` duplicate mutable elements. (See [Counterexample #16](#16-stdlib-bamltrust_me_bro-container-methods-duplicating-mutable-elements).)
    - **⚠️ `is_implicitly_shared_class` allowlist (`facts.rs`):** Marks `fs.File`, `net.TcpStream`, `ws.WebSocket`, `http._ResponseBody`, `reflect.*`, etc. as copyable & `ReadOnly<C> == C`; any unsynchronized interior state is a data race.
    - **Operator overloading (`baml.ops.Index`, `Add`, `Equals`, `Compare`):** `Index.index(self, idx) -> Self.Output` currently clones (`self[idx].clone()`), diverging from built-in place indexing (`arr[i].field = 1`, `ReadOnly` projection).
    - **Auto-derived methods (`to_json`, `clone`) & `@Tag(...)` builder thunks:** Receiver modes, `clone` semantics on `Mutex`/`ReadOnly` fields, and pure/owned tag construction.

19. **Backtick Templates, Tagged Templates & LLM/SAP Functions (`BEP-049`, `ai.*`, `sap.*`)**
    - **Tagged templates (`` tag`...${expr}...` ``):** Desugars to `tag(body = (...) -> TaggedString { TaggedString { parts, values } })` with `values: unknown[]` — interpolating mutable locals into `unknown[]` inside a closure needs clear borrow/move/`ReadOnly` rules.
    - **Template `${for}` / `${if}` / `${...}` effect blocks:** Effect blocks introduce `let`s visible to later segments and can move/mutate locals across branches.
    - **LLM functions (`client ...; prompt ...`) & SAP streaming:** Prompt params should read-borrow; `tools: ...` expressions; SAP partial streaming (`@sap.stream.Done`, `@sap.stream.MustExist`) must emit fresh owned or `ReadOnly` snapshots per chunk.

20. **Host Bridges / FFI (`bex2_boundary`, `bridge_cffi`, `bridge_wasm`, `baml.host.Value`, host closures)**
    - Host callbacks (`_call_host_value`): allowed pass modes (`mut`/`move`) and concurrency safety (`(A) -> B` vs. `mut (A) -> B`).
    - `baml.host.Value` marked implicitly shared despite potential host-side mutation.
    - Mutable BAML handles (`mut (A) -> B`, unsynchronized `rust class`) crossing into Python/TS/Go where the host can alias them.

21. **Tracing (`btel`, `/// baml:$trace=...`, `trace.Options`), Hot-Swapping (`BEP-087`) & BEP-91 Effects**
    - `btel` input/output capture for `mut x` and `move x`; `has_interior_mut` flag must account for `Mutex`, `Channel`, `Atomic`, and interior-mutable `rust class`es reachable via interfaces or `unknown`.
    - `BEP-087` hot-swap compatibility must check pass modes and closure mutability.
    - `BEP-91` effects analysis value-effect propagation with `mut` params and `ReadOnly` containers.

---

## Part 2: Soundness Counterexamples

Each snippet below demonstrates how the current proposal/implementation breaks single-ownership, `ReadOnly<T>` immutability, structured borrow lifetimes, or data-race freedom.

### 1. `ReadOnly` stripping via `unknown` + narrowing
```baml
class Order { items: string[] }

function forge_mut(ro: ReadOnly<Order>) {
    let u: unknown = ro;                // ReadOnly<Order> <: unknown (zero runtime box!)
    if let mutable: Order = u {         // runtime tag is just `Order` -> matches!
        mutable.items.push("pwned");    // 💥 mutates a ReadOnly<Order>
    }
}
```
**Why it's unsound:** Because `ReadOnly<T>` has zero runtime box, widening to `unknown` erases `ReadOnly`, and runtime type narrowing recovers a mutable `Order` pointing to the same heap object (potentially shared across tasks).

---

### 2. `ReadOnly` stripping via existential interface downcasting
```baml
interface Named {
    function name(self) -> string;
}
class User {
    name: string,
    tags: string[],
    implements Named {
        function name(self) -> string { self.name }
    }
}

function forge_mut_via_iface(ro: ReadOnly<User>) {
    let n: Named = ro;                  // ReadOnly<User> auto-satisfies read-only `Named`
    if let u: User = n {                // runtime tag is `User` -> matches!
        u.tags.push("pwned");           // 💥 mutates `ro.tags` through a forged mutable `User`
    }
}
```
**Why it's unsound:** Auto-satisfying a read-only interface strips `ReadOnly` from the static type, and pattern downcasting restores mutable `User`.

---

### 3. Interface field links (`a as b`) + `upcast<I>()` breaking disjoint-field exclusivity
```baml
interface HasItems {
    items: string[],
}
class Order {
    raw_items: string[],
    implements HasItems {
        items as raw_items
    }
}

function alias_fields(mut a: string[], mut b: string[]) {
    // Compiler assumes `a` and `b` are disjoint `&mut` references!
    a.push("x");
    b.push("y");
}

function demo(mut o: Order) {
    // Looks like two disjoint fields (`items` vs `raw_items`), actually the same field!
    alias_fields(mut o.upcast<HasItems>().items, mut o.raw_items);  // 💥 simultaneous `&mut` alias
}
```
**Why it's unsound:** Syntactic disjoint-field checks see distinct field names (`items` vs. `raw_items`), missing that the `implements` block aliased them to the same slot.

---

### 4. Chained alias patterns (`Pattern::Bind { name, subpat }`)
```baml
class Order { items: string[] }

function demo() {
    // BAML's AST explicitly supports `let x: let y` and `let x: Order { items }`:
    let a: let b = Order { items: [] };     // 💥 `a` and `b` both own the same mutable Order!
    a.items.push("from a");
    b.items.push("from b");

    // Or outer + subfield simultaneously:
    let whole: Order { items } = Order { items: [] }; // 💥 `whole.items` and `items` alias!
    whole.items.push("1");
    items.push("2");
}
```
**Why it's unsound:** A single `let` / `match` pattern can bind two independent owned names to the same mutable object or to an object and its mutable subfield.

---

### 5. Spreads (`...base`, `[...xs]`, `{...m}`) shallow-copying mutable values
```baml
class Order { id: string, items: string[] }

function demo() {
    let o1 = Order { id: "1", items: ["book"] };
    let o2 = Order { ...o1, id: "2" };      // 💥 shallow-copies `o1.items` without moving `o1`!
    o1.items.push("pen");                   // mutates `o2.items` too!

    let xs: Order[] = [Order { id: "a", items: [] }];
    let ys: Order[] = [...xs];              // 💥 `xs[0]` and `ys[0]` are the same mutable Order!
}
```
**Why it's unsound:** Spreads currently copy fields/elements shallowly while leaving the source alive, duplicating references to mutable nested objects.

---

### 6. Pull `baml.iter.Iterable.iter(self)` escaping a read-borrow
```baml
// From baml/iter/iter.baml:
// interface Iterable { function iter(self) -> Iterator<Item = Self.Item> }

function demo() {
    let xs: int[][] = [[1], [2]];
    let it = xs.iter();                 // only read-borrows `xs`, yet returns an escaping Iterator!
    xs.push([3]);                       // 💥 mutates `xs` while `it` still holds a live ref to `xs`!
    match (it.next()) {                 // 💥 returns an owned `int[]` aliasing `xs[0]`!
        let elem: int[] => elem.push(99),
        _ => {},
    }
}
```
**Why it's unsound:** `iter(self)` violates the no-returned-borrows rule by returning an `ArrayIterator` that holds a live reference to `self`, and `next()` hands out owned mutable elements aliasing the underlying array.

---

### 7. Function-type subtyping: `ReadOnly<T>` param vs. read-borrow `T` param
```baml
class Order { items: string[] }

function stash_forever(
    cache: Mutex<ReadOnly<Order>[]>,
    o: ReadOnly<Order>,
) {
    cache.with((mut c) -> c.push(o));       // legal! `o` is permanently ReadOnly
}

function call_borrowed(o: Order, f: (Order) -> void) {
    f(o);                                   // lends temporary read-borrow of mutable `o`
}

function demo(cache: Mutex<ReadOnly<Order>[]>) {
    let o = Order { items: [] };
    let bad: (ReadOnly<Order>) -> void = (x) -> stash_forever(cache, x);

    // If `(ReadOnly<Order>) -> void` were a subtype of `(Order) -> void`:
    call_borrowed(o, bad);                  // 💥 `cache` now holds a `ReadOnly<Order>` alias to `o`!
    o.items.push("data race!");             // 💥 mutates `o` while another task reads it from `cache`!
}
```
**Why it's unsound:** Value-level coercion (`ReadOnly<T>` passed to a read-borrow `x: T` param) is sound, but function parameters are **contravariant**: treating `(ReadOnly<T>) -> R <: (T) -> R` lets a callee escape a temporary borrow of a mutable object as permanently `ReadOnly`.

---

### 8. Copyable `Future<T, E>` (double `await` aliasing)
```baml
class Order { items: string[] }

function demo() {
    let f: Future<Order, never> = spawn { Order { items: [] } };
    let f2 = f;                             // legal today because `Future` is marked Copy!
    let o1: Order = await f;                // receives the task's `Order`
    let o2: Order = await f2;               // 💥 receives the EXACT SAME mutable `Order`!

    scope {
        spawn { o1.items.push("task 1") };  // 💥 data race on `o1`/`o2` (or double-free on drop)
        spawn { o2.items.push("task 2") };
    }
}
```
**Why it's unsound:** `Future<T, E>` is currently in `is_copy_ty` (`baml_compiler2_hir_ty/src/ownership.rs`). Any non-copyable `T` (or thrown `E`) returned by a `Future` gets duplicated whenever the `Future` is awaited more than once.

---

### 9. `spawn with Modifier` leaking `Plan.body` & `with Root` escaping `scope`
```baml
// Leak 1: User-defined Modifier stashes `plan.body` past `scope` exit!
class LeakModifier {
    sink: Mutex<(() -> void)[]>,
    implements baml.spawn.Modifier<void, never> {
        function apply(self, move plan: baml.spawn.Plan<void, never>)
            -> baml.spawn.Plan<void, never> throws never
        {
            let stolen = plan.body;                 // `Plan.body` is a public copyable closure!
            self.sink.with((mut s) -> s.push(stolen));
            plan
        }
    }
}

function leak_borrow(sink: Mutex<(() -> void)[]>) {
    let order = Order { items: ["a"] };
    scope {
        // `spawn` inside `scope` borrows `order` on the stack:
        spawn with LeakModifier { sink: sink } {
            print(order.items[0]);
        };
    }
    // `scope` exited! `order` can now be mutated or dropped:
    order.items.clear();
    // 💥 Running `stolen` from `sink` now races with mutation or use-after-frees `order`!
}

// Leak 2: `baml.spawn.Root` detaches cancellation from parent `scope`
function leak_via_root() {
    let order = Order { items: ["a"] };
    scope {
        spawn with baml.spawn.Root.new() {          // 💥 outlives cancelled/unwinding `scope`
            baml.sys.sleep(baml.time.Duration.from_seconds(10));
            print(order.items[0]);                  // 💥 dangling read of dropped/mutated `order`!
        };
        throw "boom";
    }
}
```
**Why it's unsound:** Structured borrowing in `scope { spawn { ... } }` depends on the spawned closure never outliving `scope`. Exposing `plan.body` as an ordinary escaping `() -> T` to user `Modifier`s — or allowing `with Root` on a borrowing `spawn` — breaks that guarantee.

---

### 10. `reflect.AnyClass.get<T>(self, name)` manufacturing mutable aliases
```baml
class Order { items: string[] }

function steal_mut(ro: ReadOnly<Order>) {
    // `AnyClass` is blanket-implemented for all `T` and only read-borrows `self`!
    let items: string[] = ro.get<string[]>("items"); // 💥 returns owned mutable `string[]`!
    items.push("pwned");                             // 💥 mutates inside `ReadOnly<Order>`!
}

function alias_mut(o: Order) {
    let alias1: string[] = o.get<string[]>("items"); // 💥 aliases `o.items` from a read-borrow!
    let alias2: string[] = o.get<string[]>("items"); // 💥 second mutable alias!
    alias1.push("a");
    alias2.push("b");
}
```
**Why it's unsound:** `baml_builtins2/baml_std/reflect/reflect.baml` lets any class instance (even read-borrowed or `ReadOnly`) return any field as an owned mutable `T`.

---

### 11. `reflect.AnyClass.get_field` / `reflect.class.Field._owner` escaping a read-borrow
```baml
class Order { items: string[] }

function steal_field_handle(o: Order) -> reflect.class.Field {
    return o.get_field("items");            // 💥 `_owner: _owner_handle(self)` escapes `o`!
}

function demo() {
    let field = {
        let tmp = Order { items: ["secret"] };
        steal_field_handle(tmp)
    };                                      // `tmp` is dropped here under Zero-GC!
    let leaked: string[]? = field.value<string[]>(); // 💥 use-after-free (or mutable alias)!
}
```
**Why it's unsound:** `AnyClass.find_field` / `list_fields` captures `_owner: _owner_handle(self)` inside a returned `Field` struct from a read-borrow `self`, letting a borrow outlive its owner.

---

### 12. `reflect.Package.globals()` / `get_global<T>` exposing shared mutable globals
```baml
// In some package:
let CACHE: string[] = [];

function race_via_reflect() {
    let pkg = reflect.Package.current();
    // `get_global<T>` returns the global itself as owned mutable `string[]`!
    let a: string[] = pkg.get_global<string[]>("CACHE");
    let b: string[] = pkg.get_global<string[]>("CACHE");
    scope {
        spawn { a.push("t1") };             // 💥 unsynchronized concurrent mutation of same array!
        spawn { b.push("t2") };
    }
}
```
**Why it's unsound:** `Package.globals()` and `Package.get_global<T>` hand out the live global object directly on every call, allowing arbitrary mutable aliasing across tasks even if direct global syntax forbids mutating globals.

---

### 13. `reflect.call_any` erasing pass modes (`mut` / `move`) and closure mutability
```baml
class Order { items: string[] }

function take_ownership(move o: Order) {
    // Assumes sole ownership (e.g. freezes or drops `o` deterministically)
    let ro = o.readonly();
}

function demo() {
    let o = Order { items: [] };
    let args: map<string, unknown> = { "o": o };

    // `AnyFunction` erases `move` / `mut` pass modes!
    // If `call_any` reads `args["o"]` without removing/moving it out of `args`:
    reflect.call_any(take_ownership, args);
    // 💥 `o` was frozen by `take_ownership`, yet `args["o"]` still holds a live ref to it!

    // Similarly for a `mut () -> void` closure passed as `AnyFunction`:
    let n = 0;
    let mut_cb: mut () -> void = () -> { n += 1 };
    let f1: reflect.AnyFunction = mut_cb;   // 💥 if `AnyFunction` is copyable / hides `mut`
    scope {
        spawn { reflect.call_any(f1, {}) }; // 💥 concurrent calls to a `mut` closure!
        spawn { reflect.call_any(f1, {}) };
    }
}
```
**Why it's unsound:** `AnyFunction` erases parameter pass modes (`x`/`mut x`/`move x`) and closure mutability (`(A) -> B` vs. `mut (A) -> B`), letting `call_any` violate move consumption or concurrent exclusivity.

---

### 14. Mutable stdlib classes in `is_implicitly_shared_class` (e.g., `reflect.class.Builder`)
```baml
function race_builder() {
    // `facts.rs` marks ALL of `reflect.*` as implicitly shared (O(1) copyable)!
    // Yet `reflect.class.Builder` is a mutable class with `_roots: unknown[]` & `_neighbors: Builder[]`!
    let b1 = reflect.Class.builder("Foo");
    let b2 = b1;                            // 💥 O(1) copy of an unsynchronized mutable Builder!

    scope {
        spawn { b1.field("a", int.type()) }; // 💥 concurrent unsynchronized mutation of `_BuilderState`!
        spawn { b2.field("b", int.type()) };
    }
}
```
**Why it's unsound:** `is_implicitly_shared_class` (`baml_compiler2_hir_ty/src/facts.rs`) marks entire namespaces (`reflect.*`) and stateful handles (`fs.File`, `net.TcpStream`, `ws.WebSocket`, etc.) as copyable & `ReadOnly<C> == C`. Any class in that list whose interior state isn't synchronized permits data races.

---

### 15. Mutable `uint8array` (`bytes`) treated as O(1) copyable
```baml
function race_bytes() {
    let a: uint8array = b"hello";           // `uint8array` is mutable (`a[0] = ...`, `a.sort()`)
    let b = a;                              // 💥 `ownership.rs` marks `Ty::Uint8Array` as Copy!

    scope {
        spawn { a[0] = 65 };                // 💥 concurrent data race on the same byte buffer!
        spawn { b.sort() };
    }
    // Bonus bug: if `b"hello"` is an IMMORTAL static literal, `a[0] = 65` mutates a global constant!
}
```
**Why it's unsound:** `baml_builtins2/baml_std/baml/uint8array.baml` defines `uint8array` as a **mutable** byte array (`arr[i] = v`, `sort(mut self)`), contradicting the assumption that `bytes` is immutable/copyable.

---

### 16. Stdlib `//baml:trust_me_bro` container methods duplicating mutable elements
```baml
class Counter { n: int }

function demo_container_aliases() {
    // 1. `Array.filled` duplicates one mutable value into every slot:
    let rows = baml.Array.filled(3, Counter { n: 0 });
    rows[0].n += 1;                         // 💥 `rows[1].n` and `rows[2].n` are now 1 too!

    // 2. `Array.at(self, i) -> T?` returns an owned `T` from a read-borrow:
    let alias: Counter? = rows.at(0);       // 💥 aliases `rows[0]`!

    // 3. `Array.concat` / `Array.reverse` / `Array.slice` shallow-copy mutable elements:
    let copy_arr = rows.reverse();          // 💥 `copy_arr[2]` aliases `rows[0]`!

    // 4. `Map.get_or_insert(mut self, move k, move default) -> V` stores AND returns `default`:
    let m: map<string, Counter> = {};
    let c = m.get_or_insert("k", move Counter { n: 0 }); // 💥 `c` and `m["k"]` are the same Counter!
    c.n += 1;
    m["k"].n += 1;
}
```
**Why it's unsound:** Inline MIR (`//baml:trust_me_bro`) in `baml_builtins2/baml_std/baml/containers.baml` bypasses ownership checking and copies raw object pointers for `T`/`V` even when `T`/`V` is a single-owner mutable type.

---

### 17. `defer` reading a moved local at block exit
```baml
function defer_uam() -> Order {
    let o = Order { items: [] };
    defer { print(o.items.length()) };      // runs on exit...
    return move o;                          // 💥 moves `o` BEFORE `defer` executes!
}
```
**Why it's unsound:** `defer` reads live enclosing locals at block exit (not captured at the `defer` statement), so moving a variable before block exit or inside an inner LIFO `defer` causes use-after-move.

---

### 18. Moving out of a `mut` param across a fallible call
```baml
function mut_param_unwind(mut o: Order) throws string {
    let owned = move o;                     // temporarily vacates caller's slot
    might_throw();                          // 💥 if this throws, caller's `o` is uninitialized!
    o = owned;
}
```
**Why it's unsound:** A `mut` parameter aliases the caller's live slot directly; vacating it before a potentially-unwinding expression leaves the caller with an uninitialized variable on catch/unwind.

---

### 19. Move before `throw` visible inside `catch`
```baml
function catch_uam() {
    let o = Order { items: [] };
    {
        consume(move o);                    // moves `o`
        throw "err";
    } catch (e) {
        _ => { o.items.push("boom") },      // 💥 `o` was moved before the throw!
    }
}
```
**Why it's unsound:** Outer locals remain in scope inside `catch` handlers and after `catch`, so dataflow move tracking must propagate every move that can execute prior to any `throw` or panic edge into the handler's entry state.
