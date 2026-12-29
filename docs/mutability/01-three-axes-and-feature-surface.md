# The 3 Axes & BAML Feature Intersection Surface

> Companion notes on [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md).
> Frames the three orthogonal axes underlying the design and maps the full BAML language and stdlib feature surface that intersects with it (see also [`01-soundness-surface-and-counterexamples.md`](./01-soundness-surface-and-counterexamples.md) for minimal counterexamples).

---

## The 3 Axes

1. **Value Mutability *(Whole-program, forever — property of the value/type)***
   - *Can **any** part of the program **ever** mutate the contents of this value?*
   - **Mutable value** (`Order`, `T[]`): Its contents can change over time, so the program enforces single-writer discipline and forbids unbounded aliasing.
   - **Immutable value** (`ReadOnly<Order>`, `string`, `int`, or an `immutable class`): Permanently frozen across the whole program forever, so any task, struct, or cache can freely retain a reference to it indefinitely.
2. **Local Access Permission *(Right here — property of this name/handle)***
   - *Is **this** code allowed to write through* `x`*?*
   - **Read-only:** Cannot reassign `x = ...` or mutate `x.field = ...` through `x`.
   - **Read-write:** Allowed to write through `x` — can reassign `x = ...` (changing *which* value is at that place), and if Axis 1 is Mutable, can mutate `x.field = ...` in place.
   - *(This is the single axis that answers "can I mutate through this name?" — whether* `x` *is owned or borrowed.)*
3. **Scope of Authority *(Cross-scope — unbounded vs. temporarily lent)***
   - *Does **this** code hold independent authority over access to this place/value, or was access only lent temporarily by an enclosing scope that will reclaim control?*
   - **Independent ("Owned"):** No enclosing scope is waiting to reclaim access. This code controls the value's future — it can retain it arbitrarily long, transfer authority elsewhere (`move`/`return`), or (if Mutable) permanently freeze it (`.readonly()`).
   - **Scoped ("Borrowed"):** An enclosing scope (caller, loop, `scope` block) retains ultimate authority and has only lent access for a bounded lexical duration:
     - *Scoped + Read-only:* Multiple parts of the program may read concurrently; **nobody** (including the lender) may write until the scope ends.
     - *Scoped + Read-write:* **Only** this scope may read or write; the lender is suspended until the scope ends.



---

## Language Feature Intersection Surface

Based on the AST ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs)), type system ([facts.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/facts.rs), [ownership.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs)), and stdlib (`baml_builtins2/baml_std/`), here is the full surface of BAML language features that intersect with the design in [00-mutability-and-ownership-design.md](./00-mutability-and-ownership-design.md).

I've flagged concrete soundness traps already visible in the current language/stdlib with **⚠️**.

---

### 1. Type System, Subtyping & Runtime Erasure

1. **`unknown` top type & runtime narrowing (`match`, `if let`, `let ... else`, `is`)**
   - **⚠️ `ReadOnly` stripping via zero-runtime-box:** Because `ReadOnly<T>` has "zero runtime box," widening `ReadOnly<Order>` → `unknown` and then narrowing `let o: Order = u else { ... }` will succeed at runtime and **forge a mutable `Order` from a `ReadOnly<Order>`** unless either (a) `ReadOnly` is tracked in the runtime object/value tag, or (b) `ReadOnly<T>` cannot widen to `unknown` / narrowing from `unknown` always produces `ReadOnly<T>`.
   - Same question for storing owned mutable `Order` into `unknown` or `unknown[]` (e.g., `TaggedString.values`).

2. **Interfaces beyond `Self`** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L2112-L2196))
   - **⚠️ Existential interface downcasting:** Same trap as `unknown` — `ReadOnly<Order>` auto-satisfies read-only interface `I`, so `let x: I = ro_order` erases `ReadOnly`; downcasting `x` back to `Order` via `match`/`if let` would strip `ReadOnly`.
   - **Interface fields & field links (`id as user_id`) + `upcast<I>()`:** Disjoint field borrows like `f(mut x.upcast<I>().id, mut x.user_id)` can alias the same underlying field through a field link! Also: mutating through an interface field (`iface.items.push(...)`), and `ReadOnly<I>` field projection.
   - **Super-interfaces (`requires I1, I2`) & default methods:** `ReadOnly<T>` auto-satisfaction must check transitive `requires` methods too (not just `interface_data.methods` on `I` itself — worth checking [facts.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/facts.rs#L760-L794)).
   - **Associated types & projections (`T.Item`, `(T as I).Item`, `I<Item = U>`):** How `ReadOnly<T>` interacts with associated type bounds/projections (e.g., `ReadOnly<T.Item>` vs `T.Item`, and `Index<Idx>.Output`).
   - **Blanket impls & coherence (`implement<T> I for T`):** Whether user code can write explicit `implements` for `ReadOnly<T>`, and whether blanket impls (like `implement<T> AnyClass for T`) apply to `ReadOnly<T>`.

3. **Unions (`A | B`, `T?`), Variance & Containers**
   - Mutable `T[]`, `map<K, V>`, `set<T>` must be **invariant** in `T`/`K`/`V` (otherwise widening `Dog[]` to `(Dog | Cat)[]` and pushing a `Cat` breaks type safety).
   - For `ReadOnly<map<K, V>>`, `V` is covariant, but `K` appears in lookup inputs (`get(key: K)`) — check whether `ReadOnly<map<K, V>>` is invariant in `K`.
   - Copyability of unions/tuples (`Order | int` is non-copyable; `ReadOnly<Order> | int` is copyable) and narrowing a borrowed vs owned union (`if (x != null)` / `if (x is Order)`).

4. **Erased Generics & Local Runtime Type Bindings (`let type T extends ... = expr`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1355-L1368))
   - Unbounded `T` must be treated as move-only, and `ReadOnly<T>` inside a generic body must be sound when `T` is instantiated with `int`, `Order`, `ReadOnly<Order>`, or `Mutex<X>`.
   - `let type T = expr` binds a runtime `reflect.Type` as a rigid local type variable — interacts with whether `reflect.Type` represents `ReadOnly<T>` and whether runtime bound checks distinguish `ReadOnly<Order>` vs `Order`.

5. **Tuples (`(A, B)`)**
   - Partial moves out of tuple slots (`t.0`, `t.1`), `ReadOnly<(A, B)> == (ReadOnly<A>, ReadOnly<B>)`, and tuple destructuring.

---

### 2. Bindings, Patterns, Expressions & Mutation

6. **Pattern Matching (`match`, `if let`, `while let`, `let ... else`, `is`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1465-L1534))
   - **⚠️ Chained alias patterns (`Pattern::Bind { name, subpat }`):** BAML allows `let x: let y = val` and `let x: Order { items } = val` — this literally binds two names to the same value (or outer + subfield) simultaneously. Instant aliasing on mutable values.
   - **Match/destructure mode:** Does `match (order) { Order { items } => ... }` move, read-borrow, or mut-borrow `order`? What when the scrutinee is a read-borrowed param vs owned local vs `ReadOnly<Order>`?
   - **Match guards (`pat if guard => body`):** Guards run before committing to an arm — if a guard fails and falls through to the next arm, the pattern/guard must not have moved out of the scrutinee.
   - **Array destructuring with rest (`[first, ..rest, last]`):** Currently copies the middle slice into `rest`; on mutable element types `Order[]`, shallow-copying creates aliases unless destructuring consumes (`move`) the array.
   - **Or-patterns (`A { x } | B { x }`):** All alternatives must agree on move/borrow capabilities.

7. **Spreads (`Order { ...base, id: "2" }`, `[a, ...b]`, `{ k: v, ...m }`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L995-L1033))
   - **⚠️ Shallow-copy aliasing:** Spreads currently copy fields/elements shallowly. On a mutable `Order[]`, `map<string, Order>`, or `class` with mutable fields, spreading creates aliases unless it consumes (`move`) the spread operand or requires copyable/`ReadOnly` fields/elements.

8. **Assignments, `mut` Params, Evaluation Order & Short-Circuiting**
   - **Reassigning / moving out of `mut x: T`:** Since `x = other` overwrites the caller's slot (Swift `inout`), temporarily moving out of `mut x` is unsound if an exception/panic can fire before `x` is re-assigned (leaving the caller's slot uninitialized).
   - **Compound / indexed assignment & evaluation order:** `a[f(mut a)] = g(mut a)`, `a[i] = mutate(mut a)`, `a.push(move a)` — evaluation order and two-phase / simultaneous borrow exclusivity.
   - **Short-circuiting (`&&`, `||`, `??`) & Optional chaining (`?.`, `?.[i]`, `?.()`):** Conditional moves on the RHS of `&&`/`||`/`??` (moved on one path, live on the other), and `ReadOnly` projection through `?.` / `?.[i]`.

9. **Loops (`for ... in`, `while`, `while let`, C-style `for`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1383-L1418))
   - Moving an outer local inside a loop body (must reject unless re-initialized on all backedges or diverging).
   - C-style `for (let i = ...; cond; step)` has JS/Go-style per-iteration re-celling (`LoopOrigin::For`) for closures — needs clear semantics if a loop-init variable is non-copyable.
   - **⚠️ Existing pull `baml.iter.Iterable` / `Iterator`:** In [iter.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/iter/iter.baml#L28-L78), `Iterable.iter(self)` takes a read-borrow `self` and returns an escaping `Iterator` (e.g., `ArrayIterator` holding the array). That directly conflicts with single-ownership unless `iter` is `move self` / `ReadOnly<Self>` or replaced by push `ForEach`.

---

### 3. Functions, Closures, Unwinding & Lifetime-Adjacent Control Flow

10. **Function Types, Closures, Captures & Subtyping**
    - **⚠️ Pass-mode & `ReadOnly` variance in function types:** A function `(x: ReadOnly<Order>) -> void` **cannot** be substituted where `(x: Order) -> void` is expected — the `ReadOnly` callee can retain/store `x` forever, whereas the caller only lent a temporary read-borrow of a mutable `Order`! Similarly `(move x: T) -> R` vs `(x: T) -> R` vs `(mut x: T) -> R` are not freely interchangeable.
    - **Borrowed vs escaping closures:** Local binding indirection (`let f = () -> { total += 1 }; for_each(xs, f)` vs `arr.push(f)`), and mutable closure re-entrancy (`cb` mutating `x` while `x` or `cb` itself is also passed/invoked).
    - **Bound methods / tear-offs & `GenericApply` (`foo<int>`):** `reflect.Signature` notes bound methods exist; capturing `self` in a bound method must obey the same borrowed/escaping and `mut`/`ReadOnly` rules as closures.
    - **Default parameter expressions (`param: T = expr`) & named args:** Evaluation order when defaults reference globals or side-effecting calls; argument reordering with named args vs exclusivity checks.

11. **`defer` (BEP-042) & `baml.Cleanup` (BEP-093)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1425-L1433), [core.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/core.baml#L55-L75))
    - **`defer` reads live enclosing variables at block exit (not captured at the `defer` site):**
      - Moving a variable *after* `defer { use(x) }` (or on one branch, or in the block's `return x` / tail expression before `defer` runs!) leaves `defer` reading a moved-from local.
      - Multiple LIFO `defer`s where an inner `defer` moves `x` before an outer `defer` uses `x`.
      - Borrowing `x` inside `defer` while mutating `x` in the block body (needs to be allowed during the block, valid at every exit edge!).
    - **`baml.Cleanup.cleanup(self)`:** Can a finalizer run on `ReadOnly<T>` when its last RC hits 0? Can `cleanup` mutate fields or resurrect `self` (e.g., via `Mutex` or `reflect`)?

12. **Exceptions, Panics & Unwinding (`throw`, `catch`, `catch_all`, `catch_all_panics`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1631-L1686))
    - `throw val` escapes the current frame — cannot throw a borrowed value.
    - **Partial/conditional moves before a throw:** Outer locals remain in scope inside `catch` arms and after `catch`; any move along *any* throwing path inside the protected expression must make that local unusable in/after `catch`.
    - Chained catches (`expr catch (e1) { ... } catch (e2) { ... }`): `e1` ownership when falling through or rethrowing.

---

### 4. Concurrency & Globals (Beyond Basic `scope`/`spawn`)

13. **`Future<T, E>` & `await`** ([future.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/future/future.baml#L26-L126), [ownership.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs#L56))
    - **⚠️ `Future<T, E>` is currently marked copyable!** If `let f: Future<Order, never> = spawn { Order { ... } }` is copyable, awaiting `f` twice (or from two tasks) hands out **two owned mutable aliases to the same `Order`**! Same for a mutable error type `E`. Either `Future<T, E>` is move-only (and `await` consumes `move f`) when `T` or `E` is non-copyable, or `await` yields `ReadOnly<T>`.

14. **`spawn with Modifier`, `baml.spawn.Plan<T, E>`, `Root`, `OsThread`** ([spawn.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/spawn/spawn.baml#L78-L188))
    - **⚠️ Escaping `Plan.body`:** `Plan<T, E>` exposes `body: () -> T throws E` as a public field and passes `Plan` to arbitrary user `Modifier.apply(self, move plan)`! If `spawn` inside a `scope` borrows outer stack locals, a `Modifier` can copy `plan.body` out and stash it past `scope` exit — or `with baml.spawn.Root` detaches the task from the parent's cancellation tree!

15. **Top-Level Globals (`const` / `let` in `$init`) & `test`/`testset` (`$tests`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L2320-L2336))
    - Globals are readable concurrently from any task, so they must hold only copyable / `ReadOnly<T>` / `Mutex<T>` values (or be implicitly frozen after `$init`). Also watch `$init` ordering if one global's initializer references another global.
    - `test` / `testset` lower to closures stored in `$tests` and can be re-run concurrently by runners (`with testing.Quorum(...)`) — their bodies must be immutable `() -> void` closures, not capturing mutable `testset`-level locals.

16. **Existing `baml.sync.atomic(key, fn)`** ([sync.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/sync/sync.baml#L4-L88))
    - Locks arbitrary `reflect.AnyClass` instances by object identity and assumes shared mutable aliases (`Account`). Either superseded by `Mutex<T>` or needs a defined interaction with `ReadOnly<T>` and single-ownership.

---

### 5. BAML-Specific Features (Reflection, Templates, Builtins, FFI, Tracing)

17. **Reflection (`reflect.*`)** ([reflect.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/reflect/reflect.baml), [reflect/class/class.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/reflect/class/class.baml))
    - **⚠️ `reflect.AnyClass.get<T>(self, name)`:** Blanket-implemented for all `T`. Takes `self` by **read-borrow** and returns an owned mutable `T` (e.g., `order.get<Item[]>("items")`) — manufactures an arbitrary mutable alias out of a read-borrow or a `ReadOnly<Order>`!
    - **⚠️ `reflect.AnyClass.get_field` / `list_fields` / `reflect.class.Field`:** Stores `_owner: _owner_handle(self)` inside a returned `Field` struct — leaks an escaping handle to a read-borrowed mutable `self`!
    - **⚠️ `reflect.Package.globals()` / `get_global<T>`:** Documented as returning *"the global itself, shared with every reader: changing its contents is visible everywhere."*
    - **⚠️ `reflect.call_any(f: AnyFunction, args: map<string, unknown>)` & `Package.get_function<F>`:** `AnyFunction` erases parameter pass modes (`x`/`mut x`/`move x`) and closure mutability (`mut (A) -> B`). Calling a `mut` or `move` parameter through `map<string, unknown>` needs runtime enforcement (or restriction to read/copyable/`ReadOnly` args).
    - **⚠️ `reflect.class.Builder`:** Explicitly mutable (`_roots: unknown[]`, `_neighbors: Builder[]`), yet [facts.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/facts.rs#L709-L710) currently marks **every** class in `reflect` as implicitly shared/copyable!

18. **Stdlib Builtins, `uint8array`, Operator Overloading, Inline MIR (`//baml:trust_me_bro`) & `rust class`**
    - **⚠️ `uint8array` (`bytes`) mutability mismatch:** [uint8array.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/uint8array.baml#L1-L14) is **mutable** (`arr[i] = byte`, `arr.sort(mut self)`), yet the design doc and [ownership.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/ownership.rs#L48) treat `Uint8Array` as O(1) copyable! (Also: mutating a `b"abc"` literal if it's immortal.)
    - **⚠️ Inline MIR & stdlib container methods bypassing ownership:** In [containers.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/containers.baml), `Array.filled(len, value: T)` duplicates one mutable `T` into every slot; `Array.at(self, i) -> T?`, `Array.concat`, `Array.slice`, and `Map.get_or_insert(mut self, move k, move default) -> V` return owned `T`/`V` aliases without moving out of the container.
    - **⚠️ `is_implicitly_shared_class` allowlist ([facts.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/facts.rs#L660-L755)):** Marks `fs.File`, `net.TcpStream`, `ws.WebSocket`, `http._ResponseBody`, `reflect.*`, etc. as copyable & `ReadOnly<C> == C`. Any `rust class` in that list whose Rust state isn't internally synchronized (e.g., `Mutex`-guarded) becomes a data race.
    - **Operator overloading (`baml.ops.Index`, `Add`, `Equals`, `Compare`, etc.):** [index.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/ops/index.baml) currently defines `Index.index(self, idx) -> Self.Output` via `.clone()`, which diverges from built-in place indexing (`arr[i].field = 1` and `ReadOnly` projection).
    - **Auto-derived methods (`FunctionOrigin::AutoDerive`, e.g., `to_json`, `clone`) & tag builder thunks (`@Tag(...)`):** Receiver modes (`self`), how `clone` handles `Mutex<T>`/`ReadOnly<T>` fields, and ensuring `@Tag` thunks stay pure/owned.

19. **Backtick Templates, Tagged Templates & LLM/SAP Functions (`BEP-049`, `ai.*`, `sap.*`)** ([ast.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_ast/src/ast.rs#L1212-L1325))
    - **Tagged templates (`` tag`...${expr}...` ``):** Desugars to a closure `tag(body = (...) -> TaggedString { TaggedString { parts, values } })` where `values: unknown[]`. Interpolating a mutable local `${order}` puts it into `unknown[]` inside a closure — does that move, borrow, or require `ReadOnly`/copyable?
    - **Template `${for}` / `${if}` / `${...}` effect blocks:** Effect blocks introduce `let`s visible to subsequent segments and can move/mutate locals across branches.
    - **LLM functions (`client ...; prompt ...`) & `@stream` / SAP:** Prompt params should be read-borrowed; `tools: ...` expressions; SAP partial streaming (`@sap.stream.Done`, `@sap.stream.MustExist`) must emit fresh owned (or `ReadOnly`) snapshots per chunk rather than mutating a previously yielded object.

20. **Host Bridges / FFI (`bex2_boundary`, `bridge_cffi`, `bridge_wasm`, `baml.host.Value`, host closures)** ([host.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/baml/host/host.baml))
    - Host callbacks (`_call_host_value`) invoked from BAML: what pass modes (`mut`/`move`) can they declare, and are they immutable `(A) -> B` (concurrently callable from `spawn`) or `mut (A) -> B`?
    - `baml.host.Value` is marked implicitly shared — host-side mutation while shared across BAML tasks.
    - Mutable BAML handles (e.g., `mut (A) -> B`, unsynchronized `rust class`) crossing into Python/TS/Go where the host can alias them.

21. **Tracing (`btel`, `/// baml:$trace=...`, `trace.Options`), Hot-Swapping (`BEP-087`) & BEP-91 Effects** ([trace.baml](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_builtins2/baml_std/trace/trace.baml), [effects.rs](file:///Users/sam/baml-worktrees/baml/mut-design/baml_language/crates/baml_compiler2_hir_ty/src/effects.rs))
    - Tracing input/output capture on `mut x` (mutated during call) and `move x` (consumed by call); `has_interior_mut` bit for `btel` O(1) retention must account for `Mutex`, `Channel`, `Atomic`, and any interior-mutable `rust class` reachable through interfaces or `unknown`.
    - `BEP-087` hot-swap compatibility must check pass modes and closure mutability.
    - `BEP-91` effects analysis currently models value-effect aliasing (`let ys = xs`); single-ownership simplifies it, while `mut` params and `ReadOnly` containers need consistent value-effect propagation.

---

If you want to work through these in priority order for soundness, the **biggest immediate soundness holes** (ways to create mutable aliases or mutate `ReadOnly` data in safe BAML) are:
1. **`ReadOnly` erasure through `unknown` and interfaces + runtime narrowing** (#1, #2)
2. **`reflect.AnyClass.get<T>`, `Field._owner`, `Package.globals()`, and `reflect.call_any`** (#17)
3. **Copyable `Future<T, E>` (double `await`) & `spawn` `Modifier` leaking `Plan.body` / `Root`** (#13, #14)
4. **Mutable `uint8array` marked copyable & `Array.filled` / `Array.at` / `Map.get_or_insert` / `is_implicitly_shared_class` (`reflect.class.Builder`, etc.)** (#18)
5. **Function-type subtyping with `ReadOnly` vs read-borrow params** (#10)
6. **Chained alias patterns (`let x: let y`), spreads, `defer` reading moved locals, and unwinding during `mut` param moves** (#6, #7, #8, #11, #12)