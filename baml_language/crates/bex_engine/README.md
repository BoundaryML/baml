# BEX Engine

Async runtime for the BEX virtual machine (`BexVm`), coordinating concurrent execution, heap-permit garbage collection, system operations (`sys_ops`), futures, cancellation, hotswap, and telemetry across native and `wasm32` targets.

## Architecture Overview

```
┌──────────────────────────────────────────────────────────────────────────────┐
│                                 BexEngine                                    │
│  • Heap & GC:   Arc<BexHeap>, Arc<HeapPermitManager>, Arc<BexWork>           │
│  • Program:     SharedGlobals, PackageIndex, DynDispatchTables, MonitorTable │
│  • Concurrency: FutureManager, active_calls, lifecycle, finalizers           │
│  • I/O & Ops:   Arc<sys_ops::SysOps>, sys_types::EngineSysOpContext          │
│  • Extensions:  Option<Arc<dyn RuntimeCompiler>>, Option<EngineTelemetry>    │
│  • Entrypoints: call_function / call_callable (take &Arc<Self>)              │
└──────────────────┬────────────────────────────────────────┬──────────────────┘
                   │ spawns / drives                        │ dispatches
                   ▼                                        ▼
┌─────────────────────────────────────┐    ┌───────────────────────────────────┐
│        BexThread (per task)         │    │       sys_ops / sys_types         │
│  • ActiveHeapPermit<BexThread>      │    │  • SysOps dispatch table          │
│  • BexVm (EvalStack, FrameStack,    │    │  • EngineSysOpContext ->          │
│    Tlab, VmGlobals, HeapPtr refs)   │    │    SysOpContext (with cancel,     │
│  • TaskCancel (tokens + deadline)   │    │    spawner, runtime_io, schemas)  │
│  • Yields VmExecState to engine     │    │  • Returns SysOpResult            │
│                                     │    │    (Ready or Async future)        │
└──────────────────┬──────────────────┘    └─────────────────┬─────────────────┘
                   │                                         │
                   └────────────────────┬────────────────────┘
                                        ▼
        bex_heap (BexHeap, Tlab, HeapPermitManager, Handle, BexValue)
        bex_external_types (BexExternalValue, Handle, WireTy)
        bex_vm_types (Value, HeapPtr, Object, Program, SysOp, FutureId)
```

`BexEngine` is constructed via `BexEngine::new`, `new_with_runtime_compiler`, `new_with_telemetry_clock`, or `new_with_config` (`EngineConfig`) from a compiled `bex_vm_types::Program`, an `Arc<sys_ops::SysOps>`, and `argv`.

## Async Execution Model

Each top-level call (`call_function`, `call_function_with_outcome`, `call_function_bound_args`, `call_callable`) and each spawned child task runs as a `BexThread` inside `run_thread_event_loop_inner`:

1. Create a `BexVm` sharing `Arc<BexHeap>` with its own Thread-Local Allocation Buffer (`Tlab`), wrapped in a `BexThread` with a `TaskCancel`.
2. Register the `BexThread` with `HeapPermitManager::new_permit` and acquire an `ActiveHeapPermit<BexThread>`.
3. Loop synchronously on `thread.vm.exec()` until the VM returns a `VmExecState` (or a `VmError`).
4. When a step must wait (`SysOpResult::Async`, `Await`, `AwaitAny`), call `BexEngine::park`:
   - Release `ActiveHeapPermit<BexThread>` to `InactiveHeapPermit<BexThread>` so GC can proceed while parked.
   - Check `maybe_collect_garbage`.
   - Race the future against `TaskCancel::cancelled()` (unless the thread is currently in a shielded frame).
   - Reacquire the `ActiveHeapPermit` before resuming VM execution.

### `VmExecState` Variants

| Variant | Engine Action |
|---------|---------------|
| `Complete(Value)` | If settling a child task, fulfill its `FutureId` in `FutureManager`; otherwise convert or wrap the return value into `BexExternalValue`. |
| `SysOp { operation, args, return_type, throws_type }` | Convert arguments, dispatch via `SysOps` (or handle engine-internal ops like GC / task inspection / runtime compile / host callbacks), park if `SysOpResult::Async`, validate & land the result (or inject an exception). |
| `Spawn { plan, telemetry, context }` | Spawn a child `BexThread` tracked by `FutureManager` with child cancellation/context, then check for a GC safepoint if needed. |
| `Await(FutureId)` | Obtain a waiter from `FutureManager` and park until the future settles or cancellation fires. |
| `AwaitAny(Vec<FutureId>)` | Wait via `futures::future::select_all` for the first future in the list to settle (or cancellation). |
| `Checkpoint` | Check cooperative cancellation (if unshielded) and advance the VM checkpoint. |
| `Log { level, event_name, data, source_location }` | Capture structured BAML log event and push `Value::NULL`. |
| `Event { .. }` | Push `Value::NULL`. |
| `EarlyYield` | Enter `gc_safepoint` (triggering automatic GC if `heap.should_gc()`, and renewing the heap permit so any pending stop-the-world request can proceed). |

## Heap-Permit GC Coordination

Rather than manual epoch counters, `bex_engine` coordinates stop-the-world garbage collection through `bex_heap::HeapPermitManager`:

- **Permits as safepoint locks**: `HeapPermitManager` owns a `tokio::sync::Semaphore` with `MAX_PERMITS` permits and a registry of `Weak<PermitCell<dyn RootHaver>>` holders.
  - Every mutator (`BexThread`) holds **1** permit (`ActiveHeapPermit<BexThread>`) while executing bytecode or touching heap pointers, and yields a `PermitProof` proving GC cannot run.
  - Long-lived engine root containers (`SharedGlobals`, `FutureManagerInner`, `DynDispatchRoot`, `MonitorRoot`) are registered as `InactiveHeapPermit<T>` holders so GC always visits and forwards their roots.
  - Calling `HeapPermitManager::request_park()` acquires **all** `MAX_PERMITS` permits and returns a `HeapGuard`, guaranteeing every mutator is parked.
- **Safepoint triggers**:
  - **Automatic / explicit**: `BexEngine::collect_garbage()` or `SysOp::BamlSysCollectGarbage` triggers collection explicitly; `maybe_collect_garbage` (on park) and `gc_safepoint` (on `EarlyYield` or `Spawn`) trigger automatic collection when `heap.should_gc()` is true. On non-`wasm32` targets, `ParkFlag` also signals running VMs to yield early when a park is requested.
  - **Idle background GC**: `BexWork` (`src/bex_work.rs`) tracks active calls/futures and heap root-release epochs, scheduling a background collection after `IDLE_DELAY` (100ms) once active work drains.
- **Collection sequence** (`collect_garbage_parked`):
  1. Acquire `HeapGuard` via `heap_permit_manager.request_park().await`.
  2. Collect roots from `heap.collect_handle_roots()`, all registered permits (`heap_guard.collect_roots`), and `heap.hotswap_roots()`.
  3. Run `heap.collect_garbage(&all_roots)` and forward all roots (`heap_guard.forward_roots`, `heap.hotswap_forward`).
  4. Snapshot newly surfaced unhandled spawn errors and pending finalizers as `Handle` roots, then drop `HeapGuard` to resume mutators.
  5. Outside the pause: drain host value releases, dispatch unhandled spawn errors (`UnhandledSpawnErrorHandler`), and run cleanup finalizers (`drain_finalizers`).

### GC Configuration

`GcConfig` (`src/gc_settings.rs`) resolves heap growth policy with precedence **environment variable > baked config > `GcSettings::default()`**:

- `BAML_GC_GROWTH`: heap growth multiplier (default `4`).
- `BAML_GC_MIN_GROWTH`: minimum growth threshold in binary units, e.g. `8MiB` (default `8MiB`).

Use `GcConfig::fixed(settings)` to ignore environment variables.

## Value Boundary Crossing

- **VM-internal (`bex_vm_types::Value`)**: Compact 64-bit tagged representation (`Value(u64)`) decoding to `ValueKind::{Null, OmittedArg, Int, Bool, Float, Object(HeapPtr)}`.
- **External boundary (`bex_external_types::BexExternalValue`)**: Owned/boundary representation supporting `Null`, `Int`, `Bigint`, `Float`, `Bool`, `String`, `Array`, `Map`, `Tuple`, `Instance`, `Variant`, `Union`, `Uint8Array`, `Handle`, `Adt`, `HostValue`, and `HostCallable`.
- **Handles vs. copying**:
  - `BexEngine::call_function(..., copy_objects: bool)` returns heap objects as `BexExternalValue::Handle(Handle)` when `copy_objects == false` (except boxed `Int`/`Float`), or deeply converts them to owned `BexExternalValue` when `copy_objects == true`.
  - A `Handle` acts as a GC root in `BexHeap::handles` (`RwLock<HashMap<usize, HeapPtr>>`) and can be resolved under a `PermitProof` via `BexEngine::resolve_handle` (or checked with `BexEngine::owns_handle`).
- **Conversion & hydration**: `src/conversion.rs`, `src/hydrate.rs`, and `src/json_arguments.rs` validate and hydrate inbound arguments, wire types (`WireTy` / `RealizedTy`), and outbound return values.

## Concurrency, Cancellation, and Lifecycle

- **Shared-engine concurrency**: `call_function` takes `&Arc<Self>`. Concurrent calls get independent `BexThread`s with exclusive `Tlab` chunks, avoiding allocation contention.
- **Cancellation & deadlines** (`src/thread.rs`, `src/function_call_context.rs`): `TaskCancel` combines a call's own `CancellationToken`, linked `CancellationSource`s, and an optional `InvocationDeadline`. Child tasks inherit cancellation via `TaskCancel::child`, and calls can be cancelled externally via `BexEngine::cancel_function_call(CallId)`.
- **Graceful shutdown**: `BexEngine::shutdown`, `shutdown_with_progress`, and `shutdown_with_deadline` wait for active calls and pending futures to settle, cancel remaining work past a grace deadline, and report any `LeakedFuture`s.
- **Task & deadlock inspection** (`src/task_report.rs`): `BexEngine::task_report()` parks the heap briefly to snapshot every live `BexThread` and `FutureManagerInner`, producing a `TaskReport` of `StuckTask`s and detected deadlock cycles (`Waiting::{Keys, Slot, Task, AnyTask, SysOp}`).
- **Runtime compilation & hotswap**: When configured with a `RuntimeCompiler` and `hotswap_baseline`, `BexEngine::hotswap_patch` compiles updated source files and patches live declarations under `hotswap_lock`.
- **Telemetry & host instrumentation** (non-`wasm32`): Integrates with `btel_*` (`TelemetryRecording`, `HostInvocation`, `CallbackHostInvocation`, `TraceLogger`, network span tracking) via `EngineConfig`.

## Crate Dependencies & Features

Key workspace dependencies (see `Cargo.toml`):
- **VM & Heap**: `bex_vm`, `bex_heap`, `bex_vm_types`, `bex_external_types`, `bex_str`, `bex_events`
- **System ops**: `sys_ops`, `sys_types` (note: `bex_vm` also depends on `sys_types`)
- **Types & Env**: `baml_base`, `baml_type`, `baml_type_runtime`, `baml_env`, `baml_project_root`, `baml_version`
- **Telemetry**: `btel_clock`, `btel_processor`, `btel_settings`, `btel_types` (plus `btel_bcs`, `btel_recorder`, `btel_file`, `btel_snapshot`, `bcs_api` on non-`wasm32`)

Cargo features:
- `aws-crypto` *(default)* / `ring-crypto`: selects TLS/crypto backend for `sys_ops` and `btel_bcs`.
- `gc_profiling`: enables GC cycle profiling in `bex_heap`.
- `telemetry_diagnostics`: enables telemetry diagnostics in `btel_processor` and `btel_bcs`.
- `heap_debug`: enables post-GC root/forwarding verification across `bex_vm`, `bex_heap`, and `bex_vm_types`.
