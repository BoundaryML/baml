//! Process-wide shared [`Runtime`], cache-line-isolated [`OSWorker`] (with
//! [`OSWorkerHeader`] at offset 0), and lock-free Stop-The-World
//! [`SafepointCoordinator`] handshake.

use std::{
    ffi::c_void,
    mem::{align_of, offset_of},
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering},
    },
    time::Instant,
};

use bex2_heap_types::{
    exports::UnwindTable,
    layout::{
        ARRAY_SIZE, BOUND_METHOD_SIZE, BYTES_SIZE, CELL_SIZE, EXTERNAL_STRING_SIZE, FUTURE_PENDING,
        FUTURE_SIZE, MAP_BUCKET_EMPTY, MAP_SIZE, OWNED_SIZE, ROOT_IS_VALUE, SAFEPOINT_AT_SAFEPOINT,
        SAFEPOINT_IDLE, SAFEPOINT_IN_NATIVE, SAFEPOINT_RUNNING_BAML, SAFEPOINT_STW_HOLD,
        STRING_SLICE_SIZE,
    },
    object::{
        ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject, BytesObject, CellObject,
        ClassObject, CleanupFn, ClosureObject, ExternalStringObject, FutureObject, InstanceObject,
        MapEntriesObject, MapEntry, MapIndexObject, MapObject, OSWorkerHeader, OwnedObject,
        StringObject, StringSliceObject, TupleObject, TypeObject, checked_align_up_16,
    },
    value::{
        ObjectHeader, VALUE_ALIGN, Value, atomic_load_value_relaxed, atomic_store_value_pub, tag,
    },
};

use crate::{
    collector::{
        ExtraRootVisitorFn, PendingFinalizers, StopTheWorldRoots, WorkerRootSet,
        collect_stop_the_world,
    },
    heap::{
        EXTERNAL_STRING_THRESHOLD, Heap, INITIAL_SPACE_SIZE, OVERSIZED_ALLOC_THRESHOLD,
        box_arc_bytes_backing, compute_allocation_buffer_size,
    },
    stack_maps::StackMaps,
};

/// Monotonic tick counter (nanoseconds since first tick query) for GC telemetry hooks.
#[inline]
fn monotonic_ticks() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let origin = EPOCH.get_or_init(Instant::now);
    #[allow(clippy::cast_possible_truncation)]
    {
        origin.elapsed().as_nanos() as u64
    }
}

/// Statistics passed to [`OnGcCompleteHook`] after Stop-The-World resumes.
#[derive(Debug, Clone, Copy)]
pub struct GcStats {
    pub collections: u64,
    pub live_bytes: usize,
    pub heap_size: usize,
    pub freed_external_count: usize,
}

/// Optional callback invoked **after** resuming the world from Stop-The-World GC
/// (used by `bex2_telemetry` to emit GC events without holding the heap stopped).
pub type OnGcCompleteHook = fn(start_ticks: u64, end_ticks: u64, stats: GcStats);

#[derive(Clone, Copy)]
struct RegisteredWorker(*mut OSWorker);
unsafe impl Send for RegisteredWorker {}
unsafe impl Sync for RegisteredWorker {}

struct StwState {
    active: bool,
    epoch: u64,
    next_worker_id: u32,
    workers: Vec<RegisteredWorker>,
    extra_visitor: Option<(ExtraRootVisitorFn, usize)>,
    on_gc_complete: Option<OnGcCompleteHook>,
}

/// Coordinates Stop-The-World GC safepoint handshakes across all active [`OSWorker`]s.
///
/// Protocol:
/// - `RUNNING_BAML (0)`: executing BAML or runtime code; coordinator poisons
///   `stack_limit = usize::MAX` and waits on `all_stopped_cv` until the peer
///   reaches `AT_SAFEPOINT`.
/// - `IN_NATIVE (1)` / `IDLE (3)`: coordinator pins via CAS `s -> s | STW_HOLD`
///   without waking sleeping workers. Peers returning to BAML observe `STW_HOLD`
///   on CAS failure and park on `stw_done_cv`.
/// - `AT_SAFEPOINT (2)`: peer is parked on `stw_done_cv` with exact roots/anchors.
pub struct SafepointCoordinator {
    /// Fast-path atomic flag checked by workers at safepoints and backoff loops.
    stw_requested: AtomicBool,
    /// Serializes STW initiation, worker registration, and condition-variable waits.
    state_lock: Mutex<StwState>,
    /// Signaled whenever a peer transitions to `AT_SAFEPOINT`, `IN_NATIVE`, or `IDLE`.
    all_stopped_cv: Condvar,
    /// Broadcast when the STW coordinator finishes GC and resumes the world.
    stw_done_cv: Condvar,
}

impl SafepointCoordinator {
    /// Creates a new safepoint coordinator with no registered workers.
    pub fn new() -> Self {
        Self {
            stw_requested: AtomicBool::new(false),
            state_lock: Mutex::new(StwState {
                active: false,
                epoch: 0,
                next_worker_id: 0,
                workers: Vec::new(),
                extra_visitor: None,
                on_gc_complete: None,
            }),
            all_stopped_cv: Condvar::new(),
            stw_done_cv: Condvar::new(),
        }
    }

    /// Returns `true` if a Stop-The-World GC has been requested or is in progress.
    #[inline]
    pub fn is_stw_requested(&self) -> bool {
        self.stw_requested.load(Ordering::Acquire)
    }

    /// Installs an optional post-GC completion hook invoked after the world resumes.
    pub fn set_on_gc_complete(&self, hook: Option<OnGcCompleteHook>) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.on_gc_complete = hook;
    }

    /// Installs an optional extra root-visitor callback invoked during Stop-The-World GC
    /// (used by Phase 2's `bex2_scheduler` to trace suspended `BexTask` frames).
    ///
    /// # Safety
    /// `context` must remain valid for as long as the visitor stays registered.
    pub unsafe fn set_extra_root_visitor(
        &self,
        visitor: Option<(ExtraRootVisitorFn, *const c_void)>,
    ) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        guard.extra_visitor = visitor.map(|(f, ctx)| (f, ctx as usize));
    }

    /// Registers an [`OSWorker`] pointer (waiting if a Stop-The-World cycle is active)
    /// and returns `(worker_id, total_workers)`.
    fn register_worker(&self, worker: *mut OSWorker) -> (u32, usize) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        let id = guard.next_worker_id;
        guard.next_worker_id = guard.next_worker_id.wrapping_add(1);
        guard.workers.push(RegisteredWorker(worker));
        (id, guard.workers.len())
    }

    /// Unregisters an [`OSWorker`] pointer cleanly (waiting if STW is active).
    fn unregister_worker(&self, worker: *mut OSWorker) {
        let mut guard = match self.state_lock.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                // Another thread panicked while holding `state_lock`; remove ourselves
                // without double-panicking in `Drop`.
                let mut g = poisoned.into_inner();
                g.workers.retain(|w| w.0 != worker);
                return;
            }
        };
        while guard.active {
            // If an STW is active while we are trying to unregister, participate as
            // AT_SAFEPOINT so the coordinator is never blocked waiting on us!
            unsafe {
                (*worker)
                    .safepoint_state_atomic()
                    .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
            }
            self.all_stopped_cv.notify_all();
            guard = match self.stw_done_cv.wait(guard) {
                Ok(g) => g,
                Err(poisoned) => {
                    let mut g = poisoned.into_inner();
                    g.workers.retain(|w| w.0 != worker);
                    return;
                }
            };
        }
        guard.workers.retain(|w| w.0 != worker);
    }

    /// Parks `worker` at a safepoint until any active STW cycle finishes.
    pub fn enter_safepoint_slow(&self, worker: &mut OSWorker) {
        let mut guard = self.state_lock.lock().unwrap();
        while guard.active {
            worker
                .safepoint_state_atomic()
                .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
            self.all_stopped_cv.notify_all();
            guard = self.stw_done_cv.wait(guard).unwrap();
        }
        worker.restore_stack_limit();
        worker
            .safepoint_state_atomic()
            .store(SAFEPOINT_RUNNING_BAML, Ordering::Release);
    }

    /// Transitions `worker` from `RUNNING_BAML` to `IN_NATIVE`.
    ///
    /// While `IN_NATIVE`, an STW coordinator can pin `worker` with `STW_HOLD`
    /// without waiting for it to reach a compiled safepoint.
    pub fn enter_native(&self, worker: &mut OSWorker) {
        worker
            .safepoint_state_atomic()
            .store(SAFEPOINT_IN_NATIVE, Ordering::SeqCst);
        if self.stw_requested.load(Ordering::SeqCst) {
            let _guard = self.state_lock.lock().unwrap();
            self.all_stopped_cv.notify_all();
        }
    }

    /// Transitions `worker` from `IN_NATIVE` back to `RUNNING_BAML`, blocking
    /// until STW finishes if the coordinator pinned it with `STW_HOLD`.
    pub fn exit_native(&self, worker: &mut OSWorker) {
        if worker
            .safepoint_state_atomic()
            .compare_exchange(
                SAFEPOINT_IN_NATIVE,
                SAFEPOINT_RUNNING_BAML,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return;
        }
        self.enter_safepoint_slow(worker);
    }

    /// Transitions `worker` from `RUNNING_BAML` to `IDLE` (e.g., before sleeping).
    pub fn enter_idle(&self, worker: &mut OSWorker) {
        worker
            .safepoint_state_atomic()
            .store(SAFEPOINT_IDLE, Ordering::SeqCst);
        if self.stw_requested.load(Ordering::SeqCst) {
            let _guard = self.state_lock.lock().unwrap();
            self.all_stopped_cv.notify_all();
        }
    }

    /// Transitions `worker` from `IDLE` back to `RUNNING_BAML`, blocking
    /// until STW finishes if pinned with `STW_HOLD`.
    pub fn exit_idle(&self, worker: &mut OSWorker) {
        if worker
            .safepoint_state_atomic()
            .compare_exchange(
                SAFEPOINT_IDLE,
                SAFEPOINT_RUNNING_BAML,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return;
        }
        self.enter_safepoint_slow(worker);
    }

    /// Initiates a Stop-The-World GC on behalf of `initiator`, or joins an
    /// already-active STW cycle as a safepointed peer.
    ///
    /// Returns `Some((pending_finalizers, stats, start_ticks, end_ticks, on_gc_complete))`
    /// if `initiator` executed the collection, or `None` if a peer already ran it.
    fn request_stop_the_world(
        &self,
        runtime: &Runtime,
        initiator: *mut OSWorker,
        needed: usize,
    ) -> Option<(
        PendingFinalizers,
        GcStats,
        u64,
        u64,
        Option<OnGcCompleteHook>,
    )> {
        let mut guard = self.state_lock.lock().unwrap();

        // If another worker already won the STW race, park at safepoint and let it finish!
        if guard.active {
            while guard.active {
                unsafe {
                    (*initiator)
                        .safepoint_state_atomic()
                        .store(SAFEPOINT_AT_SAFEPOINT, Ordering::Release);
                }
                self.all_stopped_cv.notify_all();
                guard = self.stw_done_cv.wait(guard).unwrap();
            }
            unsafe {
                (*initiator).restore_stack_limit();
                (*initiator)
                    .safepoint_state_atomic()
                    .store(SAFEPOINT_RUNNING_BAML, Ordering::Release);
            }
            return None;
        }

        // We are the STW coordinator for this epoch!
        let start_ticks = monotonic_ticks();
        guard.active = true;
        self.stw_requested.store(true, Ordering::SeqCst);

        // 1. Poison every peer's `stack_limit = usize::MAX` so compiled prologues
        // trap into `baml_rt_safepoint_or_overflow` and loop backedges trap into
        // `baml_rt_safepoint_poll`.
        for &RegisteredWorker(peer) in &guard.workers {
            if peer != initiator {
                unsafe {
                    (*peer)
                        .stack_limit_atomic()
                        .store(usize::MAX, Ordering::SeqCst);
                }
            }
        }

        // 2. Pin `IDLE` / `IN_NATIVE` peers via CAS `s -> s | STW_HOLD` and wait for
        // all `RUNNING_BAML` peers to reach `AT_SAFEPOINT`.
        loop {
            let mut all_stopped = true;
            for &RegisteredWorker(peer) in &guard.workers {
                if peer == initiator {
                    continue;
                }
                let state_atom = unsafe { (*peer).safepoint_state_atomic() };
                loop {
                    let s = state_atom.load(Ordering::SeqCst);
                    if s == SAFEPOINT_AT_SAFEPOINT || (s & SAFEPOINT_STW_HOLD) != 0 {
                        break;
                    }
                    if s == SAFEPOINT_IN_NATIVE || s == SAFEPOINT_IDLE {
                        if state_atom
                            .compare_exchange_weak(
                                s,
                                s | SAFEPOINT_STW_HOLD,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            break;
                        }
                        continue;
                    }
                    // Peer is still in RUNNING_BAML — must wait for it.
                    all_stopped = false;
                    break;
                }
            }
            if all_stopped {
                break;
            }
            guard = self.all_stopped_cv.wait(guard).unwrap();
        }

        // 3. ALL workers are stopped or pinned! Build multi-worker root sets and run Cheney GC.
        let worker_roots: Vec<WorkerRootSet> = guard
            .workers
            .iter()
            .map(|&RegisteredWorker(w)| unsafe {
                WorkerRootSet {
                    anchor_head: (*w).header.anchor_head.cast_const(),
                    root_values_ptr: (*w).root_values.as_mut_ptr(),
                    root_values_len: (*w).root_values.len(),
                    external_roots_ptr: (*w).external_roots.as_ptr(),
                    external_roots_len: (*w).external_roots.len(),
                    thrown_value: &raw mut (*w).header.thrown_value,
                    thrown_context: &raw mut (*w).header.thrown_context,
                }
            })
            .collect();

        let extra_visitor = guard
            .extra_visitor
            .map(|(f, ctx)| (f, ctx as *const c_void));

        let stw_roots = StopTheWorldRoots {
            stack_maps: &runtime.stack_maps,
            globals_ptr: runtime.globals_ptr,
            globals_len: runtime.globals_len,
            workers: &worker_roots,
            extra_visitor,
        };

        let (pending, live_bytes) =
            unsafe { collect_stop_the_world(&runtime.heap, &stw_roots, needed) };

        // 4. Invalidate every worker's private AllocationBuffer, update buffer chunk size,
        // and restore `stack_limit` BEFORE releasing peers.
        let num_workers = guard.workers.len().max(1);
        let new_space_size = runtime.heap.space_size();
        let new_buf_size = compute_allocation_buffer_size(new_space_size, num_workers);

        for &RegisteredWorker(w) in &guard.workers {
            unsafe {
                (*w).header.allocation_cursor = ptr::null_mut();
                (*w).header.allocation_limit = ptr::null_mut();
                (*w).header.allocation_buffer_size = new_buf_size;
                (*w).restore_stack_limit();
            }
        }

        let stats = GcStats {
            collections: runtime.heap.collections(),
            live_bytes,
            heap_size: new_space_size,
            freed_external_count: pending.external_drop_count(),
        };
        let hook = guard.on_gc_complete;
        let end_ticks = monotonic_ticks();

        // 5. Mark the STW epoch finished BEFORE releasing `STW_HOLD` on pinned
        // IDLE/IN_NATIVE peers and BEFORE waking safepointed peers, so no resumed
        // worker can observe stale `stw_requested == true` from this epoch.
        self.stw_requested.store(false, Ordering::Release);
        guard.active = false;
        guard.epoch = guard.epoch.wrapping_add(1);
        for &RegisteredWorker(w) in &guard.workers {
            if w != initiator {
                unsafe {
                    let state_atom = (*w).safepoint_state_atomic();
                    let cur = state_atom.load(Ordering::Acquire);
                    if (cur & SAFEPOINT_STW_HOLD) != 0 {
                        state_atom.fetch_and(!SAFEPOINT_STW_HOLD, Ordering::AcqRel);
                    }
                }
            }
        }
        unsafe {
            (*initiator)
                .safepoint_state_atomic()
                .store(SAFEPOINT_RUNNING_BAML, Ordering::Release);
        }
        self.stw_done_cv.notify_all();
        drop(guard);

        Some((pending, stats, start_ticks, end_ticks, hook))
    }
}

impl Default for SafepointCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

/// Process-wide shared BAML runtime owning the shared [`Heap`],
/// [`SafepointCoordinator`], program globals, [`StackMaps`], and [`UnwindTable`].
pub struct Runtime {
    pub heap: Heap,
    pub safepoint: SafepointCoordinator,
    pub stack_maps: StackMaps,
    pub unwind_table: *const UnwindTable,
    pub globals_ptr: *mut Value,
    pub globals_len: usize,
    pub argv: Mutex<Vec<String>>,
    /// Attached `bex2_scheduler::Scheduler` pointer (null when no scheduler is attached).
    pub scheduler: AtomicPtr<c_void>,
    /// Static `.rodata` `ClassObject` for `baml.panics.Cancelled` (registered during `$init`).
    pub cancelled_class: AtomicPtr<ClassObject>,
    /// Static `.rodata` `ClassObject` for `baml.json.ParseError` (registered during `$init`).
    pub json_parse_error_class: AtomicPtr<ClassObject>,
    /// Static `.rodata` `ClassObject` for `baml.json.DecodeError` (registered during `$init`).
    pub json_decode_error_class: AtomicPtr<ClassObject>,
    /// Static `.rodata` `ClassObject` for `baml.json.SerializationError` (registered during `$init`).
    pub json_serialization_error_class: AtomicPtr<ClassObject>,
}

unsafe impl Send for Runtime {}
unsafe impl Sync for Runtime {}

impl Runtime {
    /// Creates a new shared `Runtime` with the default 8 MiB initial semi-space.
    pub fn new(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
    ) -> Arc<Self> {
        Self::with_initial_heap_size(global_count, stack_maps, unwind_table, INITIAL_SPACE_SIZE)
    }

    /// Creates a new shared `Runtime` with an explicit initial semi-space size.
    pub fn with_initial_heap_size(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
        initial_heap_size: usize,
    ) -> Arc<Self> {
        let heap = Heap::with_initial_size(initial_heap_size);
        let globals_ptr = if global_count == 0 {
            ptr::null_mut()
        } else {
            Box::into_raw(vec![Value::NULL; global_count].into_boxed_slice()).cast::<Value>()
        };

        Arc::new(Self {
            heap,
            safepoint: SafepointCoordinator::new(),
            stack_maps,
            unwind_table,
            globals_ptr,
            globals_len: global_count,
            argv: Mutex::new(Vec::new()),
            scheduler: AtomicPtr::new(ptr::null_mut()),
            cancelled_class: AtomicPtr::new(ptr::null_mut()),
            json_parse_error_class: AtomicPtr::new(ptr::null_mut()),
            json_decode_error_class: AtomicPtr::new(ptr::null_mut()),
            json_serialization_error_class: AtomicPtr::new(ptr::null_mut()),
        })
    }

    /// Registers the static `.rodata` [`ClassObject`] for `baml.panics.Cancelled`.
    #[inline]
    pub fn set_cancelled_class(&self, cls: *const ClassObject) {
        self.cancelled_class
            .store(cls.cast_mut(), Ordering::Release);
    }

    /// Returns the registered [`ClassObject`] for `baml.panics.Cancelled`, if any.
    #[inline]
    pub fn cancelled_class(&self) -> *const ClassObject {
        self.cancelled_class.load(Ordering::Acquire).cast_const()
    }

    /// Registers the static `.rodata` [`ClassObject`]s for `baml.json.{ParseError, DecodeError, SerializationError}`.
    #[inline]
    pub fn set_json_error_classes(
        &self,
        parse_cls: *const ClassObject,
        decode_cls: *const ClassObject,
        ser_cls: *const ClassObject,
    ) {
        if !parse_cls.is_null() {
            self.json_parse_error_class
                .store(parse_cls.cast_mut(), Ordering::Release);
        }
        if !decode_cls.is_null() {
            self.json_decode_error_class
                .store(decode_cls.cast_mut(), Ordering::Release);
        }
        if !ser_cls.is_null() {
            self.json_serialization_error_class
                .store(ser_cls.cast_mut(), Ordering::Release);
        }
    }

    /// Returns the registered [`ClassObject`] for `baml.json.ParseError`, if any.
    #[inline]
    pub fn json_parse_error_class(&self) -> *const ClassObject {
        self.json_parse_error_class
            .load(Ordering::Acquire)
            .cast_const()
    }

    /// Returns the registered [`ClassObject`] for `baml.json.DecodeError`, if any.
    #[inline]
    pub fn json_decode_error_class(&self) -> *const ClassObject {
        self.json_decode_error_class
            .load(Ordering::Acquire)
            .cast_const()
    }

    /// Returns the registered [`ClassObject`] for `baml.json.SerializationError`, if any.
    #[inline]
    pub fn json_serialization_error_class(&self) -> *const ClassObject {
        self.json_serialization_error_class
            .load(Ordering::Acquire)
            .cast_const()
    }

    /// Sets the process command-line arguments exposed via `baml_rt_argv`.
    pub fn set_argv(&self, args: Vec<String>) {
        *self.argv.lock().unwrap() = args;
    }

    /// Snapshots the process command-line arguments.
    pub fn argv_snapshot(&self) -> Vec<String> {
        self.argv.lock().unwrap().clone()
    }

    /// Returns the number of program global slots.
    #[inline]
    pub fn global_count(&self) -> usize {
        self.globals_len
    }

    /// Reads program global slot `idx` atomically (128-bit tear-free).
    #[inline]
    pub fn get_global(&self, idx: usize) -> Value {
        assert!(
            idx < self.globals_len,
            "global index {idx} out of bounds (len {})",
            self.globals_len
        );
        unsafe { atomic_load_value_relaxed(self.globals_ptr.add(idx)) }
    }

    /// Writes program global slot `idx` atomically (128-bit publication-safe).
    #[inline]
    pub fn set_global(&self, idx: usize, val: Value) {
        assert!(
            idx < self.globals_len,
            "global index {idx} out of bounds (len {})",
            self.globals_len
        );
        unsafe {
            atomic_store_value_pub(self.globals_ptr.add(idx), val);
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if !self.globals_ptr.is_null() && self.globals_len > 0 {
            let slice_ptr = ptr::slice_from_raw_parts_mut(self.globals_ptr, self.globals_len);
            self.globals_ptr = ptr::null_mut();
            self.globals_len = 0;
            unsafe {
                drop(Box::from_raw(slice_ptr));
            }
        }
    }
}

/// Per-OS-thread execution handle whose [`OSWorkerHeader`] sits at offset `0`
/// and is pinned in `x21` (`aarch64`) / `r15` (`x86_64`) by compiled code.
///
/// Aligned to 128 bytes for Apple Silicon cache-line isolation across workers.
#[repr(C, align(128))]
pub struct OSWorker {
    /// Fixed 160-byte C-ABI prefix at offset 0.
    pub header: OSWorkerHeader,
    /// Saved non-poisoned `stack_limit` restored after STW safepoint unpoisoning.
    pub saved_stack_limit: *mut u8,
    /// Internal LIFO value root stack used by Rust runtime operations.
    pub root_values: Vec<Value>,
    /// External registered root slot addresses (`slot` or `slot | ROOT_IS_VALUE`).
    pub external_roots: Vec<usize>,
    /// Shared process-wide [`Runtime`] owning the shared [`Heap`] and [`SafepointCoordinator`].
    pub runtime: Arc<Runtime>,
}

const _: () = assert!(offset_of!(OSWorker, header) == 0);
const _: () = assert!(align_of::<OSWorker>() == 128);

impl OSWorker {
    /// Attaches a new [`OSWorker`] to an existing shared [`Runtime`].
    ///
    /// Returns a heap-allocated `Box<OSWorker>` with a stable address registered
    /// with `runtime.safepoint` (automatically unregistered on `Drop`).
    pub fn new(runtime: Arc<Runtime>) -> Box<Self> {
        let globals_ptr = runtime.globals_ptr;
        let globals_len = runtime.globals_len;
        let runtime_raw = Arc::as_ptr(&runtime).cast::<c_void>();
        let space_size = runtime.heap.space_size();

        let mut worker = Box::new(Self {
            header: OSWorkerHeader {
                allocation_cursor: ptr::null_mut(),
                allocation_limit: ptr::null_mut(),
                // Safe low address (0): unsigned `fp < 0` and signed `0 < 0` are both FALSE
                // during normal execution, and BOTH become TRUE when poisoned to `usize::MAX`.
                stack_limit: ptr::null_mut(),
                anchor_head: ptr::null_mut(),
                globals_ptr,
                globals_len,
                thrown_value: Value::NULL,
                thrown_context: Value::NULL,
                has_exception: 0,
                worker_id: 0,
                rust_depth: 0,
                current_task: ptr::null_mut(),
                scheduler_sp: 0,
                runtime: runtime_raw,
                allocation_buffer_size: compute_allocation_buffer_size(space_size, 1),
                safepoint_state: SAFEPOINT_RUNNING_BAML,
                park_flags: 0,
                telemetry_state: ptr::null_mut(),
                scheduler_teb_save: ptr::null_mut(),
                _pad: 0,
            },
            saved_stack_limit: ptr::null_mut(),
            root_values: Vec::with_capacity(64),
            external_roots: Vec::new(),
            runtime,
        });

        let worker_ptr = ptr::from_mut(worker.as_mut());
        let (worker_id, num_workers) = worker.runtime.safepoint.register_worker(worker_ptr);
        worker.header.worker_id = worker_id;
        worker.header.allocation_buffer_size =
            compute_allocation_buffer_size(worker.runtime.heap.space_size(), num_workers);
        worker
    }

    /// Convenience constructor creating a standalone single-worker [`Runtime`] + [`OSWorker`]
    /// with the default 8 MiB initial semi-space.
    pub fn new_standalone(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
    ) -> Box<Self> {
        let rt = Runtime::new(global_count, stack_maps, unwind_table);
        Self::new(rt)
    }

    /// Convenience constructor creating a standalone single-worker [`Runtime`] + [`OSWorker`]
    /// with an explicit initial semi-space size (useful for tests).
    pub fn with_initial_heap_size(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
        initial_heap_size: usize,
    ) -> Box<Self> {
        let rt = Runtime::with_initial_heap_size(
            global_count,
            stack_maps,
            unwind_table,
            initial_heap_size,
        );
        Self::new(rt)
    }

    /// Atomic view of [`OSWorkerHeader::safepoint_state`].
    #[inline]
    pub fn safepoint_state_atomic(&self) -> &AtomicU32 {
        unsafe { &*(&raw const self.header.safepoint_state).cast::<AtomicU32>() }
    }

    /// Atomic view of [`OSWorkerHeader::stack_limit`].
    #[inline]
    pub fn stack_limit_atomic(&self) -> &AtomicUsize {
        unsafe { &*(&raw const self.header.stack_limit).cast::<AtomicUsize>() }
    }

    /// Updates the logical (non-poisoned) stack limit for this worker's active task,
    /// using Dekker `SeqCst` ordering so an in-flight STW poison (`usize::MAX`) can
    /// never be overwritten.
    #[inline]
    pub fn set_task_stack_limit(&mut self, limit: *mut u8) {
        self.saved_stack_limit = limit;
        self.stack_limit_atomic()
            .store(limit as usize, Ordering::SeqCst);
        if self.runtime.safepoint.stw_requested.load(Ordering::SeqCst) {
            self.stack_limit_atomic()
                .store(usize::MAX, Ordering::SeqCst);
        }
    }

    /// Alias for [`Self::set_task_stack_limit`].
    #[inline]
    pub fn set_stack_limit(&mut self, limit: *mut u8) {
        self.set_task_stack_limit(limit);
    }

    /// Restores `header.stack_limit` from `saved_stack_limit`.
    #[inline]
    pub fn restore_stack_limit(&self) {
        self.stack_limit_atomic()
            .store(self.saved_stack_limit as usize, Ordering::Release);
    }

    /// Fast-path safepoint poll (1 atomic load when no STW GC is requested).
    #[inline]
    pub fn poll_safepoint(&mut self) {
        if self.runtime.safepoint.is_stw_requested() {
            let rt = Arc::clone(&self.runtime);
            rt.safepoint.enter_safepoint_slow(self);
        }
    }

    /// Enters `IN_NATIVE` state so STW GC can pin this worker without waiting.
    #[inline]
    pub fn enter_native(&mut self) {
        let rt = Arc::clone(&self.runtime);
        rt.safepoint.enter_native(self);
    }

    /// Exits `IN_NATIVE` state back to `RUNNING_BAML` (blocking if STW holds a pin).
    #[inline]
    pub fn exit_native(&mut self) {
        let rt = Arc::clone(&self.runtime);
        rt.safepoint.exit_native(self);
    }

    /// Enters `IDLE` state so STW GC can pin this worker without waking it.
    #[inline]
    pub fn enter_idle(&mut self) {
        let rt = Arc::clone(&self.runtime);
        rt.safepoint.enter_idle(self);
    }

    /// Exits `IDLE` state back to `RUNNING_BAML`.
    #[inline]
    pub fn exit_idle(&mut self) {
        let rt = Arc::clone(&self.runtime);
        rt.safepoint.exit_idle(self);
    }

    // ========================================================================
    // Globals accessors (routed through `header.globals_ptr`)
    // ========================================================================

    /// Returns the number of program global slots.
    #[inline]
    pub fn global_count(&self) -> usize {
        self.header.globals_len
    }

    /// Reads program global slot `idx`.
    #[inline]
    pub fn get_global(&self, idx: usize) -> Value {
        assert!(
            idx < self.header.globals_len,
            "global index {idx} out of bounds (len {})",
            self.header.globals_len
        );
        unsafe { atomic_load_value_relaxed(self.header.globals_ptr.add(idx)) }
    }

    /// Writes program global slot `idx`.
    #[inline]
    pub fn set_global(&mut self, idx: usize, val: Value) {
        assert!(
            idx < self.header.globals_len,
            "global index {idx} out of bounds (len {})",
            self.header.globals_len
        );
        unsafe {
            atomic_store_value_pub(self.header.globals_ptr.add(idx), val);
        }
    }

    // ========================================================================
    // Root stack helpers
    // ========================================================================

    /// Pushes a [`Value`] onto this worker's GC-traced LIFO root stack.
    #[inline]
    pub fn push_root(&mut self, val: Value) -> usize {
        let idx = self.root_values.len();
        self.root_values.push(val);
        idx
    }

    /// Reads the current (possibly GC-relocated) [`Value`] at root slot `idx`.
    #[inline]
    pub fn get_root(&self, idx: usize) -> Value {
        self.root_values[idx]
    }

    /// Updates root slot `idx` with `val`.
    #[inline]
    pub fn set_root(&mut self, idx: usize, val: Value) {
        self.root_values[idx] = val;
    }

    /// Returns the current root-stack depth mark for later restoration via [`Self::pop_roots_to`].
    #[inline]
    pub fn root_mark(&self) -> usize {
        self.root_values.len()
    }

    /// Restores the root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_roots_to(&mut self, mark: usize) {
        debug_assert!(mark <= self.root_values.len());
        self.root_values.truncate(mark);
    }

    /// Registers an external raw pointer root (`*mut usize`).
    ///
    /// # Safety
    /// `slot` must remain valid until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_word_root(&mut self, slot: *mut usize) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push(slot as usize);
    }

    /// Registers an external [`Value`] root (`*mut Value`, tagged with `ROOT_IS_VALUE`).
    ///
    /// # Safety
    /// `slot` must remain valid until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_value_root(&mut self, slot: *mut Value) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push((slot as usize) | ROOT_IS_VALUE);
    }

    /// Pops the most recently pushed external root.
    #[inline]
    pub fn pop_external_root(&mut self) {
        self.external_roots.pop();
    }

    /// Returns the current external root depth for later truncation.
    #[inline]
    pub fn external_root_mark(&self) -> usize {
        self.external_roots.len()
    }

    /// Restores the external root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_external_roots_to(&mut self, mark: usize) {
        debug_assert!(mark <= self.external_roots.len());
        self.external_roots.truncate(mark);
    }

    // ========================================================================
    // Exception state helpers
    // ========================================================================

    /// Returns `true` if an uncaught exception is currently pending on this worker.
    #[inline]
    pub fn has_exception(&self) -> bool {
        self.header.has_exception != 0
    }

    /// Sets the pending exception value (with null context).
    #[inline]
    pub fn set_exception(&mut self, value: Value) {
        self.header.thrown_value = value;
        self.header.thrown_context = Value::NULL;
        self.header.has_exception = 1;
    }

    /// Sets the pending exception value and context.
    #[inline]
    pub fn set_exception_with_context(&mut self, value: Value, context: Value) {
        self.header.thrown_value = value;
        self.header.thrown_context = context;
        self.header.has_exception = 1;
    }

    /// Clears and returns the pending exception `(value, context)` if one is set.
    #[inline]
    pub fn take_exception(&mut self) -> Option<(Value, Value)> {
        if self.header.has_exception == 0 {
            return None;
        }
        let val = self.header.thrown_value;
        let ctx = self.header.thrown_context;
        self.header.thrown_value = Value::NULL;
        self.header.thrown_context = Value::NULL;
        self.header.has_exception = 0;
        Some((val, ctx))
    }

    /// Throws a string error message as a BAML string exception.
    pub fn throw_message(&mut self, msg: &str) {
        let s = self.alloc_string(msg);
        self.set_exception(s);
    }

    // ========================================================================
    // Stop-The-World Collection & Lock-Free AllocationBuffer Carving
    // ========================================================================

    /// Forces a Stop-The-World Cheney GC cycle, ensuring at least `needed` bytes
    /// remain free in the shared heap.
    ///
    /// Deferred finalizers (`OwnedObject` drops, `Arc<[u8]>` drops, `InstanceObject`
    /// cleanup hooks) and the optional `on_gc_complete` hook run **after** resuming
    /// the world.
    pub fn collect(&mut self, needed: usize) {
        let rt = Arc::clone(&self.runtime);
        let self_ptr = ptr::from_mut(self);
        let Some((mut pending, stats, start_ticks, end_ticks, hook)) =
            rt.safepoint.request_stop_the_world(&rt, self_ptr, needed)
        else {
            return;
        };

        // Root ALL queued cleanup instances immediately before any safepoint or
        // finalizer runs: each instance and its transitive graph live in to-space,
        // and rooting them guarantees that if an earlier cleanup triggers GC,
        // every remaining queued instance stays alive and receives its relocated
        // to-space pointer.
        let mark = self.root_mark();
        let mut rooted_cleanups: Vec<(CleanupFn, usize)> =
            Vec::with_capacity(pending.instance_cleanups.len());
        for (cleanup_fn, inst_val) in pending.instance_cleanups.drain(..) {
            let r_idx = self.push_root(inst_val);
            rooted_cleanups.push((cleanup_fn, r_idx));
        }

        // Run native drops (`OwnedObject` destructors and off-heap `Arc<[u8]>` drops).
        // Unreachable cleanup instances were revived before sweeping, so none of
        // their transitive native resources are dropped here.
        pending.run_native_drops();

        // Execute instance cleanup hooks with valid, GC-relocated to-space pointers.
        for (cleanup_fn, r_idx) in rooted_cleanups {
            let inst_ptr = self.get_root(r_idx).as_ptr_unchecked();
            let w_ptr = ptr::from_mut(self).cast::<c_void>();
            unsafe { cleanup_fn(w_ptr, inst_ptr) };
        }
        self.pop_roots_to(mark);

        if let Some(on_complete) = hook {
            on_complete(start_ticks, end_ticks, stats);
        }
    }

    /// Refills this worker's private `AllocationBuffer` from `heap.bump` via lock-free CAS.
    #[inline]
    pub fn refill_allocation_buffer(&mut self, min_bytes: usize) -> bool {
        let desired = if self.runtime.heap.is_stress_gc() {
            min_bytes
        } else {
            self.header.allocation_buffer_size.max(min_bytes)
        };
        if let Some((start, limit)) = self.runtime.heap.try_carve_buffer(min_bytes, desired) {
            self.header.allocation_cursor = start;
            self.header.allocation_limit = limit;
            true
        } else {
            false
        }
    }

    /// Allocates `size` bytes (rounded up to 16), zero-initialized, from this
    /// worker's private `AllocationBuffer` (fast path) or the shared `Heap`
    /// (slow path with oversized direct carving and Stop-The-World GC).
    pub fn alloc_raw(&mut self, size: usize) -> *mut u8 {
        let aligned = checked_align_up_16(size.max(VALUE_ALIGN)).expect("allocation size overflow");

        // Poll safepoint if a peer requested Stop-The-World GC.
        if self.runtime.safepoint.is_stw_requested() {
            self.poll_safepoint();
        }

        let mut did_pressure_gc = false;
        loop {
            if !did_pressure_gc
                && (self.runtime.heap.is_stress_gc()
                    || self.runtime.heap.should_collect_for_owned()
                    || self.runtime.heap.should_collect_for_external())
            {
                did_pressure_gc = true;
                self.collect(aligned);
            }

            // 1. Fast path: bump inside this worker's private AllocationBuffer.
            let cur = self.header.allocation_cursor as usize;
            let lim = self.header.allocation_limit as usize;
            if cur != 0 && cur.saturating_add(aligned) <= lim {
                let result = self.header.allocation_cursor;
                unsafe {
                    self.header.allocation_cursor = result.add(aligned);
                    ptr::write_bytes(result, 0, aligned);
                }
                return result;
            }

            // 2. Oversized request: carve directly from `heap.bump` without
            // discarding the worker's existing `AllocationBuffer`.
            let buf_size = self.header.allocation_buffer_size;
            if aligned > OVERSIZED_ALLOC_THRESHOLD || (buf_size > 0 && aligned > buf_size / 4) {
                if let Some(result) = self.runtime.heap.try_carve(aligned) {
                    unsafe { ptr::write_bytes(result, 0, aligned) };
                    return result;
                }
                self.collect(aligned);
                continue;
            }

            // 3. Refill private AllocationBuffer via lock-free CAS on `heap.bump`.
            if self.refill_allocation_buffer(aligned) {
                continue;
            }

            // 4. Shared semi-space exhausted: trigger Stop-The-World GC and retry.
            self.collect(aligned);
        }
    }

    // ========================================================================
    // Typed Heap Object Allocators
    // ========================================================================

    /// Allocates a new `InstanceObject` for `class` with all slots initialized to `null`.
    ///
    /// # Safety
    /// `class` must be a valid pointer to a [`ClassObject`].
    pub unsafe fn alloc_instance(&mut self, mut class: *const ClassObject) -> Value {
        let mut class_word = class as usize;
        let slot_count = unsafe { (*class).slot_count() };
        let is_panic = unsafe { (*class).is_panic != 0 };
        let has_cleanup = unsafe { (*class).has_cleanup != 0 };
        let size = InstanceObject::alloc_size(slot_count);

        unsafe { self.push_external_word_root(&raw mut class_word) };
        let raw = self.alloc_raw(size);
        self.pop_external_root();
        class = class_word as *const ClassObject;

        let obj = raw.cast::<InstanceObject>();
        let mut hdr = ObjectHeader::new(tag::INSTANCE);
        if is_panic {
            hdr = hdr.with_panic();
        }
        unsafe {
            (*obj).header = hdr;
            (*obj).class = class;
            let slots = InstanceObject::slots_ptr(obj);
            for i in 0..slot_count {
                *slots.add(i) = Value::NULL;
            }
        }
        if has_cleanup {
            self.runtime.heap.register_cleanup_instance(obj);
        }
        Value::from_object_header(hdr, raw)
    }

    /// Allocates an immutable UTF-8 string copying `s`.
    ///
    /// Strings with `byte_len >= 4 KiB` (`EXTERNAL_STRING_THRESHOLD`) are stored
    /// in a non-moving [`ExternalStringObject`] backed by `Arc<[u8]>` so large
    /// strings are never copied across Cheney semi-spaces.
    pub fn alloc_string(&mut self, s: &str) -> Value {
        let bytes = s.as_bytes();
        if bytes.len() >= EXTERNAL_STRING_THRESHOLD {
            let arc: Arc<[u8]> = Arc::from(bytes);
            return self.alloc_external_string_from_arc(arc);
        }
        self.alloc_inline_string(bytes)
    }

    /// Always allocates an inline [`StringObject`] (`tag::STRING`) copying `bytes`.
    pub fn alloc_inline_string(&mut self, bytes: &[u8]) -> Value {
        let size = StringObject::alloc_size(bytes.len());
        let raw = self.alloc_raw(size);
        let obj = raw.cast::<StringObject>();
        let hdr = ObjectHeader::new(tag::STRING);
        unsafe {
            (*obj).header = hdr;
            (*obj).byte_len = bytes.len();
            if !bytes.is_empty() {
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    StringObject::data_ptr_mut(obj),
                    bytes.len(),
                );
            }
        }
        Value::ptr(tag::STRING, raw)
    }

    /// Allocates a non-moving [`ExternalStringObject`] (`tag::EXTERNAL_STRING`)
    /// wrapping an existing UTF-8 `Arc<[u8]>` with zero byte copying.
    pub fn alloc_external_string_from_arc(&mut self, arc: Arc<[u8]>) -> Value {
        let byte_len = arc.len();
        let raw = self.alloc_raw(EXTERNAL_STRING_SIZE);
        let obj = raw.cast::<ExternalStringObject>();
        if byte_len == 0 {
            unsafe {
                (*obj).header = ObjectHeader::new(tag::EXTERNAL_STRING);
                (*obj).byte_len = 0;
                (*obj).data_ptr = ptr::null();
                (*obj).backing = ptr::null();
            }
            return Value::ptr(tag::EXTERNAL_STRING, raw);
        }
        let data_ptr = arc.as_ptr();
        let backing = box_arc_bytes_backing(arc);
        unsafe {
            (*obj).header = ObjectHeader::new(tag::EXTERNAL_STRING);
            (*obj).byte_len = byte_len;
            (*obj).data_ptr = data_ptr;
            (*obj).backing = backing;
        }
        self.runtime.heap.register_external_string(obj, byte_len);
        Value::ptr(tag::EXTERNAL_STRING, raw)
    }

    /// Allocates a `StringSliceObject` referencing `[byte_offset .. byte_offset + byte_len]`
    /// inside an inline `parent` [`StringObject`].
    ///
    /// # Safety
    /// `parent` must point to a valid [`StringObject`], and the byte range must be valid UTF-8.
    pub unsafe fn alloc_string_slice(
        &mut self,
        parent: *mut StringObject,
        byte_offset: usize,
        byte_len: usize,
    ) -> Value {
        let mut parent_word = parent as usize;
        unsafe { self.push_external_word_root(&raw mut parent_word) };
        let raw = self.alloc_raw(STRING_SLICE_SIZE);
        self.pop_external_root();

        let obj = raw.cast::<StringSliceObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::STRING_SLICE);
            (*obj).parent = parent_word as *mut StringObject;
            (*obj).byte_offset = byte_offset;
            (*obj).byte_len = byte_len;
        }
        Value::ptr(tag::STRING_SLICE, raw)
    }

    /// Allocates a backing [`ArrayStorageObject`] with capacity `cap` (slots initialized to `null`).
    pub fn alloc_array_storage(&mut self, cap: usize) -> *mut ArrayStorageObject {
        let size = ArrayStorageObject::alloc_size(cap);
        let raw = self.alloc_raw(size);
        let storage = raw.cast::<ArrayStorageObject>();
        unsafe {
            (*storage).header = ObjectHeader::new(tag::ARRAY_STORAGE);
            (*storage).cap = cap;
        }
        storage
    }

    /// Allocates an empty [`ArrayObject`] with initial capacity `initial_cap`.
    pub fn alloc_array(&mut self, initial_cap: usize, elem_ty: *const TypeObject) -> Value {
        let mut ty_word = elem_ty as usize;
        unsafe { self.push_external_word_root(&raw mut ty_word) };

        let storage = if initial_cap > 0 {
            self.alloc_array_storage(initial_cap)
        } else {
            ptr::null_mut()
        };
        let mut storage_word = storage as usize;
        unsafe { self.push_external_word_root(&raw mut storage_word) };

        let raw = self.alloc_raw(ARRAY_SIZE);
        self.pop_external_root(); // storage_word
        self.pop_external_root(); // ty_word

        let arr = raw.cast::<ArrayObject>();
        unsafe {
            (*arr).header = ObjectHeader::new(tag::ARRAY);
            (*arr).elem_ty = ty_word as *const TypeObject;
            (*arr).len = 0;
            (*arr).storage = storage_word as *mut ArrayStorageObject;
        }
        Value::ptr(tag::ARRAY, raw)
    }

    /// Allocates a [`MapEntriesObject`] with capacity `cap`.
    pub fn alloc_map_entries(&mut self, cap: usize) -> *mut MapEntriesObject {
        let size = MapEntriesObject::alloc_size(cap);
        let raw = self.alloc_raw(size);
        let entries = raw.cast::<MapEntriesObject>();
        unsafe {
            (*entries).header = ObjectHeader::new(tag::MAP_ENTRIES);
            (*entries).cap = cap;
            let data = MapEntriesObject::entries_ptr(entries);
            for i in 0..cap {
                *data.add(i) = MapEntry::default();
            }
        }
        entries
    }

    /// Allocates a [`MapIndexObject`] with `bucket_count` buckets (`0` or a power of two `>= 2`),
    /// initialized to [`MAP_BUCKET_EMPTY`].
    pub fn alloc_map_index(&mut self, bucket_count: usize) -> *mut MapIndexObject {
        let normalized = if bucket_count == 0 {
            0
        } else {
            bucket_count.max(2).next_power_of_two()
        };
        let size = MapIndexObject::alloc_size(normalized);
        let raw = self.alloc_raw(size);
        let idx = raw.cast::<MapIndexObject>();
        unsafe {
            (*idx).header = ObjectHeader::new(tag::MAP_INDEX);
            (*idx).bucket_count = normalized;
            let buckets = MapIndexObject::buckets_ptr(idx);
            for i in 0..normalized {
                *buckets.add(i) = MAP_BUCKET_EMPTY;
            }
        }
        idx
    }

    /// Allocates an empty [`MapObject`] with initial entry capacity `initial_cap`.
    pub fn alloc_map(
        &mut self,
        initial_cap: usize,
        key_ty: *const TypeObject,
        val_ty: *const TypeObject,
    ) -> Value {
        let mut key_ty_word = key_ty as usize;
        let mut val_ty_word = val_ty as usize;
        unsafe {
            self.push_external_word_root(&raw mut key_ty_word);
            self.push_external_word_root(&raw mut val_ty_word);
        }

        let (cap, entries, index) = if initial_cap > 0 {
            let cap = initial_cap.next_power_of_two().max(4);
            let entries = self.alloc_map_entries(cap);
            let mut entries_word = entries as usize;
            unsafe { self.push_external_word_root(&raw mut entries_word) };
            let bucket_count = (cap * 2).next_power_of_two();
            let index = self.alloc_map_index(bucket_count);
            self.pop_external_root();
            (cap, entries_word as *mut MapEntriesObject, index)
        } else {
            (0, ptr::null_mut(), ptr::null_mut())
        };

        let mut entries_word = entries as usize;
        let mut index_word = index as usize;
        unsafe {
            self.push_external_word_root(&raw mut entries_word);
            self.push_external_word_root(&raw mut index_word);
        }

        let raw = self.alloc_raw(MAP_SIZE);

        self.pop_external_root(); // index_word
        self.pop_external_root(); // entries_word
        self.pop_external_root(); // val_ty_word
        self.pop_external_root(); // key_ty_word

        let map = raw.cast::<MapObject>();
        unsafe {
            (*map).header = ObjectHeader::new(tag::MAP);
            (*map).len = 0;
            (*map).used = 0;
            (*map).cap = cap;
            (*map).key_ty = key_ty_word as *const TypeObject;
            (*map).val_ty = val_ty_word as *const TypeObject;
            (*map).entries = entries_word as *mut MapEntriesObject;
            (*map).index = index_word as *mut MapIndexObject;
        }
        Value::ptr(tag::MAP, raw)
    }

    /// Allocates a non-moving fixed-length [`BytesObject`] (`uint8array`) copying `data`
    /// into an off-heap `Arc<[u8]>`.
    pub fn alloc_bytes(&mut self, data: &[u8]) -> Value {
        if data.is_empty() {
            let raw = self.alloc_raw(BYTES_SIZE);
            let obj = raw.cast::<BytesObject>();
            unsafe {
                (*obj).header = ObjectHeader::new(tag::BYTES);
                (*obj).len = 0;
                (*obj).data_ptr = ptr::null_mut();
                (*obj).backing = ptr::null();
            }
            return Value::ptr(tag::BYTES, raw);
        }
        let arc: Arc<[u8]> = Arc::from(data);
        self.alloc_bytes_from_arc(arc)
    }

    /// Allocates a non-moving fixed-length [`BytesObject`] wrapping an existing
    /// `Arc<[u8]>` with zero byte copying.
    pub fn alloc_bytes_from_arc(&mut self, arc: Arc<[u8]>) -> Value {
        let len = arc.len();
        let raw = self.alloc_raw(BYTES_SIZE);
        let obj = raw.cast::<BytesObject>();
        if len == 0 {
            unsafe {
                (*obj).header = ObjectHeader::new(tag::BYTES);
                (*obj).len = 0;
                (*obj).data_ptr = ptr::null_mut();
                (*obj).backing = ptr::null();
            }
            return Value::ptr(tag::BYTES, raw);
        }
        let data_ptr = arc.as_ptr().cast_mut();
        let backing = box_arc_bytes_backing(arc);
        unsafe {
            (*obj).header = ObjectHeader::new(tag::BYTES);
            (*obj).len = len;
            (*obj).data_ptr = data_ptr;
            (*obj).backing = backing;
        }
        self.runtime.heap.register_external_bytes(obj, len);
        Value::ptr(tag::BYTES, raw)
    }

    /// Allocates a [`TupleObject`] containing `elems` (rooted across allocation).
    pub fn alloc_tuple(&mut self, elems: &[Value]) -> Value {
        let mark = self.root_mark();
        for &e in elems {
            self.push_root(e);
        }
        let raw = self.alloc_raw(TupleObject::alloc_size(elems.len()));
        let tup = raw.cast::<TupleObject>();
        unsafe {
            (*tup).header = ObjectHeader::new(tag::TUPLE);
            (*tup).len = elems.len();
            let slots = TupleObject::slots_ptr(tup);
            for i in 0..elems.len() {
                *slots.add(i) = self.get_root(mark + i);
            }
        }
        self.pop_roots_to(mark);
        Value::ptr(tag::TUPLE, raw)
    }

    /// Allocates a [`ClosureObject`] capturing `captures` (rooted across allocation).
    pub fn alloc_closure(
        &mut self,
        fn_ptr: *const u8,
        frame_ptr: *const u8,
        layout_id: u32,
        captures: &[Value],
    ) -> Value {
        let mark = self.root_mark();
        for &c in captures {
            self.push_root(c);
        }
        let raw = self.alloc_raw(ClosureObject::alloc_size(captures.len()));
        let clo = raw.cast::<ClosureObject>();
        let hdr = ObjectHeader::with_payload(tag::CLOSURE, layout_id);
        unsafe {
            (*clo).header = hdr;
            (*clo).fn_ptr = fn_ptr;
            (*clo).frame_ptr = frame_ptr;
            (*clo).capture_count = captures.len();
            let dst = ClosureObject::captures_ptr(clo);
            for i in 0..captures.len() {
                *dst.add(i) = self.get_root(mark + i);
            }
        }
        self.pop_roots_to(mark);
        Value::from_object_header(hdr, raw)
    }

    /// Allocates a [`CellObject`] initialized with `initial` (rooted across allocation).
    pub fn alloc_cell(&mut self, initial: Value) -> Value {
        let mark = self.root_mark();
        let idx = self.push_root(initial);
        let raw = self.alloc_raw(CELL_SIZE);
        let val = self.get_root(idx);
        self.pop_roots_to(mark);

        let cell = raw.cast::<CellObject>();
        unsafe {
            (*cell).header = ObjectHeader::new(tag::CELL);
            (*cell).value = val;
        }
        Value::ptr(tag::CELL, raw)
    }

    /// Allocates a [`BoundMethodObject`] binding `receiver` (rooted across allocation).
    pub fn alloc_bound_method(
        &mut self,
        fn_ptr: *const u8,
        layout_id: u32,
        receiver: Value,
    ) -> Value {
        let mark = self.root_mark();
        let idx = self.push_root(receiver);
        let raw = self.alloc_raw(BOUND_METHOD_SIZE);
        let recv = self.get_root(idx);
        self.pop_roots_to(mark);

        let bm = raw.cast::<BoundMethodObject>();
        let hdr = ObjectHeader::with_payload(tag::BOUND_METHOD, layout_id);
        unsafe {
            (*bm).header = hdr;
            (*bm).fn_ptr = fn_ptr;
            (*bm).receiver = recv;
        }
        Value::from_object_header(hdr, raw)
    }

    /// Watches the settled future `future` (see `Heap::watch_future`). Does not
    /// allocate.
    pub fn watch_future(
        &self,
        future: Value,
        on_unobserved: unsafe extern "C" fn(*mut c_void),
        on_observed: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        debug_assert_eq!(future.type_id(), tag::FUTURE);
        self.runtime.heap.watch_future(
            future.as_ptr_unchecked().cast(),
            on_unobserved,
            on_observed,
            data,
        );
    }

    /// Allocates an [`OwnedObject`] tracked for finalization when unreachable.
    pub fn alloc_owned(
        &mut self,
        data: *mut c_void,
        drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> Value {
        let raw = self.alloc_raw(OWNED_SIZE);
        let obj = raw.cast::<OwnedObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::OWNED);
            (*obj).drop_fn = drop_fn;
            (*obj).data = data;
        }
        self.runtime.heap.register_owned(obj);
        Value::ptr(tag::OWNED, raw)
    }

    /// Allocates a [`FutureObject`] in `FUTURE_PENDING` state associated with `task_handle`.
    pub fn alloc_future(&mut self, task_handle: usize) -> Value {
        let raw = self.alloc_raw(FUTURE_SIZE);
        let obj = raw.cast::<FutureObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::FUTURE);
            (*obj).state.store(FUTURE_PENDING, Ordering::Relaxed);
            (*obj).value = Value::NULL;
            (*obj).context = Value::NULL;
            (*obj).waiters.store(0, Ordering::Relaxed);
            (*obj).task_ptr.store(task_handle, Ordering::Relaxed);
        }
        Value::ptr(tag::FUTURE, raw)
    }

    /// Allocates a [`BigintObject`] from a sign flag (`negative`) and little-endian
    /// magnitude `limbs` (canonicalized by stripping leading zero limbs).
    pub fn alloc_bigint(&mut self, negative: bool, limbs: &[u64]) -> Value {
        let mut trimmed_len = limbs.len();
        while trimmed_len > 0 && limbs[trimmed_len - 1] == 0 {
            trimmed_len -= 1;
        }
        let is_neg = negative && trimmed_len > 0;
        let size = BigintObject::alloc_size(trimmed_len);
        let raw = self.alloc_raw(size);
        let obj = raw.cast::<BigintObject>();
        let hdr = ObjectHeader::with_payload(tag::BIGINT, u32::from(is_neg));
        unsafe {
            (*obj).header = hdr;
            (*obj).limb_count = trimmed_len as u64;
            if trimmed_len > 0 {
                ptr::copy_nonoverlapping(
                    limbs.as_ptr(),
                    BigintObject::limbs_ptr_mut(obj),
                    trimmed_len,
                );
            }
        }
        Value::ptr(tag::BIGINT, raw)
    }

    /// Allocates a [`BigintObject`] representing a signed `i128`.
    pub fn alloc_bigint_i128(&mut self, v: i128) -> Value {
        if v == 0 {
            return self.alloc_bigint(false, &[]);
        }
        let neg = v < 0;
        let mag = v.unsigned_abs();
        #[allow(clippy::cast_possible_truncation)]
        let lo = mag as u64;
        let hi = (mag >> 64) as u64;
        if hi == 0 {
            self.alloc_bigint(neg, &[lo])
        } else {
            self.alloc_bigint(neg, &[lo, hi])
        }
    }

    /// Runs cleanup hooks for all remaining live cleanup-registered instances,
    /// rooting all remaining instances across hooks so a GC triggered by one
    /// hook relocates subsequent instances cleanly.
    pub fn run_shutdown_cleanups(&mut self) {
        let cleanups = {
            let mut guard = self.runtime.heap.cleanup_instances.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if cleanups.is_empty() {
            return;
        }
        let mark = self.root_mark();
        let mut rooted: Vec<usize> = Vec::with_capacity(cleanups.len());
        for crate::heap::SendPtr(inst_ptr) in cleanups {
            if !inst_ptr.is_null() {
                let r_idx = self.push_root(Value::ptr(tag::INSTANCE, inst_ptr.cast::<u8>()));
                rooted.push(r_idx);
            }
        }
        for r_idx in rooted {
            let inst_ptr = self
                .get_root(r_idx)
                .as_ptr_unchecked()
                .cast::<InstanceObject>();
            let cleanup_fn = unsafe {
                let class = (*inst_ptr).class;
                if class.is_null() {
                    None
                } else {
                    (*class).cleanup_fn
                }
            };
            if let Some(f) = cleanup_fn {
                let w_ptr = ptr::from_mut(self).cast::<c_void>();
                unsafe { f(w_ptr, inst_ptr.cast::<u8>()) };
            }
        }
        self.pop_roots_to(mark);
    }
}

impl Drop for OSWorker {
    fn drop(&mut self) {
        // If this worker is the sole remaining owner of `Runtime`, drain remaining
        // instance cleanup hooks while `self` and the active semi-space are valid.
        if Arc::strong_count(&self.runtime) == 1 {
            self.run_shutdown_cleanups();
        }
        let self_ptr = ptr::from_mut(self);
        self.runtime.safepoint.unregister_worker(self_ptr);
    }
}
