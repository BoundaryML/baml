# `baml port` v2: MIR-based Rust to BAML translation

Status: draft for review. Nothing here is implemented.

## 1. Goal

Port any Rust program to BAML **deterministically** and **without per-project
special cases**. The only exclusion is code whose semantics live outside Rust:
C FFI (`extern "C"` calls into non-Rust libraries) and inline assembly.

"Ported" means the program's logic runs as BAML. A native fallback is never
silent. The coverage report keeps three separate counts: tests whose reachable
code is all BAML, tests that cross a native boundary, and tests that cannot port.

## 2. Why the current design cannot get there

The current porter lowers **HIR** (surface Rust after macro expansion) and
**hand-maps std APIs**. Evidence from the five-agent push (Dec 2026):

- **Each fix uncovers the next idiom.** The agents implemented `last_mut().unwrap()`
  slots, `nth` on fresh iterators only, eager `filter`/`max`/`sum` under purity
  side conditions, Peekable over particular shapes, sort for a fixed set of
  element types, `for &x` patterns, `if let`/`else` statements, diverging match
  arms, and about 60 std methods. All are sound, but each covers one surface form.
  HIR still has `for`, `?`, `let`-else, autoref/autoderef, closures, patterns
  and match ergonomics, so the long tail has no end.
- **std can never be finished.** `std` has thousands of public items, and every
  project reaches a different subset of them.
- **Cross-crate generics are structurally broken.** Dependencies are lowered in
  "replay" sessions because HIR and typeck results are local-only, and MIR is not
  encoded in check mode. A dependency's generic code instantiated with the root
  crate's types or closures cannot be lowered in either session. Agent e's
  "holes" protocol works around this at significant complexity, and has
  documented limits.
- **The memory model is ad hoc.** `&mut` to a value is a "slot" copied in and
  out around calls. Byte sub-slices use an `__port_offset_` hack. A `Copy`
  struct aliases when copied: a known correctness bug. Interior mutability,
  raw pointers and `&mut [T]` sub-slices have no general representation.
- **Most of the headline number is native.** The `rg` binary port is 504 lines
  of BAML dispatch around about 14k lines of native shim. The 376 CLI tests
  mostly run Rust.

## 3. Prior art

| System | What it does | What we take |
|---|---|---|
| rustc codegen backends (LLVM, cranelift, GCC) | Lower monomorphized **MIR** from one session, after the mono collector | Whole-program lowering from MIR in a single session; `Instance` as the unit |
| Miri | Interprets MIR, including std; builds a sysroot with `-Zalways-encode-mir` (via the `rustc-build-sysroot` crate) | Getting MIR for every crate including std; the abstract machine (allocations plus pointers with provenance) as the semantic reference |
| Charon / Aeneas | Extract MIR to ULLBC, then rebuild structured LLBC; Aeneas maps borrows to pure values | Shows that MIR to structured code works on real Rust. Its loop-exit choice is heuristic (flow-based ranking) and it rejects irreducible CFGs, so we use a principled algorithm |
| Ramsey, "Beyond Relooper" (ICFP 2022); Emscripten Relooper; Binaryen stackifier | Turn a reducible CFG into structured code along the dominator tree, with labeled blocks and multi-level `break` | The structuring algorithm (section 6) |
| wasm compilers | Linear memory for C-like code | The fallback model for byte-level type punning (section 5.5) |

## 4. Architecture

```
cargo build (RUSTFLAGS: -Zalways-encode-mir -Zmir-opt-level=0 -Zinline-mir=no)
  + a sysroot built from source with the same flags (std/core/alloc MIR)
        |
        v
one rustc session on the root crate (bin or test harness)
  1. mono collection from the entry points (main, #[test] fns)
       -> set of Instance<'tcx> (fn items, closures, drop glue, shims, vtables)
  2. per instance: tcx.instance_mir(instance.def), substituted
       -> MIR body (places, rvalues, terminators, explicit drops)
  3. representation analysis (section 5): which locals are cells, which
     refs are pointer objects, which aggregates need copies
  4. MIR -> BIR (BAML IR with an unstructured CFG)
  5. CFG structuring (section 6) -> structured BIR
  6. idiom passes (section 9): optional, proof-carrying rewrites to readable BAML
  7. emit BAML (existing baml_codegen)
```

Consequences:
- **No replay sessions.** One session sees every instance through MIR. The
  wrapper/replay machinery, cross-session encoding and holes all go away.
- **Every crate is handled the same way,** std included. A std function is just
  another `Instance`. The boundary is a short fixed list (section 7).
- **Desugaring is already done.** MIR has no `for`, `?`, `match`, `let`-else,
  autoref, closures-as-syntax or method resolution. Drops are elaborated into
  terminators. Generic dispatch is resolved per instance.
- **Determinism.** Instances are processed in a stable order (sorted by
  `DefPathHash` plus the encoded args). Every map in the porter is a `BTreeMap`
  or `IndexMap`. Names derive from `DefPathHash` and stable type encodings,
  never from addresses or `HashMap` order. A test ports twice and diffs the
  outputs.

`-Zmir-opt-level=0` and `-Zinline-mir=no` keep MIR close to the source, which
gives readable output and stable names via `var_debug_info`. Optimization is
BAML's job. `-Zub-checks=no` drops the alignment and null checks rustc adds
to dereferences, which read addresses BAML values do not have.

## 5. Core data structures: representation (CONFIRM)

The heart of the design is how Rust values, places and references map onto BAML.
BAML facts this relies on:
- classes and arrays are heap references with mutable contents;
- `int` is 64-bit two's complement and wraps;
- `float` is f64;
- tuples are immutable values;
- closures are first-class;
- panics are catchable;
- there are no labeled `break`/`continue`, no raw memory and no mutable globals.

### 5.1 Types: `Repr`

```rust
enum Repr {
    Unit,
    Bool,
    Int(IntKind),        // i8..i64, u8..u64, isize, usize: one BAML int plus width/sign for ops
    Wide(IntKind),       // i128/u128: BAML bigint, masked to width
    Float(FloatKind),    // f32 rounds after each op (helper); f64 native
    Char,                // int code point
    Str,                 // see 5.4
    Aggregate(ClassId),  // struct, tuple, closure env, enum variant: a BAML class
    Enum(UnionId),       // union of variant classes; discriminant via class tag field
    Array(Box<Repr>),    // [T; N] and the owning buffers of Vec<T> (5.4)
    Ref(RefRepr),        // see 5.3
    RawPtr(Box<Repr>),   // same runtime shape as RefRepr::Pointer
    FnPtr(Sig),          // BAML function value
    Dyn(TraitId),        // { data: Ref, vtable: VtableClass } (5.6)
    Never,
}
```

- **All Rust aggregates are BAML class objects,** tuples included, so they are
  mutable in place. BAML's immutable tuples are only used by idiom passes.
- **Moves and copies follow MIR.** `Operand::Move` transfers the reference,
  which is sound because the source is dead. `Operand::Copy` of an aggregate
  calls a generated shallow-copy helper. This fixes the `Copy`-struct aliasing
  bug by construction.
- **u64 is a BAML int holding the same bits.** Division, comparison, `>>`,
  widening and printing use unsigned helpers. This is exact, unlike today's
  limit to values within i64.

### 5.2 Locals

A MIR local becomes a plain BAML variable unless it is **address-taken** in a
way that needs aliasing. Then it is a `Cell<T> { value }` object and every use
goes through `.value`. "Address-taken" is computed from MIR (`Rvalue::Ref`,
`RawPtr` and `AddressOf` of the local or of a projection of it into a
non-aggregate field) with rustc's `borrowed_locals` analysis.

- Aggregate locals never need a cell, since the class object already is the place.
- Scalars, `Str` and immutable tuples do need one when borrowed mutably or
  through `UnsafeCell`.

### 5.3 References and pointers: `RefRepr`

```rust
enum RefRepr {
    /// `&T` where `T: Freeze`: the referent cannot change while the borrow
    /// lives, so the value itself stands in. Scalars are copied; aggregates
    /// share the object.
    Frozen(Box<Repr>),
    /// `&mut T`, or `&T` where `T` has interior mutability, to a whole
    /// aggregate: the class object itself.
    Object(ClassId),
    /// Any other `&mut T` / `&UnsafeCell`-containing / raw pointer: a pointer object.
    Pointer(Box<Repr>),
    /// `&[T]` / `&mut [T]` / `&str` / raw slice pointers: a view.
    Slice(Box<Repr>),
}
```

**The pointer object** has one runtime shape, picked per target:

```
class Ptr<T>  { base: <allocation object>, path: PathKind, index: int }
```

`base` is the BAML object that owns the storage: a `Cell` (5.2), an aggregate,
or an array allocation (5.4). `path` names the field or element; `index` is an
element offset. Generated `ptr_get_T`/`ptr_set_T` helpers switch on `path`.
This is Miri's model (allocation plus offset), restricted to typed storage. It
covers:
- every safe `&mut` place: locals, fields, elements, sub-slices, rebinding;
- reborrows (`&mut *p` is the same pointer);
- `ptr.add(n)` / `offset` / `slice::from_raw_parts` within one allocation.

**Views** are `class Slice<T> { base: Array<T>, start: int, len: int }`. They
are immutable; reborrowing or sub-slicing makes a new view. They are first-class:
fields, returns and params. Bounds checks follow Rust against the view. This is
agent c's byte-view design, generalized to any element type.

A shared view of `T: Freeze` elements may copy the window out (idiom pass).

### 5.4 Heap types and strings

**Recommendation: transpile `alloc` from MIR with a typed allocation model, not hand-mapped containers.**
- `__rust_alloc` / `__rust_dealloc` / `__rust_realloc` become BAML array
  allocations of the element `Repr` (typed by the `Layout` request's use
  site, from MIR; see open question 3).
- `RawVec`, `Vec`, `String`, `Box`, `Rc`, `Arc`, `HashMap` (hashbrown) and
  `BTreeMap` then run as transpiled std code over `Ptr`/`Slice`.
- `String`/`str` are UTF-8 bytes: `Str` = `Slice<u8>`. Rust's byte indexing,
  `from_utf8_unchecked`, `as_bytes` and char boundaries are then exact.
  Conversions to BAML `string` happen only at the boundary (printing,
  `baml.*` calls) or in idiom passes.

**Alternative (faster, less general):** BAML-native `array`/`string`/`map` for
`Vec`/`String`/`HashMap` at the type level, with their std methods hand-written
in a BAML prelude. Rejected as the base layer. It is the same unbounded
hand-mapping as today, and std code that touches a `Vec`'s raw buffer cannot run
on it. It does reappear as an idiom pass where analysis proves the buffer never
escapes as a raw pointer.

### 5.5 Unsafe and byte-level punning

Typed allocations cover pointer arithmetic, `MaybeUninit` and `ptr::read`/`write`
within one element type. Reinterpreting bytes across types (`transmute` of
non-scalars, union field punning, `align_to`, SIMD loads) needs untyped storage.

- **Phase 1:** scalar-to-scalar `transmute` (bit conversion helpers) is
  supported; other punning is a clear "unsupported: byte-level reinterpretation"
  error.
- **Later:** a byte-backed allocation kind (wasm-style linear memory) for
  allocations that analysis finds punned. Slower, but fully general, and
  confined to the allocations that need it.

### 5.6 Enums, closures, trait objects

- **Enum:** a union of variant classes, each with an int `tag` field so that
  `Rvalue::Discriminant` and `SwitchInt` are direct. MIR has no niches;
  layout is not modeled.
- **Closure:** MIR closures are already an env aggregate plus a body
  instance. The env is a class, and the closure value is a BAML lambda over it.
  `FnOnce`/`FnMut`/`Fn` shims come from MIR.
- **`dyn Trait`:** `{ data, vtable }`. The vtable is a generated class of BAML
  function values per (concrete type, trait), built from
  `vtable_entries`. `Any` downcasts compare a type id field.

## 6. Control flow

**Input:** a MIR CFG. **Output:** BAML `if`/`while`/`match`/`return`/`break`/`continue`.

- **Algorithm:** Ramsey's dominator-tree translation for reducible CFGs. Rust
  has no `goto`, and MIR at opt-level 0 is built from structured constructs.
  The algorithm needs labeled
  blocks and multi-level `break`, **which BAML lacks**. (Reducibility is
  expected rather than guaranteed. Charon reports irreducible CFGs as errors
  and they are rare in practice. The option B dispatch loop covers them
  regardless.)
- **Option A (recommended): add labeled blocks and labeled `break`/`continue` to BAML.**
  It is a small, general language feature, and the team owns the compiler. It
  makes the output direct and readable.
- **Option B (no language change):** multi-level exits through an exit-code local
  checked after each loop. Irreducible or unusually tangled regions fall back to
  a dispatch loop: `let bb = N; while true { match bb { ... } }`. This always
  works, but reads poorly.
- **Unwinding:** a MIR `cleanup` block runs on panic. With observable drops
  on that path (`TempDir`), the protected region becomes
  `{ ... } catch_all_panics (p) { cleanup; throw p }`. Unobservable cleanup is
  dropped, using agent e's `drops.rs` classification. `catch_unwind` maps to
  `catch_all_panics`.

## 7. The boundary (finite, toolchain-wide, never per project)

1. **Intrinsics** (`core::intrinsics`, `#[rustc_intrinsic]`): written in BAML
   or as BAML builtins: arithmetic with overflow, bit ops, `size_of`-free
   versions where possible, atomics, `abort`, `type_id`, `discriminant_value`,
   `copy_nonoverlapping` and friends. This is a fixed list per toolchain;
   expect about 150 used by std.
2. **Allocator symbols** (5.4).
3. **The OS layer:** std's platform module (`std::sys::*`, which calls `libc`)
   is replaced at the `sys` function level (`sys::fs::File::open`,
   `sys::os::getenv`, `sys::thread::Thread::new`, `sys::time::Instant::now`,
   ...) by BAML implementations over `baml.fs`/`baml.env`/`baml.sys`/
   `baml.time`/`baml.spawn`. This is a fixed list of a few hundred functions,
   shared by every program.
4. **Threads and atomics:** `sys::thread` maps onto `baml.spawn`; atomics onto
   plain loads and stores if BAML tasks are cooperative and single-threaded
   (open question 4), otherwise onto `baml.sync.atomic`.
5. **FFI** to non-Rust code (`extern` blocks outside std's `sys`): a
   reported native boundary (as today's shim), counted separately.

## 8. Code size and the specialization limit

Lowering monomorphized instances multiplies functions, and std makes it much
worse.

- **Std as a BAML library, ported once per toolchain** and cached. Project ports
  link against it.
- **Repr-level sharing:** two instances whose substituted `Repr`s are equal
  emit one BAML function. For example, `Vec<u32>::push` and `Vec<u64>::push`
  share a function: both are `Array(Int)` with different width ops only where
  arithmetic differs.
- **Dead code** never appears: only collected instances are emitted.

## 9. Idiom passes (readability, optional)

These are rewrites over structured BIR, each with a precondition checked from
analysis facts. Correctness never depends on them. Examples:
- `Slice<u8>` that never escapes as a pointer becomes `uint8array`; `Str`
  likewise becomes `string`;
- `Vec<T>` with no raw-buffer escape becomes a BAML array;
- iterator chains lowered from std become BAML `for`/`map`/`filter`;
- small immutable aggregates become tuples;
- `Cell`s that end up unnecessary are removed.

Today's HIR idiom lowering becomes a source of test cases for these passes.

## 10. Testing

1. **Differential fixtures:** every fixture runs natively and as BAML, and
   their outputs must match (today's harness compares only assertion counts).
2. **Conformance:**
   - rustc's `tests/ui` run-pass subset;
   - std's own `alloc`/`core` test suites, which Miri also runs. This is the
     check that the std boundary is right;
   - per-intrinsic tests.
3. **Determinism:** port twice, byte-compare.
4. **ripgrep:** the coverage script reports BAML-only, native-crossing and
   blocked tests separately, plus the share of BAML instances reachable from
   `main`.

## 11. What survives from v1

**Kept:**
- `baml_codegen` (AST plus renderer), extended with labeled blocks if option A
  is chosen;
- the e2e harness and all fixtures, re-pointed at differential checks;
- the coverage tooling;
- `drops.rs` observability classification (ported from HIR facts to MIR);
- the semantics in each std mapping, as test cases for the boundary;
- the BAML-side fixes (`pat.rs` alias-of-union narrowing, emit fixes).

**Replaced:**
- the HIR lowering in `driver.rs`, `builtins.rs`, `patterns.rs`, `format.rs`,
  `clone.rs`, `iterators.rs`, `time.rs` and `ordering.rs` (about 11k lines);
- the replay sessions and wrapper;
- `holes`;
- `shim.rs`/`native.rs`, in their current form.

The unmerged agent patches (`$S/swarm/*.paused*.patch`, a/b/c/d/e) are archived
as v1, not merged further.

## 12. Plan

| Phase | Deliverable | Exit criterion |
|---|---|---|
| 0 | Labeled-break decision (A or B); confirm sections 5.1-5.4 | review sign-off |
| 1 | **Spike:** MIR pipeline for the scalars/aggregates/locals/CFG subset, no std (`#![no_std]`, `core` intrinsics only) | 10 v1 fixtures pass differentially through MIR |
| 2 | Refs, pointers, views, enums, closures, dyn | all v1 fixtures that don't touch std pass |
| 3 | Sysroot with encoded MIR; `core` + `alloc` transpiled; intrinsic and allocator boundary | `alloc` test suite subset passes; `Vec`/`String`/`HashMap` work unmodified |
| 4 | `std::sys` boundary (fs, env, io, time, thread); unwinding | all v1 fixtures pass; ripgrep unit tests measured |
| 5 | Std cached as a library; repr-level sharing | ripgrep full port within the size limit |
| 6 | Idiom passes; byte-backed allocations | readable output; punning crates (memchr, bstr) port |

## 13. Open questions

1. **Labeled blocks in BAML** (option A): acceptable to add to the language?
2. **Performance budget:** the faithful model (pointer objects, typed
   allocations, transpiled std) is much slower than idiomatic BAML. Is
   "correct first, idiom passes for speed" acceptable for ripgrep's tests and
   CLI suite?
3. **Typed allocations:** `__rust_alloc` sees only a `Layout`. The element
   `Repr` must come from the allocation's use (`RawVec<T>`) via the MIR of
   the caller instance. If that proves fragile, allocations become untyped
   (byte-backed) earlier than phase 6.
4. **BAML concurrency semantics:** are spawned tasks preemptive or cooperative,
   and is memory shared between them? That determines the atomics mapping.
5. **Mutable globals:** BAML `const` holds an immutable binding. Statics
   with interior mutability need a module-level cell. Does a `const` bound to a
   class instance give one shared, mutable object per program run?
6. **Sysroot build:** `-Zbuild-std` via `rustc-build-sysroot` (as Miri does)
   adds a one-time build per toolchain. Acceptable to cache under
   `~/.cache/baml/port-sysroot/<toolchain>`?
