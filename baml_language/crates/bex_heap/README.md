# BEX Heap

Shared runtime memory management, lock-free thread-local allocation, stop-the-world permit coordination, and Cheney-style copying garbage collection for the BEX runtime.

## Architecture Overview

```
┌───────────────────────────────────────────────────────────────────────────┐
│                                BexEngine                                  │
│  • Owns Arc<BexHeap> and Arc<HeapPermitManager>                           │
│  • Coordinates stop-the-world GC via HeapPermitManager::request_park()    │
│  • Walks parked RootHavers (VMs, SharedGlobals, etc.) via HeapGuard       │
└───────────────────────────────────────────────────────────────────────────┘
              │ clones Arc<BexHeap>, acquires ActiveHeapPermit per VM/task
              ▼
┌───────────────────────────────────────────────────────────────────────────┐
│                             Mutator / BexVm                               │
│  • Holds an ActiveHeapPermit (yields PermitProof<'_> for heap reads)      │
│  • Owns a Tlab with an exclusive word slice carved from gen0              │
│  • References heap values directly via HeapPtr                            │
└───────────────────────────────────────────────────────────────────────────┘
              │ allocates via Tlab bump pointer
              ▼
┌───────────────────────────────────────────────────────────────────────────┐
│                         BexHeap (shared via Arc)                          │
├───────────────────────────────────────────────────────────────────────────┤
│  compile_time: Vec<Object>                                                │
│    Immutable, permanent declarations (functions, classes, enums, shared   │
│    enum variants, interfaces, type aliases). Never moved or collected.    │
│                                                                           │
│  gen0: UnsafeCell<CellSpace>                                              │
│    Runtime allocation space. TLABs carve word blocks under growth_lock.   │
│                                                                           │
│  gen2: UnsafeCell<CellSpace>                                              │
│    Compacted survivors from previous collections.                         │
│                                                                           │
│  inactive: UnsafeCell<CellSpace>                                          │
│    To-space target during copying collection (swapped with gen2).         │
│                                                                           │
│  handles / handles_by_ptr: RwLock<HashMap<...>>   FFI roots (deduped)     │
│  gc_policy: AllocationBudget                      Byte-based GC trigger   │
│  hotswap: HotswapTable                            Function/client patches │
│  functions: FunctionLookup<HeapPtr>               Telemetry function IDs  │
└───────────────────────────────────────────────────────────────────────────┘
```

## Pointers and Cell Storage

### `HeapPtr`

Objects and class instances are referenced directly via `HeapPtr` (a raw `*mut Object`, plus an `epoch: u32` field when the `heap_debug` feature is enabled).

- **Compile-time objects** live in `compile_time: Vec<Object>` and are identified by pointer range (`BexHeap::is_compile_time_ptr`). `BexHeap::seal()` freezes the compile-time image, registers static telemetry functions, and (in debug builds) asserts that no compile-time object references runtime memory.
- **Runtime objects and instances** live in `gen0` or `gen2` (`Generation::Gen0` / `Generation::Gen2`) and are relocated during collection.

### `CellSpace` and Cell Headers (`src/cell_space.rs`)

Runtime memory is stored in `CellSpace`, a growable list of zeroed word chunks (`Vec<Box<[AtomicU64]>>`, default `CHUNK_WORDS = 32 * 1024`, i.e. 256 KiB per chunk). Appending a new chunk never moves existing chunks, keeping all live `HeapPtr` addresses stable until a collection runs.

Every runtime cell starts with a `u64` header word whose low 3 bits (`HEADER_FLAGS`) carry GC and layout metadata:

- `CLEANED` (`0b001`): marks a finalizable instance whose cleanup has already run.
- `FORWARDED` (`0b010`): marks a cell copied during GC; the remaining bits store the destination address.
- `OBJECT_BODY` (`0b100`): distinguishes the two cell kinds:
  - **`CellBody::Object`** (`OBJECT_BODY` set): fixed-size cell (`OBJECT_CELL_WORDS`) storing a tagged `bex_vm_types::Object` (strings, arrays, maps, tuples, closures, futures, boxed numbers, etc.).
  - **`CellBody::Instance`** (`OBJECT_BODY` clear): variable-size cell (`ClassLayout::words()`) storing the class pointer in the header word followed by inline field words, accessed via `InstanceRef`.

## TLAB Allocation and GC Budget (`src/tlab.rs`, `src/gc_policy.rs`)

Each VM/mutator owns a `Tlab` holding an exclusive `CellBlock` (`next..end` `*mut AtomicU64` range) carved from `gen0`:

- **Fast path**: lock-free pointer bump (`alloc_cell`) inside the current `CellBlock`.
- **Cold path (`refill_cells`)**: acquires `BexHeap::growth_lock` to carve a new block from `gen0`. Block size starts at `FIRST_BLOCK_WORDS` (`32 * OBJECT_CELL_WORDS`) and doubles on each refill up to `MAX_BLOCK_WORDS` (`1024 * OBJECT_CELL_WORDS`).
- **Inline vs. boxed scalars**: `Tlab::int_value` and `Tlab::float_value` keep values inline whenever `Value` supports it and only box on the cold path.
- **Two-phase allocation**: `Tlab::reserve()` / `Tlab::publish()` allocate an `Object::Tombstone` slot that is filled once before the next collection.

### Allocation Budget

`Tlab` meters both cell bytes (charged on block refill) and external Rust-heap payloads (e.g., strings, byte buffers, containers) via `AllocDebt`. Local debt settles to `BexHeap`'s `AllocationBudget` every `SETTLE_QUANTUM` (64 KiB), on TLAB refill, or on drop.

`GcSettings` controls when `BexHeap::should_gc()` (and the shared `gc_pressure` atomic flag) fires:

- **Default `growth`**: `4` (valid range `0.25..=1000`, step `0.01`).
- **Default `min_growth`**: `8 MiB` (floor `1 MiB`).
- **Next budget after collection**: `max(live_bytes * growth, min_growth)`.

## Copying Garbage Collection (`src/gc.rs`)

`BexHeap::collect_garbage(&roots)` runs a stop-the-world Cheney-style copying collection over `gen0` and `gen2` into `inactive`:

1. **Prepare**: bump debug epoch, refresh the finalizable-instance list if marked stale, and clear `inactive`.
2. **Trace (BFS)**: copy each reachable runtime root into `inactive` (`std::ptr::copy_nonoverlapping`) and overwrite the old cell's header word in place with `to_addr | FORWARDED | kind`. Advance a Cheney `Cursor` over `inactive`, forwarding every `HeapPtr` in each copied `Object` or `InstanceRef` and metering live payload bytes.
3. **Keepalive**: scan unforwarded cells in `gen0` and `gen2` for:
   - Unobserved failed `Future`s — forward their error values and queue `UnhandledSpawnError`s.
   - Uncleaned finalizable instances — forward them and their reachable graphs, then queue pending finalizers.
4. **Fixup**: prune or forward dynamic entries in `FunctionLookup` and the finalizable-instance table.
5. **Reclaim**: run `std::ptr::drop_in_place` on unforwarded `Object` cells in `gen0` and `gen2`, swap `gen2` with `inactive`, and move the old `gen0` and `gen2` spaces into the returned `Forwarding` guard so forwarding headers remain valid while callers update their roots.
6. **Bookkeeping**: update all FFI handles (`update_handles`) and reset `AllocationBudget` using the measured live cell + payload bytes.

After `collect_garbage` returns, the coordinator (`BexEngine`) walks parked `RootHaver`s via `HeapGuard` to forward roots and invalidate TLABs (`relocated()`), forwards hotswap entries (`hotswap_forward`), and drops `Forwarding` to free the old spaces.

## Safepoint Coordination (`src/heap_guard.rs`)

`HeapPermitManager` coordinates concurrent mutators and stop-the-world collections using a Tokio `Semaphore` initialized with `MAX_PERMITS` and a registry of weak `PermitCell<dyn RootHaver>` references:

- Register a root holder with `new_permit` / `try_new_permit` to receive an `InactiveHeapPermit<T>`.
- Call `acquire()` / `try_acquire()` to obtain an `ActiveHeapPermit<T>` (holds 1 semaphore permit) before touching heap pointers, and `release()` it at safepoints/awaits.
- `ActiveHeapPermit::proof()` yields a `PermitProof<'_>` witness required by safe heap accessors (`BexValue`, `BexClass` in `src/accessor.rs`, and function metadata lookups in `src/functions.rs`).
- `HeapPermitManager::request_park()` acquires all `MAX_PERMITS` (waiting until every mutator releases its permit), prunes dropped weak holders, and returns a `HeapGuard` with exclusive access to walk and forward all live root holders.

## Handles, Hotswap, and Telemetry Functions

- **FFI Handles (`src/heap.rs`)**: `BexHeap::create_handle` returns an opaque, reference-counted `Handle` backed by `handles: RwLock<HashMap<usize, HeapPtr>>` and deduplicated by pointer via `handles_by_ptr`. Active handles act as GC roots (`collect_handle_roots`), are remapped during collection, and automatically unregister via `WeakHeapRef::release_handle` on drop.
- **Hotswap (`src/hotswap.rs`)**: `HotswapTable` buffers function and client replacements, installs them while parked (`hotswap_apply_pending(&HeapGuard)`), contributes installed/pending targets as GC roots (`hotswap_roots`), and updates redirect pointers after collection (`hotswap_forward`).
- **Telemetry Functions (`src/functions.rs`)**: `FunctionLookup<HeapPtr>` maps `FunctionId`s to compile-time and dynamically allocated `Object::Function` pointers; dynamic entries are forwarded or pruned during GC.

## Concurrency Model and Safety Invariants

| Component | Mechanism | Purpose |
|---|---|---|
| Cell spaces (`gen0`, `gen2`, `inactive`) | `UnsafeCell<CellSpace>` + `growth_lock: Mutex<()>` | Synchronized block carving; lock-free TLAB bump writes |
| Safepoints / STW | `HeapPermitManager` (`tokio::sync::Semaphore`) | Concurrent mutators (1 permit each) vs. exclusive GC (`MAX_PERMITS`) |
| FFI handles | `RwLock<HashMap<...>>` + `AtomicUsize` key counter | Concurrent reads, deduplicated creation, exclusive GC remap |
| GC trigger | `AllocationBudget` (`AtomicIsize` / `AtomicUsize` / `AtomicBool`) | Lock-free budget settlement and pressure polling |
| Mutable shared objects | `LazyBiasedMutex` (arrays/maps), atomic instance slots | Safe concurrent mutation of shared heap values |

### Safety Invariants

1. **TLAB exclusivity**: Each mutator's reserved `CellBlock` in `gen0` is written only by that mutator until invalidated by GC.
2. **Stop-the-world collection**: `collect_garbage` only runs while a `HeapGuard` holds all permits and no mutator is reading or writing heap cells.
3. **Chunk pointer stability**: `CellSpace` only appends new boxed word slices; existing cell addresses never move outside of GC.
4. **Compile-time closure**: Compile-time objects never point into runtime generations (`gen0`/`gen2`).
5. **Frozen global slots**: Global variables are written during `$init` and then frozen into `SharedGlobals`, which is registered as a `RootHaver` for tracing and forwarding. Shared heap values reachable from globals synchronize interior mutation through the same mechanisms (`LazyBiasedMutex` arrays/maps, atomic instance field slots) as values shared across `spawn`ed tasks.

## Cargo Features

- **`heap_debug`**: Enables `HeapPtr` epoch tracking, post-collection dead-reference sweeps, tombstone/sentinel checks, and runtime verification controlled by `DEV_BAML_HEAP_VERIFY=off|quick|full`.
- **`gc_profiling`**: Enables per-phase GC timing (`GcProfile`, `GcCycleProfiler`, `GcHeapSnapshot`) and `tracing::debug!` emission under `target: "bex_gc"`.
