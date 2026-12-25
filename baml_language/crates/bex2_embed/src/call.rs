//! Engine lifetime, zero-Rust-frame concurrent root calls (`spawn_root_call`),
//! worker-0 serving loop (`serve`), and extra STW GC root registrations.

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bex2_abi::{OSWorker, Runtime};
pub use bex2_abi::{ProgramInitFn, TrampolineFn, UnwindTable};
use bex2_heap::{RootVisitor, StackMaps};
use bex2_heap_types::Value;
use bex2_scheduler::Scheduler;
pub use bex2_scheduler::{BootSlots, RootCallEnd, TaskFailedHook};

use crate::{heap::Worker, sysops::HostSysops, task::CallHandle};

/// Linker tables of a compiled BAML program passed to [`Engine::start`].
pub struct ProgramTables {
    /// Pointer to the compiled stack-maps blob emitted by `baml_cranelift`
    /// (`__baml_stack_maps`), or null when empty.
    pub stack_maps: *const usize,
    /// Compiled exception unwind table (or null when empty).
    pub unwind_table: *const UnwindTable,
    /// Optional static `baml_program_init` function.
    pub init: Option<ProgramInitFn>,
    /// Number of static program global slots.
    pub global_count: usize,
    /// Optional host sysops configuration (defaults to `NativeFull`).
    pub sysops: HostSysops,
}

// SAFETY: `stack_maps`, `unwind_table`, and `init` point to immutable static
// program rodata / code valid for the lifetime of the loaded library.
unsafe impl Send for ProgramTables {}
unsafe impl Sync for ProgramTables {}

/// One concurrent call submitted from outside the scheduler via
/// [`Engine::spawn_root_call`].
///
/// Both hooks run on a scheduler worker on `OSWorker.scheduler_sp` (never on
/// `BexTaskStack`, and never parking). Only host bytes cross threads inside
/// `Self`.
pub trait RootCall: Send + 'static {
    /// Runs at most once before the task's first `enter_task`. Decodes
    /// arguments and type arguments into GC-rooted `boot` slots and returns
    /// the compiled [`TrampolineFn`] entry, or `None` to end the call without
    /// running BAML (`complete` receives [`RootCallEnd::NotStarted`]).
    fn prepare(&mut self, w: &mut Worker<'_>, boot: &mut BootSlots<'_>) -> Option<TrampolineFn>;

    /// Runs once after the task finishes (or is cancelled before start), on
    /// the worker the task ended on.
    fn complete(self: Box<Self>, w: &mut Worker<'_>, end: RootCallEnd);
}

struct RootCallAdapter(Box<dyn RootCall>);

impl bex2_scheduler::RootCall for RootCallAdapter {
    fn prepare(&mut self, worker: &mut OSWorker, boot: &mut BootSlots<'_>) -> Option<TrampolineFn> {
        let mut w = Worker::new(worker);
        self.0.prepare(&mut w, boot)
    }

    fn complete(self: Box<Self>, worker: &mut OSWorker, end: RootCallEnd) {
        let mut w = Worker::new(worker);
        self.0.complete(&mut w, end);
    }
}

/// Callback visiting embedder-owned GC root slots during Stop-The-World GC.
pub type RootVisitorFn = unsafe fn(ctx: *const c_void, visit: &mut dyn FnMut(*mut Value));

struct ExtraVisitorTrampoline {
    cb: RootVisitorFn,
    ctx: *const c_void,
}

// SAFETY: Synchronized by the STW safepoint coordinator; `ctx` obeys the caller's
// `register_roots` safety contract.
unsafe impl Send for ExtraVisitorTrampoline {}
unsafe impl Sync for ExtraVisitorTrampoline {}

unsafe fn trampoline_visit(ctx: *const c_void, visitor: &mut dyn RootVisitor) {
    let state = unsafe { &*ctx.cast::<ExtraVisitorTrampoline>() };
    let mut visit_slot = |slot: *mut Value| {
        unsafe { visitor.visit_value(slot, false) };
    };
    unsafe { (state.cb)(state.ctx, &mut visit_slot) };
}

/// Guard keeping an extra STW GC root visitor registered until dropped.
pub struct RootsRegistration {
    runtime: Arc<Runtime>,
    state: *mut ExtraVisitorTrampoline,
}

// SAFETY: `state` is heap-allocated and removed under the safepoint coordinator's lock on Drop.
unsafe impl Send for RootsRegistration {}
unsafe impl Sync for RootsRegistration {}

impl Drop for RootsRegistration {
    fn drop(&mut self) {
        bex2_scheduler::with_worker_in_native_if_running(&self.runtime.safepoint, || {
            self.runtime
                .safepoint
                .remove_extra_root_visitor(trampoline_visit, self.state.cast::<c_void>());
        });
        // SAFETY: Removed from safepoint coordinator; no concurrent STW GC can call it.
        unsafe { drop(Box::from_raw(self.state)) };
    }
}

static NEXT_ENGINE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Embedded `bex2` runtime + M:N scheduler instance.
pub struct Engine {
    id: u64,
    runtime: Arc<Runtime>,
    scheduler: Arc<Scheduler>,
    sysops: HostSysops,
    shutdown_started: AtomicBool,
}

impl Engine {
    /// Initializes a new [`Runtime`] and [`Scheduler`], installs `tables.sysops`,
    /// and runs optional static `baml_program_init` on a zero-Rust-frame root task.
    ///
    /// Returns an `Err(message)` if `stack_maps` decoding fails or static
    /// program initialization throws an exception (never aborts).
    ///
    /// # Safety
    /// All non-null raw pointers in `tables` (`stack_maps`, `unwind_table`, `init`)
    /// must point to valid static tables/functions emitted by `baml_cranelift` that
    /// remain valid for the lifetime of the returned [`Engine`].
    #[allow(clippy::needless_pass_by_value)]
    pub unsafe fn start(tables: ProgramTables, workers: usize) -> Result<Arc<Self>, String> {
        tables.sysops.apply();
        let stack_maps = if tables.stack_maps.is_null() {
            StackMaps::default()
        } else {
            // SAFETY: Caller guarantees `tables.stack_maps` points to a valid
            // static stack-map table emitted by `baml_cranelift`.
            unsafe { StackMaps::decode(tables.stack_maps) }
        };
        let runtime = Runtime::new(tables.global_count, stack_maps, tables.unwind_table);
        let scheduler = if workers == 0 {
            Scheduler::new(Arc::clone(&runtime))
        } else {
            Scheduler::with_worker_count(Arc::clone(&runtime), workers)
        };

        if let Some(init_fn) = tables.init {
            let mut init_worker = OSWorker::new(Arc::clone(&runtime));
            // SAFETY: `init_fn` is a valid static `ProgramInitFn` from `tables`.
            unsafe { scheduler.run_program_init_once(&mut init_worker, init_fn) };
            if let Some((exc, _ctx)) = init_worker.take_exception() {
                let msg =
                    unsafe { bex2_runtime::ops::format_value_to_string(&mut init_worker, exc) }
                        .unwrap_or_else(|| "program initialization threw an exception".to_owned());
                scheduler.shutdown_background_workers(&mut init_worker);
                return Err(msg);
            }
        }

        Ok(Arc::new(Self {
            id: NEXT_ENGINE_ID.fetch_add(1, Ordering::Relaxed),
            runtime,
            scheduler,
            sysops: tables.sysops,
            shutdown_started: AtomicBool::new(false),
        }))
    }

    /// Monotonic process-unique identifier for validating [`CallHandle`] ownership.
    pub(crate) const fn id(&self) -> u64 {
        self.id
    }

    /// Returns the [`HostSysops`] configuration installed on this engine.
    #[must_use]
    pub const fn sysops(&self) -> &HostSysops {
        &self.sysops
    }

    /// Runs worker slot `0` serving concurrent calls until [`Self::shutdown`]
    /// is called, then cleanly stops and joins all background workers.
    ///
    /// Intended to be called once on the library's dedicated driver thread.
    pub fn serve(&self) {
        #[cfg(unix)]
        let _alt_stack = bex2_scheduler::os_thread::install_thread_alt_stack();
        let mut worker = OSWorker::new(Arc::clone(&self.runtime));
        self.scheduler.serve(&mut worker);
    }

    /// Signals the serving loop and all background workers to stop. Idempotent.
    ///
    /// Call from any non-worker thread. After [`Self::serve`] returns, call
    /// [`Self::drop_pending_calls`] if you need unfinished [`RootCall`] boxes
    /// dropped before the last `Arc<Engine>` is released.
    pub fn shutdown(&self) {
        if !self.shutdown_started.swap(true, Ordering::SeqCst) {
            self.scheduler.request_shutdown();
        }
    }

    /// Drops any unfinished [`RootCall`] boxes still stored in scheduler slots
    /// after [`Self::serve`] has returned and all workers have exited.
    ///
    /// # Safety
    /// Must only be called after [`Self::serve`] has returned (no worker threads
    /// running).
    pub unsafe fn drop_pending_calls(&self) {
        unsafe { self.scheduler.drop_pending_root_calls() };
    }

    /// Spawns a zero-Rust-frame concurrent root call from any thread.
    pub fn spawn_root_call(&self, call: Box<dyn RootCall>, embedder_word: u64) -> CallHandle {
        let task_ref = self
            .scheduler
            .spawn_root_call(Box::new(RootCallAdapter(call)), embedder_word);
        CallHandle::from_task_ref(self.id, task_ref)
    }

    /// Sets (or clears) the hook invoked when a spawned task under an embedder
    /// root call fails with an uncaught error.
    ///
    /// # Safety
    /// See [`Scheduler::set_task_failed_hook`].
    pub unsafe fn set_task_failed_hook(&self, hook: Option<(TaskFailedHook, *const c_void)>) {
        unsafe { self.scheduler.set_task_failed_hook(hook) };
    }

    /// Registers an extra Stop-The-World GC root visitor until the returned
    /// [`RootsRegistration`] guard is dropped.
    ///
    /// # Safety
    /// `ctx` must remain valid and thread-safe for STW reads until the returned
    /// guard is dropped. No mutator may allocate or reach a safepoint while
    /// holding a lock that `visit` acquires.
    pub unsafe fn register_roots(
        &self,
        visit: RootVisitorFn,
        ctx: *const c_void,
    ) -> RootsRegistration {
        let state = Box::into_raw(Box::new(ExtraVisitorTrampoline { cb: visit, ctx }));
        bex2_scheduler::with_worker_in_native_if_running(&self.runtime.safepoint, || unsafe {
            self.runtime
                .safepoint
                .add_extra_root_visitor(trampoline_visit, state.cast::<c_void>());
        });
        RootsRegistration {
            runtime: Arc::clone(&self.runtime),
            state,
        }
    }

    /// Returns a handle to the underlying [`Runtime`] (crate-internal).
    pub(crate) fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }

    /// Returns a handle to the underlying [`Scheduler`] (crate-internal).
    pub(crate) fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    /// Helper for creating a fresh [`OSWorker`] attached to this engine
    /// (for non-serving single-threaded tests or teardown helpers).
    ///
    /// Detached workers are not registered in `ACTIVE_OS_WORKER`; callers must
    /// enter `in_native` / `enter_idle` (or wrap with
    /// [`bex2_scheduler::with_active_os_worker`]) before calling
    /// [`Self::register_roots`] or dropping a [`RootsRegistration`] while other
    /// mutators can trigger STW GC.
    #[must_use]
    pub fn new_detached_worker(&self) -> Box<OSWorker> {
        OSWorker::new(Arc::clone(&self.runtime))
    }

    /// Shuts down background workers using `worker` (when not using [`Self::serve`]).
    pub fn shutdown_with_worker(&self, worker: &mut OSWorker) {
        self.shutdown_started.store(true, Ordering::SeqCst);
        self.scheduler.shutdown_background_workers(worker);
    }

    /// Executes `f` with a [`Worker`] borrow on a temporary mutator (useful for
    /// one-time startup inspection like interning types).
    ///
    /// If called while an outer worker is active on this OS thread, the outer
    /// worker is suspended in `IN_NATIVE` for the full lifetime (registration,
    /// execution, and teardown) of the temporary worker so nested GC never
    /// deadlocks. Callers nesting inside an active worker must root any outer
    /// [`Value`]s kept across this call, since moving
    /// GC can run while the outer worker is suspended.
    pub fn with_startup_worker<R>(&self, f: impl FnOnce(&mut Worker<'_>) -> R) -> R {
        bex2_scheduler::with_worker_in_native_if_running(&self.runtime.safepoint, || {
            let mut os_worker = OSWorker::new(Arc::clone(&self.runtime));
            let worker_ptr: *mut OSWorker = &raw mut *os_worker;
            bex2_scheduler::with_active_os_worker(&os_worker, || {
                // SAFETY: Exclusive access to `os_worker` for the duration of `f`.
                let mut w = Worker::new(unsafe { &mut *worker_ptr });
                f(&mut w)
            })
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
        let mut dummy = OSWorker::new(Arc::clone(&self.runtime));
        self.scheduler.shutdown_background_workers(&mut dummy);
        // SAFETY: All workers have joined above.
        unsafe { self.scheduler.drop_pending_root_calls() };
        let _ = ptr::null::<u8>();
    }
}
