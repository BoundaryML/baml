# bex_vm

Stack-based compact-bytecode virtual machine (`BexVm`) for the BAML language.

`bex_vm` executes lowered BAML programs on a per-task evaluation stack backed by a shared generational heap (`bex_heap`), implements native builtin packages (`baml`, `ai`, `reflect`, `trace`), and yields cleanly to the host orchestrator (`bex_engine`) for async I/O, task spawning, checkpoints, and cooperative preemption.

## Architecture Overview

```text
┌────────────────────────────────────────────────────────────────────────────┐
│                                   BexVm                                    │
├────────────────────────────────────────────────────────────────────────────┤
│  Call Stack (frames: FrameStack)     Evaluation Stack (stack: EvalStack)   │
│  ┌────────────────────────────────┐  ┌──────────────────────────────────┐  │
│  │ Frame::Bytecode(BytecodeFrame) │  │ ... │ arg1 │ arg2 │ loc1 │ tmp … │  │
│  │  • function: HeapPtr           │  └─────┴──────┴──────┴──────┴───────┘  │
│  │  • instruction_ptr: usize      │        ▲                    ▲          │
│  │  • locals_offset: StackIndex   │  locals_offset          stack top      │
│  │  • type_args: FrameTypeArgs    │                                        │
│  │  • telemetry / context         │  (frames + stack share a 10 MiB        │
│  │ Frame::Native(NativeFrame)     │   per-thread ThreadStackBudget)        │
│  │  • continuation (RootHaver)    │                                        │
│  └────────────────────────────────┘                                        │
│                                                                            │
│  Inline Caches & Runtime State       Allocation & Heap                     │
│  • globals: VmGlobals                • tlab: Tlab (CellBlock + AllocDebt)  │
│  • packages: Arc<PackageIndex>       • heap: Arc<BexHeap>                  │
│  • dynamic_dispatch, impl_cache      • early_yield: EarlyYieldCheck        │
│  • virtual-call/shape/type caches    • telemetry: Option<TelemetryState>   │
└─────────────────────────────────────────────────────┬──────────────────────┘
                                                      │
                                                      ▼
┌────────────────────────────────────────────────────────────────────────────┐
│                        BexHeap (shared across VMs)                         │
├────────────────────────────────────────────────────────────────────────────┤
│  • compile_time: Vec<Object>       Permanent program objects (immutable)   │
│  • gen0 / gen2 / inactive          Generational CellSpace regions          │
│  • handles / hotswap / finalizers  External roots, patch table, cleanup    │
└────────────────────────────────────────────────────────────────────────────┘
```

## Program Loading & Execution Loop

1. **Conversion (`convert_program` / `convert_program_for_load`)**: Validates a `bex_vm_types::Program` and attaches Rust native builtins (`package_baml::attach_builtins`).
2. **Verification & Compact Lowering (`prepare_compact_code`)**: Verifies operand-stack effects (`Bytecode::lower_verified`), encodes each function's instructions into a compact byte-addressed `CompactCode` stream (`OpCode` + inline operands + fused superinstructions such as `LoadVar2`, `StoreVar2`, `StoreVarLoadVar`, and `LoadVarField`), and runs `call_specialize::specialize_calls` to rewrite static direct calls (`OpCode::Call` → `CallExactArgs` or `CallHooked`).
3. **Execution (`BexVm::exec`)**: Runs `exec_compact()` in a tight loop:
   - Resumes any `Frame::Native` continuation sitting on top of the call stack.
   - Dispatches compact opcodes on the active `Frame::Bytecode`, advancing the byte `pc` and checking `EarlyYieldCheck` / allocation debt at safepoints.
   - Unwinds exceptions (`OpCode::Throw` / `Rethrow` and host exceptions) using each function's `exception_table` and `shield_table`.
   - Returns `Ok(VmExecState)` whenever execution finishes or needs the host engine, or `Err(VmError)` on unhandled throws, panics, or internal errors.

## Values, Heap Objects, and Memory Access

### `Value`

`bex_vm_types::Value` is a `#[repr(transparent)]` 64-bit tagged word decoded via `ValueKind`:

- **Immediate tags**: `Null`, `OmittedArg`, `Bool`, inline 63-bit signed `Int` (or narrower under `baml_narrow_inline_int`), and inline bit-encoded `Float`.
- **Heap reference**: `HeapPtr` pointing to an `Object` cell in `BexHeap`. Integers and floats outside the inline encoding range are boxed as `Object::Int` / `Object::Float`.

### `Object`

`bex_vm_types::Object` (`#[repr(u64)]`, `<= 64` bytes) holds both first-class runtime values (`Instance`, `RustInstance`, `Variant`, `Function`, `Closure`, `BoundMethod`, `GenericFunction`, `HostClosure`, `String(BexStr)`, `Bigint`, `Uint8Array`, `Array`, `Tuple`, `Map`, `Float`, `Int`, `Future`, `Type`) and metadata/internal cells (`Package`, `Interface`, `ImplRule`, `Class`, `Enum`, `TypeAlias`, `Cell`, `Tombstone`, plus `Sentinel` under the `heap_debug` feature).

### Memory Access & Invariants

| Operation | API | Notes |
| --- | --- | --- |
| Read | `vm.get_object(ptr: HeapPtr) -> &Object` | Dereferences a `HeapPtr` directly. |
| Mutate | `unsafe { vm.get_object_mut(ptr: HeapPtr) -> ObjectMut<'_> }` | Runtime objects only (compile-time objects are immutable). `ObjectMut` meters footprint deltas into `AllocDebt` and records finalizable rewrites on drop. |
| Allocate | `vm.tlab.alloc(obj)` (and typed TLAB helpers) | Lock-free bump allocation from the VM's exclusive `CellBlock`; refills from `BexHeap::gen0` when exhausted. |

Safety invariants:
- Each `BexVm` executes single-threaded on its own stack and `Tlab`.
- GC only runs when VMs are yielded at safepoints; every live `HeapPtr` in frames, continuations, stack slots, and caches participates in root visiting / weak-pointer forwarding.

## Calling Convention

- **Direct calls (`OpCode::Call`, `CallExactArgs`, `CallHooked`, `CallLocal`)**: Encode the callee's `GlobalIndex` and `ntypeargs` directly in the instruction. Callers push only type arguments (if any) and value arguments onto the stack—the function object is not materialized in slot 0.
- **Local indexing**: `BytecodeFrame.locals_offset` points to the first argument slot. Local slot indices are 1-based (`slot > 0` maps to `locals_offset + slot - 1`; slot 0 is reserved).
- **Indirect calls (`OpCode::CallIndirect`)**: Call first-class callables (`Function`, `Closure`, `BoundMethod`, `GenericFunction`, `HostClosure`) from the stack.
- **Interface dispatch (`OpCode::VirtualCall`)**: Resolves trait/interface implementations via `DynDispatchTables`, accelerated by `virtual_call_memo`, `static_virtual_call_cache`, and `impl_cache`.
- **Return (`OpCode::Return`)**: Pops the current frame, cleans up its stack slots, and leaves the return value on top of the caller's stack (or yields `VmExecState::Complete(val)` when the call stack becomes empty).

## Native Builtins & Continuations

Builtin native function traits for the `baml`, `ai`, `reflect`, and `trace` packages are generated at build time in `build.rs` using `baml_builtins2_codegen`.

Native functions have the signature:

```rust
pub type NativeFunction = fn(&mut BexVm, &[Value]) -> NativeCallResult;
```

- **Fast path**: Returning `NativeCallResult::Done(value)` or `NativeCallResult::Error(err)` completes inline without pushing a call frame.
- **Re-entrant / yielding path**: Returning `NativeCallResult::YieldToCall { callee, args, type_args, continuation }` (to call back into BAML bytecode) or `NativeCallResult::Park { state, continuation }` (to yield a `VmExecState` to the engine) pushes a `Frame::Native(NativeFrame)`. Its `Box<dyn Continuation>` implements `RootHaver` so captured values remain GC-safe until resumed.

## Host Engine Boundary (`VmExecState`)

`BexVm` never performs blocking I/O or spawns OS/async tasks directly. Instead, `exec()` yields control back to the host engine (`bex_engine`) via `VmExecState`:

| Variant | Trigger / Purpose |
| --- | --- |
| `SysOp { operation, args, return_type, throws_type }` | External I/O or host operation (`OpCode::SysOp` or `Object::HostClosure` call). |
| `Spawn { plan, telemetry, context }` | Launch a concurrent VM task (`OpCode::Spawn`). |
| `Await(FutureId)` / `AwaitAny(Vec<FutureId>)` | Suspend on pending future(s). `OpCode::Await` rewinds `pc` before yielding so resuming re-reads the resolved future. |
| `Checkpoint` | Host coordination boundary (e.g. GC / hotswap synchronization). |
| `EarlyYield` | Cooperative preemption signaled by `EarlyYieldCheck` or allocation debt crossing the GC budget. |
| `Event { .. }` / `Log { .. }` | Emit a structured runtime event or log record. |
| `Complete(Value)` | Top-level execution completed with a return value. |

## Crate Layout

- `src/vm.rs`, `src/vm/` — `BexVm`, `exec_compact()`, `Frame` / `FrameStack` (`ThreadStackBudget`), shape cache, and error evidence.
- `src/call_specialize.rs` — Post-lowering static call specialization (`CallExactArgs`, `CallHooked`).
- `src/package_baml/` — Core `baml` standard-library builtins (arrays, maps, strings, JSON/YAML/TOML/CSV, regex, crypto, SAP, sync/spawn, time, ops, impl resolution).
- `src/package_ai/`, `src/package_reflect/`, `src/package_trace.rs` — Builtin implementations for `ai`, `reflect` (including dynamic class building and package grafting), and `trace`.
- `src/package_load.rs`, `src/impl_cache.rs`, `src/type_match.rs`, `src/type_context.rs` — Package indexing, dynamic interface dispatch tables, and runtime type checking/realization.
- `src/hotswap.rs`, `src/compile_artifact.rs` — Live bytecode hotswapping and runtime-compiled package artifacts.
- `src/telemetry.rs`, `src/telemetry/` — Span/call-path recording, timing, policy evaluation, and snapshot generation (`btel_*`).
- `src/debug.rs`, `src/kperf.rs`, `src/op_mix.rs`, `src/opcode_coverage.rs` — Disassembly, macOS `kperf` hardware counter profiling, opcode mix, and debug opcode coverage.

## Cargo Features

- `heap_debug`: Enables `bex_heap/heap_debug` and `bex_vm_types/heap_debug` (sentinel checks and heap debugging assertions).
- `kperf`: Enables hardware performance counter instrumentation and `op_mix` tracking.

## Crate Dependencies

```text
bex_vm_types (Value, Object, Instruction, CompactCode, errors)
      │
      ▼
  bex_heap   (BexHeap, generational CellSpace GC, Tlab, handles)
      │
      ▼
   bex_vm    (this crate — interpreter, builtins, dispatch, telemetry)
      │
      ▼
 bex_engine  (async orchestration, SysOp execution, task scheduler)
```

Also depended on by `bex_project` and `baml_tests`.
