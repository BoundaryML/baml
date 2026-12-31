//! Embedding API of the stackless execution model.
//!
//! This is the Rust side of the wasm module's host exports (the C exports in
//! `bex2_wasm` wrap it). An embedder:
//!
//! 1. Calls [`init`] once with an [`EmbedConfig`] (heap size, task stack size,
//!    clock, output writer, preemption settings).
//! 2. Registers one compiled program with [`Embedding::register_program`]. That
//!    creates the runtime, the single worker (in [`BAML_WASM_WORKER`]), and the
//!    scheduler, registers the module's site table, and starts static program
//!    initialization as a root task.
//! 3. Starts exported functions with [`Embedding::start_call_json`],
//!    [`Embedding::start_call_cli`], or [`Embedding::start_packed`], and runs the
//!    driver with [`Embedding::run_or_stop`] until [`Embedding::call_outcome`]
//!    is no longer pending. `run_or_stop` never blocks: when nothing is ready it
//!    returns the next timer deadline, and the host calls it again then (or
//!    when it delivers an I/O completion).
//!
//! A call starts once static program initialization (`$init`) has finished. What
//! it does is in [`crate::call`], which packed native executables run too.

use std::{
    cell::UnsafeCell,
    collections::HashMap,
    mem::MaybeUninit,
    pin::Pin,
    ptr,
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use bex2_abi::{
    ExportTable, ExportedFunc, OSWorker, PackDispatch, ProgramInitFn, Runtime, StaticRuntimeTables,
    TrampolineFn,
};
use bex2_heap::{MonotonicClockFn, SiteTableError, StackMaps};
use bex2_heap_types::usize_from_u64;
use bex2_scheduler::{DriverStatus, Scheduler, StacklessConfig, monotonic_now_ns};

#[cfg(target_family = "wasm")]
pub use crate::call::install_full_codec;
use crate::{
    call::{ArgInput, Machine, Request, cli_inputs},
    cli_args::{exported_params, param_name},
    native_abi::baml_rt_init_static_metadata,
    ops::raw_str,
    output::{OutputWriterFn, set_output_writer},
};
pub use crate::{
    call::{CallResult, Failure, FailureKind, ResultFormat},
    json::JsonNode,
    json_encode::write_escaped_str,
    json_text::parse_json,
};

// ============================================================================
// The single worker
// ============================================================================

/// Storage for the stackless runtime's one worker.
///
/// Compiled wasm code reads the worker's address from `BAML_WASM_WORKER`
/// (resolved directly by `wasm-ld` under Option A linking). The worker is built
/// in place by [`Embedding::register_program`] ([`OSWorker::init_in_place`])
/// because it registers its own address with the safepoint coordinator and so
/// cannot be const-initialized or moved.
#[repr(transparent)]
pub struct WorkerCell(UnsafeCell<MaybeUninit<OSWorker>>);

// SAFETY: the stackless runtime has exactly one thread of execution.
unsafe impl Sync for WorkerCell {}

impl WorkerCell {
    /// Address of the (possibly uninitialized) worker.
    pub const fn as_ptr(&self) -> *mut OSWorker {
        self.0.get().cast::<OSWorker>()
    }
}

/// The stackless runtime's worker. See [`WorkerCell`].
#[unsafe(no_mangle)]
pub static BAML_WASM_WORKER: WorkerCell = WorkerCell(UnsafeCell::new(MaybeUninit::uninit()));

// ============================================================================
// Configuration
// ============================================================================

/// Settings for [`init`].
#[derive(Clone, Copy, Default)]
pub struct EmbedConfig {
    /// Initial size of each heap semi-space, in bytes (`0` for the default).
    pub initial_heap_size: usize,
    /// Preemption fuel, time slice, and task stack size.
    pub stackless: StacklessConfig,
    /// Monotonic clock in nanoseconds; required on wasm, which has no clock of
    /// its own.
    pub clock: Option<MonotonicClockFn>,
    /// Receives everything the program prints; `None` writes to the process's
    /// stdout and stderr.
    pub output: Option<OutputWriterFn>,
    /// Collect at every allocation (the `BAML_GC_STRESS` mode of native
    /// builds, which read it from the environment).
    pub gc_stress: bool,
    /// Unified host system-operation policy table (shared with native `bex2_embed`).
    pub sysops: bex2_abi::SysopPolicyTable,
}

static CONFIG: Mutex<Option<EmbedConfig>> = Mutex::new(None);
static ARGV: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Applies `config` for the process. Call before [`Embedding::register_program`].
pub fn init(config: &EmbedConfig) {
    config.stackless.apply();
    if let Some(clock) = config.clock {
        bex2_heap::set_monotonic_clock(clock);
    }
    set_output_writer(config.output);
    bex2_abi::set_active_sysop_policy(config.sysops);
    *CONFIG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(*config);
}

/// Sets what `baml.sys.args` returns (the stackless model has no process argv).
pub fn set_argv(args: Vec<String>) {
    *ARGV
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = args;
}

/// The program arguments set with [`set_argv`].
pub fn argv_snapshot() -> Vec<String> {
    ARGV.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

// ============================================================================
// Program registration
// ============================================================================

/// Static metadata of a compiled module, materialized by
/// [`Embedding::register_program`] with `baml_rt_init_static_metadata` before
/// program initialization starts.
#[derive(Clone, Copy)]
pub struct StaticMetadataDesc {
    /// Borsh-encoded `StaticProgramMetadata`.
    pub meta_ptr: *const u8,
    /// Its length in bytes.
    pub meta_len: usize,
    /// The function pointers the metadata refers to by index.
    pub fn_ptrs: &'static [*const u8],
    /// The module's `StaticRuntimeTables`, which materialization fills in.
    pub tables: *const StaticRuntimeTables,
}

/// What [`Embedding::register_program`] needs from a compiled module.
#[derive(Clone, Copy)]
pub struct ProgramDesc {
    /// The export table of the module.
    pub export_table: *const ExportTable,
    /// Static metadata to materialize before initialization, if any.
    pub static_metadata: Option<StaticMetadataDesc>,
    /// `baml_program_init`, if the program has one.
    pub init_fn: Option<ProgramInitFn>,
    /// The program's init trampoline, if it has one (used instead of
    /// `init_fn`, which must then be `None`).
    pub init_trampoline: Option<TrampolineFn>,
    /// Number of program global slots.
    pub global_count: usize,
    /// The module's site table (see `bex2_heap_types::site_table`).
    pub site_table: *const u32,
    /// Global id of the module's first site (at least 1).
    pub site_base: u32,
}

impl Default for ProgramDesc {
    /// A program with no exports, sites, metadata, or initialization.
    fn default() -> Self {
        Self {
            export_table: ptr::null(),
            static_metadata: None,
            init_fn: None,
            init_trampoline: None,
            global_count: 0,
            site_table: ptr::null(),
            site_base: 1,
        }
    }
}

/// Errors from the embedding API.
#[derive(Debug, thiserror::Error)]
pub enum EmbedError {
    /// A program is already registered in this process.
    #[error("a program is already registered")]
    AlreadyRegistered,
    /// The export table is missing or has the wrong version.
    #[error("invalid export table: {0}")]
    BadExportTable(String),
    /// The site table was rejected.
    #[error("invalid site table: {0}")]
    BadSiteTable(#[from] SiteTableError),
    /// No exported function has this name.
    #[error("no exported function named `{0}`")]
    UnknownFunction(String),
    /// The arguments are not a JSON object or array matching the parameters.
    #[error("invalid arguments: {0}")]
    BadArguments(String),
    /// Program initialization failed or has not finished.
    #[error("program initialization {0}")]
    Init(String),
}

/// Identifies a call started with [`Embedding::start_call_json`],
/// [`Embedding::start_call_cli`], or [`Embedding::start_packed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallId(pub u64);

/// The outcome of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// The call has not finished.
    Pending,
    /// The call returned.
    Returned(CallResult),
    /// The call, its argument parsing, or program initialization failed.
    Failed(Failure),
}

// ============================================================================
// Calls
// ============================================================================

/// What a call or the program's initialization does, one poll at a time. It
/// owns everything that has to be released if it is dropped before it ends.
type Work<T> = Pin<Box<dyn Future<Output = T>>>;

enum Call {
    Running(Work<Result<CallResult, Failure>>),
    Finished(CallOutcome),
}

/// A registered program and its runtime. See the module documentation.
pub struct Embedding {
    scheduler: Arc<Scheduler>,
    machine: Rc<Machine>,
    funcs: &'static [ExportedFunc],
    /// Initialization, until it has finished.
    init: Option<Work<Option<Failure>>>,
    init_error: Option<Failure>,
    calls: HashMap<u64, Call>,
    next_call: u64,
}

static REGISTERED: Mutex<bool> = Mutex::new(false);

impl Embedding {
    /// Creates the runtime for `desc` and starts its initialization. Only one
    /// program can be registered per process, because the worker lives in
    /// [`BAML_WASM_WORKER`].
    ///
    /// # Safety
    /// The pointers in `desc` must describe a loaded, compiled BAML module and
    /// stay valid for the life of the process.
    pub unsafe fn register_program(desc: &ProgramDesc) -> Result<Self, EmbedError> {
        let mut registered = REGISTERED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *registered {
            return Err(EmbedError::AlreadyRegistered);
        }
        let table = if desc.export_table.is_null() {
            None
        } else {
            // SAFETY: the caller guarantees the table is valid.
            let table = unsafe { &*desc.export_table };
            if table.version != bex2_abi::EXPORT_TABLE_VERSION {
                return Err(EmbedError::BadExportTable(format!(
                    "version {} (expected {})",
                    table.version,
                    bex2_abi::EXPORT_TABLE_VERSION
                )));
            }
            Some(table)
        };
        if !desc.site_table.is_null() {
            // SAFETY: the caller guarantees the site table is valid and static.
            unsafe { bex2_heap::register_module_sites_raw(desc.site_base, desc.site_table)? };
        }
        let funcs: &'static [ExportedFunc] = match table {
            Some(t) if t.func_count != 0 && !t.funcs_ptr.is_null() => {
                // SAFETY: the export table is static.
                unsafe {
                    std::slice::from_raw_parts(t.funcs_ptr.get(), usize_from_u64(t.func_count))
                }
            }
            _ => &[],
        };

        let config = CONFIG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unwrap_or_default();
        let heap_size = config.initial_heap_size;
        let runtime = if heap_size == 0 {
            Runtime::new(desc.global_count, StackMaps::default(), ptr::null())
        } else {
            Runtime::with_initial_heap_size(
                desc.global_count,
                StackMaps::default(),
                ptr::null(),
                heap_size,
            )
        };
        // `baml.sys.argv` reads the runtime's own list; there is no process
        // argv to fall back to in the stackless model.
        runtime.set_argv(argv_snapshot());
        let worker = BAML_WASM_WORKER.as_ptr();
        // SAFETY: registration happens once per process (`REGISTERED`), so the
        // static holds no worker yet, and it never moves.
        unsafe { OSWorker::init_in_place(worker, runtime) };
        *registered = true;
        drop(registered);

        // SAFETY: just initialized.
        let worker_ref = unsafe { &mut *worker };
        if config.gc_stress {
            worker_ref.heap().set_stress_gc(true);
        }
        if let Some(meta) = desc.static_metadata {
            // SAFETY: the caller guarantees the metadata describes this module.
            unsafe {
                baml_rt_init_static_metadata(
                    ptr::from_mut(worker_ref),
                    meta.meta_ptr,
                    meta.meta_len,
                    meta.fn_ptrs.as_ptr(),
                    meta.fn_ptrs.len(),
                    meta.tables,
                );
            }
        }
        let scheduler = Scheduler::new(Arc::clone(worker_ref.runtime()));
        // SAFETY: both `init` functions belong to the module.
        let init_task = if let Some(init) = desc.init_trampoline {
            unsafe { scheduler.spawn_program_init_trampoline(worker_ref, init) }
        } else if let Some(init) = desc.init_fn {
            unsafe { scheduler.spawn_program_init(worker_ref, init) }
        } else {
            None
        };
        let raised = worker_ref.take_exception();
        // SAFETY: the worker is a static, used by this thread only.
        let machine = Rc::new(unsafe { Machine::new(Arc::clone(&scheduler), worker) });
        let init_machine = Rc::clone(&machine);
        let init: Work<Option<Failure>> = Box::pin(async move {
            let result = match (raised, init_task) {
                (Some(thrown), _) => Err(thrown),
                (None, Some(task)) => init_machine.wait(task).await.map(drop),
                (None, None) => Ok(()),
            };
            match result {
                Ok(()) => None,
                Err(thrown) => Some(init_machine.failure(FailureKind::Init, thrown).await),
            }
        });
        let mut emb = Self {
            scheduler,
            machine,
            funcs,
            init: Some(init),
            init_error: None,
            calls: HashMap::new(),
            next_call: 0,
        };
        // Without a task to wait for, initialization ends here.
        emb.poll_init();
        Ok(emb)
    }

    /// The worker.
    pub fn worker(&mut self) -> &mut OSWorker {
        self.machine.worker()
    }

    /// Whether the program has deadlocked, for a host that has no operation of
    /// the program pending and makes no other call to end the wait.
    pub fn is_deadlocked(&mut self) -> bool {
        // SAFETY: the worker lives for the process.
        let worker = unsafe { &mut *self.worker };
        self.scheduler.is_deadlocked(worker)
    }

    /// Whether tasks are ready to run.
    pub fn has_ready_tasks(&self) -> bool {
        self.scheduler.has_queued_items()
    }

    /// Runs scheduled tasks until idle, `budget_ns` expires, or `stop()` returns
    /// `true`.
    pub fn run_or_stop(&mut self, budget_ns: Option<u64>, stop: &dyn Fn() -> bool) -> DriverStatus {
        let deadline = match budget_ns {
            Some(b) if b > 0 => Some(monotonic_now_ns().saturating_add(b)),
            _ => None,
        };
        loop {
            if stop() {
                return DriverStatus::Yielded;
            }
            let remaining = match (budget_ns, deadline) {
                (Some(0), _) => Some(0),
                (Some(_), Some(dl)) => {
                    let rem = dl.saturating_sub(monotonic_now_ns());
                    if rem == 0 {
                        return DriverStatus::Yielded;
                    }
                    Some(rem)
                }
                _ => None,
            };
            let status = {
                let worker = self.machine.worker();
                self.scheduler
                    .run_until_idle_or_stop(worker, remaining, stop)
            };
            if stop() || matches!(status, DriverStatus::Yielded) {
                return DriverStatus::Yielded;
            }
            if let Some(dl) = deadline
                && monotonic_now_ns() >= dl
            {
                return DriverStatus::Yielded;
            }
            self.machine.take_started();
            let (finished, yielded) = self.advance_with_deadline(deadline);
            if stop() || yielded {
                return DriverStatus::Yielded;
            }
            // `status` does not cover a task that was started since.
            if !finished && !self.machine.take_started() {
                return status;
            }
        }
    }

    /// Advances initialization and pending calls while respecting `deadline`.
    /// Returns whether one of them finished, and whether time ran out.
    fn advance_with_deadline(&mut self, deadline: Option<u64>) -> (bool, bool) {
        let mut finished = self.poll_init();
        let ids: Vec<u64> = self.calls.keys().copied().collect();
        for id in ids {
            if let Some(dl) = deadline
                && monotonic_now_ns() >= dl
            {
                return (finished, true);
            }
            finished |= self.poll_call(id);
        }
        (finished, false)
    }

    /// Advances initialization; returns whether it just finished.
    fn poll_init(&mut self) -> bool {
        let Some(init) = &mut self.init else {
            return false;
        };
        let Poll::Ready(error) = poll(init) else {
            return false;
        };
        self.init = None;
        self.init_error = error;
        true
    }

    /// Advances call `id`; returns whether it just finished. Calls wait for
    /// initialization, so that `FromJson` hooks see initialized globals.
    fn poll_call(&mut self, id: u64) -> bool {
        if self.init.is_some() {
            return false;
        }
        let Some(call) = self.calls.get_mut(&id) else {
            return false;
        };
        let Call::Running(work) = call else {
            return false;
        };
        let outcome = if let Some(error) = &self.init_error {
            CallOutcome::Failed(error.clone())
        } else {
            match poll(work) {
                Poll::Pending => return false,
                Poll::Ready(Ok(result)) => CallOutcome::Returned(result),
                Poll::Ready(Err(failure)) => CallOutcome::Failed(failure),
            }
        };
        *call = Call::Finished(outcome);
        true
    }

    /// Starts the work for `request`, whose function is in `self.funcs`.
    fn start(&mut self, request: Request<'static>, format: ResultFormat) -> CallId {
        self.next_call += 1;
        let id = self.next_call;
        let machine = Rc::clone(&self.machine);
        // SAFETY: `self.funcs` belongs to the registered program.
        let work = Box::pin(async move { unsafe { machine.answer(request, format) }.await });
        self.calls.insert(id, Call::Running(work));
        self.poll_call(id);
        CallId(id)
    }

    fn find_func(&self, name: &str) -> Option<&'static ExportedFunc> {
        self.funcs
            .iter()
            .find(|f| unsafe { raw_str(f.name_ptr.get(), usize_from_u64(f.name_len)) } == name)
    }

    /// Starts exported function `name` with arguments given as JSON: an object
    /// keyed by parameter name, or an array in parameter order.
    pub fn start_call_json(
        &mut self,
        name: &str,
        json_args: &str,
        format: ResultFormat,
    ) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        // SAFETY: `func` points into the static export table.
        let params = unsafe { exported_params(func) };
        let mut parsed = if json_args.trim().is_empty() {
            JsonNode::Object(Vec::new())
        } else {
            parse_json(json_args).map_err(EmbedError::BadArguments)?
        };
        let mut node_args: Vec<Option<JsonNode>> = Vec::with_capacity(params.len());
        match &mut parsed {
            JsonNode::Object(entries) => {
                node_args.resize(params.len(), None);
                let pnames: Vec<&str> = params.iter().map(param_name).collect();
                for (k, v) in std::mem::take(entries) {
                    if let Some(idx) = pnames.iter().position(|&pn| pn == k) {
                        node_args[idx] = Some(v);
                    } else {
                        return Err(EmbedError::BadArguments(format!("unknown parameter `{k}`")));
                    }
                }
            }
            JsonNode::Array(items) => {
                if items.len() > params.len() {
                    return Err(EmbedError::BadArguments(format!(
                        "expected at most {} arguments, got {}",
                        params.len(),
                        items.len()
                    )));
                }
                node_args.extend(std::mem::take(items).into_iter().map(Some));
                node_args.resize(params.len(), None);
            }
            _ => {
                return Err(EmbedError::BadArguments(
                    "arguments must be a JSON object or array".into(),
                ));
            }
        }
        for (p, a) in params.iter().zip(&node_args) {
            if a.is_none() && p.has_default == 0 {
                return Err(EmbedError::BadArguments(format!(
                    "missing argument `{}`",
                    param_name(p)
                )));
            }
        }
        let inputs = node_args
            .into_iter()
            .map(|node| node.map_or(ArgInput::Omitted, ArgInput::Node))
            .collect();
        Ok(self.start(Request::Call(func, inputs), format))
    }

    /// Starts exported function `name` with command-line arguments, as a
    /// packed executable receives them after the function or subcommand name.
    pub fn start_call_cli(
        &mut self,
        name: &str,
        args: &[String],
        format: ResultFormat,
    ) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        // SAFETY: `func` points into the static export table.
        let request = match cli_inputs(unsafe { exported_params(func) }, args) {
            Ok(Some(inputs)) => Request::Call(func, inputs),
            // Only a packed entry point knows the program's name to print help.
            Ok(None) => Request::Refuse("unknown argument `--help`".into()),
            Err(message) => Request::Refuse(message),
        };
        Ok(self.start(request, format))
    }

    /// Starts the packed program `prog_name` with command-line arguments (not
    /// including the program name).
    ///
    /// # Safety
    /// `dispatch` and `table` must be the static tables of the registered
    /// program.
    pub unsafe fn start_packed(
        &mut self,
        dispatch: &'static PackDispatch,
        table: &'static ExportTable,
        prog_name: &str,
        args: &[String],
        format: ResultFormat,
    ) -> CallId {
        let request = unsafe { Request::packed(dispatch, table, prog_name, args) };
        self.start(request, format)
    }

    /// Returns `true` if call `id` has finished (ready to collect with [`Self::call_outcome`]).
    pub fn is_call_finished(&self, id: CallId) -> bool {
        matches!(self.calls.get(&id.0), Some(Call::Finished(_)))
    }

    /// Cancels every active call (including running root tasks and any in-flight
    /// resumable `FromJson`/`ToJson`/`ToString` hook roots and scheduler pins)
    /// and drives one bounded cancellation-cleanup turn so parked native async
    /// operations (such as dynamic module `_finish` loads) run their drop hooks.
    ///
    /// Returns `true` if the cleanup turn yielded and more cancellation work
    /// remains queued.
    pub fn cancel_all_calls(&mut self) -> bool {
        // Dropping a call cancels its task and releases its pins.
        self.calls.clear();
        // Drain only ready cancelled tasks (bounded by a small budget so a
        // misbehaving shielded loop can never hang `close()`), without polling
        // timers/I/O or running unrelated/detached tasks after `close()`.
        let worker = self.machine.worker();
        matches!(
            self.scheduler
                .run_cancelled_until_idle(worker, Some(10_000_000)),
            DriverStatus::Yielded
        )
    }

    /// The outcome of call `id`. A finished call's record is removed once its
    /// outcome has been returned.
    pub fn call_outcome(&mut self, id: CallId) -> CallOutcome {
        if !self.is_call_finished(id) {
            return CallOutcome::Pending;
        }
        let Some(Call::Finished(outcome)) = self.calls.remove(&id.0) else {
            unreachable!("checked above");
        };
        // On wasm32 (e.g. Cloudflare Workers, which caps simultaneous outbound
        // fetch streams), promptly sweep dead `RustInstanceObject`s such as
        // unconsumed HTTP `_ResponseBody` or WebSocket handles as soon as all
        // active calls finish, cancelling host streams and timers immediately.
        #[cfg(target_family = "wasm")]
        if self.calls.is_empty() {
            let worker = self.worker();
            if worker.heap().owned_since_gc() > 0 {
                worker.collect_minor(0);
            }
            if worker.heap().old_owned_since_major() > 0 {
                worker.collect_major(0);
            }
            if !worker.heap().user_drops.is_empty() {
                let heap = std::sync::Arc::clone(worker.heap());
                worker.in_native(|| heap.user_drops.run());
            }
        }
        outcome
    }
}

fn poll<T>(work: &mut Work<T>) -> Poll<T> {
    // The driver polls after every turn, so nothing has to wake it.
    work.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}
