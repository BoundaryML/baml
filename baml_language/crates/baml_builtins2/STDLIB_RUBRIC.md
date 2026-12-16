# BAML Standard Library Implementation Rubric

When adding or modifying a function in `baml_std/`, pick the **lowest-numbered tier** below that cleanly satisfies its semantics. Keeping the MIR and backend surface small minimizes N × M maintenance across every backend (VM, Cranelift JIT/AOT, WASM, optimizers) while keeping hot paths fast and optimizable.

---

## The 4 Tiers

### Tier 1: Pure BAML (Default)

Write the function directly in BAML on top of existing language features, operators, and lower-level primitives.

- **Use whenever** the logic can be expressed cleanly in BAML without needing raw memory layout access, OS/host APIs, or specialized numerical/cryptographic libraries.
- **Benefits**: Automatically gets inlining, MIR optimization, debugging, stack traces, and zero backend work.
- **Examples**: `Array.at`, `Array.map`, `Int.abs`, `Int.isqrt`, `Int.pow`, `Float.fract`, `Float.ifloor`, `Float.is_nan`.

---

### Tier 2: `builtin function` (Call-Site Compiler Macros)

Strictly reserved for intrinsics whose semantics depend on **lexical/call-site syntax or compiler metadata** that cannot be expressed as a regular function call.

- **Use only when** the compiler must inspect the call site itself (source spans, enclosing package, call-site AST/plan construction).
- **Examples**: `log.{info,debug,warn,error}`, `baml.spawn.__spawn`, `reflect.Package.current`.

---

### Tier 3: `//baml:trust_me_bro` (MIR `UnaryOp` / `HeapOp`)

Inline MIR bodies using either typed MIR scalar operations (`UnaryOp` / `BinOp` / `Rvalue::Len` / `Rvalue::LoadType`) or typed heap operations (`InlineHeapOp` in `Rvalue::Heap` and `CallHeapOp` in `Terminator::HeapCall` / `do_not_use_heap_call`).

A function belongs in Tier 3 **only if** it satisfies at least one branch of the two-part rule:

1. **Raw heap layouts or 1:1 CPU instructions**:
   - Directly manipulates BAML's raw heap container/value layouts (`Array`, `Map`, `String`, `Uint8Array`, structural/GC walks), **or**
   - Maps 1:1 to a single hardware CPU instruction via MIR `UnaryOp` (e.g., `float_abs`, `float_sqrt`, `float_floor`, `float_ceil`, `float_trunc`, `float_trunc_to_int`, `int_clz`, `int_ctz`, `int_popcnt`).
2. **Special runtime or scheduler behavior**:
   - Core M:N fiber scheduler / synchronization / timer primitives (`AwaitAny`, `SyncWait`, `SysSleep`, `CancelToken`, `Semaphore`),
   - Garbage collection & finalization (`SysCollectGarbage`, `CleanupBegin`),
   - Host closure invocation (`CallHostValue`), dynamic operator dispatch (`EqualsEquals`, `DispatchBinaryOp`), or type-driven generic JSON (`JsonDecode`, `JsonTo`, `JsonStringify`, `JsonFrom`).

> **Note**: Do **not** add a `FallibleHeapOp` just to chase speed. See the comparison table below — `FallibleHeapOp` is a *capability* boundary, not a speed win.

---

### Tier 4: `rust function` (BEP-092 FFI & `//rust:allow_object_writes` Runtime Subsystems)

The **default for everything native** that does not meet Tier 3's two-part rule.

- **Use for**:
  - OS / filesystem / process / network / environment I/O (`baml.sys.argv`, `baml.fs.*`, `baml.http.*`, `baml.net.*`, `baml.env.*`),
  - `libm` transcendental / complex math and arbitrary-precision `bigint` math (`Float.round`, `Float.sin`, `Float.pow`, `Bigint.to_int`, `Bigint.isqrt`, `Bigint.parse`),
  - Unicode / string algorithms, parsers, codecs, crypto, regex, CSV, TOML, YAML, untyped JSON text parsing (`baml.json.parse`),
  - Large runtime subsystems that need GC heap access (`reflect.*`, `trace.*`, `baml.sap.*`) via `//rust:allow_object_writes`, keeping them out of the MIR instruction set.
- **Benefits**:
  - **Zero N × M compiler/backend churn** (no MIR enum variants, parser rules, optimizer cases, verifier checks, or per-backend lowering),
  - **Clean modular crate linking** (dead-strippable, keeps minimal binaries lean),
  - **Shared ABI scaling** (BEP-092 calling-convention optimizations speed up the entire `rust function` surface area at once).

---

## Tier 3 vs Tier 4 Comparison

| Mechanism | Speed | MIR Optimizer Visibility | Binary Size | Maintenance (N × M Cost) | When to Choose |
| --- | --- | --- | --- | --- | --- |
| **MIR `UnaryOp`** (`float_abs`, `int_clz`, …) | Fastest: 1 CPU instruction, zero call overhead, inlines directly | Full: constant folding, DCE, CSE/GVN, LICM | Minimal (1 opcode / 1 IR node) | Moderate (MIR + emit + VM + JIT) | Pure, total, 1-instruction scalar hardware ops only |
| **`InlineHeapOp`** (`Pure`, `Alloc`, `InPlaceMut`, `InPlaceMutAlloc`) | High: inlines, register args, no `argv[]` marshaling, no exception check; no GC safepoint on `Pure`/`InPlaceMut` | High: effect-typed (`may_gc`, `has_side_effects`), Steensgaard escape analysis, DCE/CSE/LICM on `Pure` | Small direct call / inline sequence | High (every compiler pass + every backend) | Hot raw-layout primitives that never throw or suspend (`string_len`, `array_push`, `sync_admitted`, …) |
| **`FallibleHeapOp`** (`Terminator::HeapCall`) | Neutral vs `rust function` (needs unwind edge + error path + safepoint) | Low (CFG terminator barrier; only selected ops have escape models) | Medium (unwind metadata + dispatch) | High (every compiler pass + every backend) | **Capability boundary, NOT a speed win**: only when BEP-092 FFI cannot express generic `<T>`, arbitrary `Value`, GC write barriers, or user callback re-entry without leaking runtime internals |
| **`SuspendHeapOp`** (`Terminator::HeapCall` + `//baml:trust_me_bro(suspend)`) | Scheduler yield path | Low (full yield barrier; statically tracked by `init_io` / suspend checker) | Small core scheduler hook (no Tokio pull-in) | High (every compiler pass + every backend) | **Tokio-free scheduler boundary**: core fiber/timer/GC suspension points (`AwaitAny`, `SyncWait`, `SysSleep`, `SysCollectGarbage`, `CallHostValue`) so pure binaries stay Tokio-free |
| **`rust function`** (BEP-092 FFI / `//rust:allow_object_writes`) | Fast & scales with BEP-092 ABI improvements | Opaque call | Modular / dead-strippable per crate | **Lowest (O(1))**: declare in `.baml`, implement once in Rust | **Default for all native code**: OS/IO, `libm`/bigint math, parsers/codecs/crypto, `baml.sys.argv`, `baml.json.parse`, `reflect.*`, `trace.*`, `baml.sap.*` |

---

## Quick Decision Checklist

1. **Can it be written cleanly in pure BAML?** → **Tier 1 (Pure BAML)**.
2. **Does it need call-site syntax/lexical metadata?** → **Tier 2 (`builtin function`)**.
3. **Is it a pure, total, 1-instruction hardware scalar op?** → **Tier 3 (MIR `UnaryOp`)**.
4. **Is it a hot, infallible, non-suspending raw-layout op that benefits from register args / zero exception edge / optimizer visibility?** → **Tier 3 (`InlineHeapOp`)**.
5. **Is it a core Tokio-free scheduler suspension primitive?** → **Tier 3 (`SuspendHeapOp`)**.
6. **Does it *require* capabilities BEP-092 FFI cannot express (generic `<T>`, arbitrary `Value`, GC write barriers, user-callback re-entry) on a core runtime primitive?** → **Tier 3 (`FallibleHeapOp`)**.
7. **Everything else** (OS/IO, `libm`/bigint math, codecs/parsers/algorithms, `reflect.*`/`trace.*`/`baml.sap.*`) → **Tier 4 (`rust function`)**.
