# Blood Case Study: Iteration Without Lifetime Syntax, Exclusive Access & Checker Bug Audit

> Companion note to [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md), [`00-ownership-scenarios-comparison.md`](./00-ownership-scenarios-comparison.md), and [`01-single-ownership-alternatives-and-requirements.md`](./01-single-ownership-alternatives-and-requirements.md).
> Audits [`anomalyco/blood`](https://github.com/anomalyco/blood) (inspected at commit `e327311b0`) to answer three questions: how Blood solves iteration without `'a` lifetime syntax, how it enforces exclusive access to `xs`, and what bugs and complexity costs its checker pays for doing so.

---

## 1. How Blood Solves the Iterator Problem Without Lifetime Syntax

Blood splits iteration into **four distinct mechanisms**. Crucially, **Blood eliminates lifetime *syntax* (`'a`), not lifetimes themselves**: borrowing cursors still rely on a whole-program inferred origin/borrow checker under the hood.

### 1.1 Built-in `for` Loops Use Direct Place Projection (No Iterator Struct)

For contiguous containers (`Vec<T>`, slices `[T]`, arrays `[T; N]`, and `view Vec<T>` / `view [T]`), `for` does **not** construct an iterator struct or call `.iter()` (`std/iter.blood:1-3`, `docs/guide/language.md:29-38`):

```blood
for x in xs { }       // read-borrows each element in place
for x in mut xs { }   // mutates each element in place
for x in move xs { }  // consumes Vec and moves elements out
```

The compiler lowers these directly into indexed place accesses over `xs`, eliminating Rust's `Iter<'a, T>`, `IterMut<'a, T>`, and `IntoIter<T>` for contiguous collections.

### 1.2 Non-Contiguous Collections (`Map`, `Set`, `BTreeMap`) Do Not Implement `std.Iter`

Instead of returning a borrowing iterator struct, maps and trees provide three lifetime-free patterns:

1. **Push / internal iteration via inline callbacks (`for_each` / `for_each_mut`):**
   - `std/map/table.blood:273-294`:
     ```blood
     pub fn std.Map.for_each<K, V>(m: Map<K, V>, f: |K, V| -> () fails E) fails E
     pub fn std.Map.for_each_mut<K, V>(mut m: Map<K, V>, f: |K, mut V| -> () fails E) fails E
     ```
   - `std/btree/iter.blood:29-104`: `BTreeMap.for_each` and `BTreeMap.for_each_range` keep traversal state (`BTreeStack`) on the stack inside the method and call `f(k, v)?` inline. No borrowed cursor escapes the frame.
2. **Borrowed slices into dense parallel buffers:** Because `std.Map` stores keys and values in parallel `buf`s, `m.keys_view() -> [K]`, `m.values_view() -> [V]`, and `m.values_view_mut() -> [V]` (`std/map.blood:315-322`, `std/map/table.blood:298-300`) return slices that `for` can walk directly.
3. **Materialized owned `Vec`s:** `into_entries(move m) -> Vec<(K, V)>` (consumes without `Clone`) and `entries(m) -> Vec<(K, V)>` (explicitly clones).

### 1.3 `std.Iter<T>` Is Strictly for Value-Yielding Pull Cursors (`from {}`)

In `std/iter.blood:16-18`:

```blood
pub trait std.Iter<T> {
    fn next(mut s: Self) -> Option<T> from {};
}
```

The `from {}` ceiling guarantees that **`next` returns an independent value `T`, not a borrow tied to `mut s`**, allowing consecutive `it.next()` calls without the first result keeping `it` mutably locked (`compiler/own/from_elision_tests.blood:301-303`).

- Across the entire Blood stdlib, only **4 types** implement `std.Iter`: `std.Range`, `std.InclusiveRange`, `std.text.Chars`, and `std.text.CharIndices` (`std/iter.blood:31-70`, `std/text/utf8.blood:316-346`).
- Lazy combinator structs (`Map<I, F>`, `Filter<I, P>`) **do not exist** because capturing closures are second-class and cannot live in struct fields; Blood uses `for` loops, comprehensions, or fused inline functions such as `std.iter.filter_map_fold` (`std/iter.blood:10-13`, `76-91`).

### 1.4 The Catch: Borrowing Cursors (`Chars`, `Reader`, `Cursor`, `SoA.Iter`) Still Use Inferred Lifetimes ("Origins")

Types such as `std.text.Chars` (`std/text/utf8.blood:284-297`), `std.bytes.Reader` (`std/bytes/cursor.blood:17-26`), `std.json.Cursor` (`std/json/cursor.blood:59-67`), and `{T}.SoA.Iter` (`std/soa.blood:12-15`) store borrowed fields directly with no `<'a>` parameter:

```blood
pub struct std.text.Chars {
    pub s: view str,
    pub at: u64,
}
```

Blood makes this sound via **interprocedural origin inference** (`docs/features/ownership-spec.md:6-9`, Rules 11, 13, 16):
- Structs may contain `view T` or `[T]` fields without lifetime parameters.
- For every function body, the checker infers an **origin summary** recording which parameter places its return value may point into (with explicit `from { a, b }` ceilings required at trait/service abstraction boundaries).
- When a caller writes `let c = s.chars()`, the checker ties `c`'s origin to `s`, locks `s` against mutation/move while `c` is live (`live_view`), and rejects returning `c` if `s` is a local (`view_escapes`).
- **Trade-off:** Editing a function body can silently change its inferred origin summary and break callers, and Blood still has **no `&mut`-returning pull iterators** (mutable iteration uses `for x in mut xs`, `for_each_mut`, or mutable slices).

---

## 2. How Blood Enforces Exclusive Access to `xs`

Blood's exclusivity enforcement is **100% static compile-time CFG borrow checking** in `compiler/own/` (no runtime borrow flags or refcounts).

### 2.1 Inside `for` Loops

1. **Lowering binds `xs` to a hidden `LoopSource` local (`compiler/check/expr/for.blood:537-583`):**
   - For `for x in mut xs`:
     - `assign_address` verifies `xs` is a writable place (rejecting read-only params and `view` containers with `cannot_mutate_immutable_borrow`).
     - Lowering creates a hidden local `elems` tagged `LocalRole.LoopSource` and binds it to an exclusive borrow of `xs`'s backing storage: `buf_slice_mut(mut xs.items, 0, len)` (for `Vec`), `buf_slice_mut(mut xs, 0, len)` (for arrays), or `mut xs` (for slices).
     - Each iteration binds `x` as a direct place projection `elems[i]` (no copy out/back), keeping an exclusive `Mut` loan alive on `xs`.
   - For `for x in xs`: `LoopSource` holds a shared `View` borrow of `xs` (blocking writes, allowing reads).
   - For `for x in move xs`: `xs` is moved immediately into a hidden `saved` local (with a `defer` releasing remaining unconsumed items on early exit — `for.blood:587-600`).

2. **Two CFG passes enforce exclusivity across the loop:**
   - **`check_loop_sources` (`compiler/own/check/loops.blood:11-89`):** Finds each `LoopSource` local, traces its `Fill` (or `buf_slice_mut`) back to the borrowed `source` place `xs`, and collects every op accessing `LoopSource`. For every reachable op that writes, moves, or mutably lends a path overlapping `xs` (`check_writes_path`, consulting callee `sig.changes` summaries), `check_reaches_any` (`loops.blood:140-164`) checks whether any `LoopSource` access is reachable afterward (later in the iteration or around the backedge). If so, it rejects with **`AliasedLoopSource`**. (Because this is reachability-based, `for x in xs { xs.push(x); break }` is accepted.)
   - **Active `Mut` loan enforcement (`compiler/own/check/authority.blood:1202-1266`):** `buf_slice_mut(mut xs.items, ...)` also mints a `LoanKind.Mut` loan in `before_op_active`. While that loan is live, **reads** of `xs` (such as `xs.len()`) also conflict (`LiveView` / `CallAliases`), not just writes.

### 2.2 General Exclusive Access Outside Loops

Four coordinated mechanisms enforce exclusivity everywhere else in `compiler/own/`:

1. **Place-tree overlap (`OwnPathId` / `own_path_overlaps`):** Every local and projection (`xs`, `g.name`, `g.score`, `rows[i].n`) is interned into a path tree; disjoint sibling fields do not overlap.
2. **Non-lexical loan liveness (`before_op_active` in `compiler/own/check/authority.blood:1202-1266`):** Each `View`/`Mut` borrow gets a loan bit active only until the last use of any holder carrying its origin. Exclusive ops conflict with any active overlapping loan; reads conflict with active overlapping `Mut` loans (`sole = meta.kind == .Mut`), except during two-phase reservation of arg-0 `mut` receiver calls like `v.push(v.len())` (`before_op_reserved`, `authority.blood:1227-1238`).
3. **Pairwise call-site aliasing (`compiler/own/check/calls.blood:425-490`, `origins.blood:1118-1125`):** For every call and closure capture, Blood computes `reads[i]` and `writes[i]` paths — refined by callee interprocedural `sig.reads`/`sig.changes` summaries (`calls.blood:5-31`) — and rejects any write overlapping another argument's read or write (`CallAliases` / `AliasedCallArguments`). Re-entrant mutating closures (`f(mut x, || x)`, `take_two(|| { x = 1 }, || x)`) are checked by `check_call_closure_exclusivity` (`origins.blood:1085-1117`) and `check_same_call` (`authority.blood:1271-1286`).
4. **Origin resolution for copied views/slices (`cur.origins`, `has_opaque`, `has_split_half`):** Because slices and `view T` can live in separate locals (`let s = xs[0..2]`), dataflow tracks origins so `check_resolved_paths_in` and `check_opaque_conflict` resolve `s` back to `xs` before checking overlap (while `has_split_half` tracks `split_at_mut` halves as disjoint).

---

## 3. Complexity Cost, Recent Soundness Bugs & Remaining Gaps

### 3.1 Scale of the Checker

At commit `e327311b0`, `compiler/own/` alone comprises:
- **50,359 LOC** of non-test compiler code
- **76,329 LOC** of ownership tests, including a dedicated tape-driven ownership fuzzer (`compiler/own/own_fuzz_tests.blood`)

### 3.2 Recurring Soundness Bug Classes (From Recent Git History)

1. **Unused `for x in mut xs` binder silently broke exclusivity (`0b39173fe`, `#8342`):** Because exclusivity depended on per-turn accesses to `LoopSource`, `for _ in mut xs { xs.push(...); }` (or unused struct/tuple binders) emitted zero accesses on `LoopSource` and allowed mutating `xs` mid-loop. Fixed by emitting a synthetic erased `Op.SpliceMut` CFG marker on every mutable `for` turn.
2. **Live mutable reborrows losing backing provenance (`95f9110a6`, `#10218`):** Rebinding a handle or lent local across block edges while a mutable reborrow remained active dropped the original backing origin, permitting aliased writes.
3. **Spliced `@inline` callbacks bypassing alias checks (`d0c503afe`, `#9301`; `17c3d8df1`, `#8490`):** Inlining push callbacks (`for_each`, `for_each_mut`, `filter_map_fold`) into the caller CFG created a second alias-checking path (`check_spliced_call`, `calls.blood:380-423`) that missed aliasing through temporary, chained, and rebound view arguments and nested inline captures.
4. **Path/slot folding losing immutability or overlap (`574cf1a2c`, `005bde38f`, `d30c6ae1c`, `c4e1b0530`, `a20283ed1`, `516449278`, `4ebf25a58`):** Folding deep generic/indexed paths onto ancestor `cut_slots` repeatedly dropped read-only flags (letting static slice literals or folded view slots be mutated) or failed to guard sibling open generic `T` fields and multi-element paths.
5. **Trapping / non-exiting paths breaking drains and scoped borrows (`fade08653`, `c6c7a9195`):** Interacting `for x in move xs` (`for_drain`) and scoped `fork` frames with early traps or exitless loops caused premature drops of drained buffers or `ScopeFrame` handles.

### 3.3 Limitations & Rough Edges Still Present at `HEAD` (`e327311b0`)

- **Generic `for x in it` (`I: std.Iter<T>`) is unimplemented:** Both `for_seq` (`compiler/check/expr/for.blood:459`) and `for_mut_seq` (`for.blood:523`) hit `.Param => fail gap(at, .TraitCall)`. Only concrete `Iter` types work in `for` loops.
- **Derived borrowing cursors cannot implement `std.Iter`:** `{T}.SoA.Iter` cannot implement `std.Iter<{T}.SoA.Ref>` yet (`std/soa.blood:33`), forcing manual `while it.next() is Option.Some` loops.
- **No storable capturing closures (Rule 15 unimplemented):** Blocks lazy iterator combinators (`Map`, `Filter`, `Zip`) (`std/iter.blood:10-13`, `docs/features/ownership-spec.md:130-138`).
- **`check_loop_sources` is syntactic-only and skips `Op.Call` sources:** `check_loop_source_place` (`loops.blood:25-26`, `63-89`) only recognizes `Op.Read` and `Op.Intrinsic` fills and checks syntactic `own_path_overlaps`. Both `Op.Call` sources (`for x in m.keys_view()`) and view-aliased sources (`let w: view Vec<_> = v; for x in w { v.push(x) }`) bypass `check_loop_sources` and rely on `authority.blood`'s separate `LiveView` pass.
- **Analysis-budget bail-outs reject valid code as `Unsupported`:** Finite depth/state limits (`MAX_TYPE_DEPTH`, `SG_MUT_DEPTH`, `PartialGap.BranchFieldState`, `Feature.Budget`) cause complex generic/nested/enum bodies to fail closed with internal `Unsupported` gaps (`compiler/own/flow/writes.blood:301`, `compiler/own/live.blood:624`).
- **Fragile modularity by design:** Because `reads`, `changes`, and return `origins` are inferred from callee bodies rather than declared in signatures, refactoring a callee's body can silently break callers (`docs/features/ownership-spec.md:7-9`).

---

## 4. Architectural Lesson for BAML

| Blood Mechanism | Adopt in BAML? | Why |
|---|---|---|
| **Built-in place-projection `for` (`xs` / `mut xs` / `move xs`)** | **Yes** | Zero lifetimes, zero iterator structs, covers arrays/maps/sets directly |
| **Push `for_each` / `for_each_mut` (`ForEach` interface)** | **Yes** | Zero lifetimes for custom containers/trees using inline borrowed closures |
| **Value-yielding pull `Cursor<T>` (`next(mut self) -> T?`)** | **Yes** | Zero lifetimes for ranges, generators, and stateful pull streams |
| **Borrowing cursors (`view T` fields) + interprocedural origin inference** | **No** | Drives nearly all of Blood's 50k-LOC checker complexity & soundness churn, and directly conflicts with BAML's erased generics, `unknown`, `reflect.Package.compile`, and `BEP-087` hot-swapping |

If BAML **genuinely forbids returned borrows and borrowed struct fields** — keeping borrows strictly lexical (call arguments, `for` loops, inline callbacks, and `scope` blocks) — it avoids Blood's origin inference, `cut_slots` path folding, interprocedural `reads`/`changes` summaries, and opaque handle provenance tracking altogether, keeping exclusivity checking local and intra-procedural.
