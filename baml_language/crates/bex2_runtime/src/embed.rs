//! Embedding API of the stackless execution model.
//!
//! This is the Rust side of the wasm module's host exports (the C exports wrap
//! it). An embedder:
//!
//! 1. Calls [`init`] once with an [`EmbedConfig`] (heap size, task stack size,
//!    clock, output writer, preemption settings).
//! 2. Registers one compiled program with [`Embedding::register_program`]. That
//!    creates the runtime, the single worker (in [`BAML_WASM_WORKER`]), and the
//!    scheduler, registers the module's site table, and starts static program
//!    initialization as a root task.
//! 3. Starts exported functions with [`Embedding::start_call_json`] or
//!    [`Embedding::start_call_values`], and runs the driver with
//!    [`Embedding::run`] until the call's [`Embedding::call_outcome`] is no
//!    longer pending. `run` never blocks: when nothing is ready it returns the
//!    next timer deadline, and the host calls it again then (or when it
//!    delivers an I/O completion).
//!
//! Argument parsing and result rendering reuse the runtime's resumable steps
//! (`start_json_parse_from_node`, `baml_rt_json_stringify_start`,
//! `baml_rt_value_to_string_start`). When a step needs to call BAML code (a
//! custom `FromJson` or `toString` hook), the call runs as a root task under the
//! driver and the step continues with `baml_rt_driver_resume` once it returns.

use std::{
    cell::UnsafeCell,
    collections::HashMap,
    mem::MaybeUninit,
    ptr,
    sync::{Arc, Mutex},
};

use baml_type::RealizedTy;
use bex2_abi::{
    ExportTable, ExportedFunc, ExportedParam, HOOK_STEP_DONE, HOOK_STEP_TAIL_CALL, HookStepOut,
    OSWorker, ProgramInitFn, Runtime, StaticRuntimeTables, TrampolineFn, WellKnownClass,
    array_storage_data_ptr, instance_slots_ptr, value_as_raw_ptr, value_layout, value_to_parts,
};
use bex2_heap::{MonotonicClockFn, SiteTableError, StackMaps};
use bex2_heap_types::{
    ArrayObject, InstanceObject, ObjectLayout, TypeHead, TypeObject, Value, usize_from_u64,
};
use bex2_scheduler::{
    DriverStatus, RootTaskId, RootTaskOutcome, Scheduler, StacklessConfig,
    snapshot_array_len_and_storage,
};

use crate::{
    json::JsonReadOpts,
    native_abi::baml_rt_init_static_metadata,
    ops::{format_value_to_string, raw_str, read_str},
    output::{OutputWriterFn, set_output_writer},
    resumable::{
        baml_rt_driver_resume, baml_rt_json_stringify_start, baml_rt_value_to_string_start,
        start_json_parse_from_node,
    },
};

// ============================================================================
// The single worker
// ============================================================================

/// Storage for the stackless runtime's one worker.
///
/// Compiled wasm code reads the worker's address from the immutable wasm
/// global `BAML_WASM_WORKER`, which wasm-ld exports for this `#[no_mangle]`
/// static: a data symbol's exported global holds its address. The worker is
/// built in place by [`Embedding::register_program`]
/// ([`OSWorker::init_in_place`]) because it registers its own address with
/// the safepoint coordinator and so cannot be const-initialized or moved.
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
///
/// A natively compiled module materializes its static metadata in its own
/// init function (`baml_program_init` calls `baml_rt_init_static_metadata`
/// first). A wasm module describes it in `static_metadata` instead, and its
/// init entry point is a `TrampolineFn` (`init_trampoline`) that only runs the
/// package initializers.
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

/// Identifies a call started with [`Embedding::start_call_json`] or
/// [`Embedding::start_call_values`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallId(pub u64);

/// Why a call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The function raised an exception or panic it did not handle.
    Uncaught,
    /// Program initialization raised.
    Init,
    /// The program raised `baml.panics.Exit`; `exit_code` is its code.
    Exit,
    /// The arguments did not match the parameters (a usage error).
    Arguments,
    /// The result could not be rendered.
    Render,
}

impl FailureKind {
    /// Lowercase name used in host-facing JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uncaught => "uncaught",
            Self::Init => "init",
            Self::Exit => "exit",
            Self::Arguments => "arguments",
            Self::Render => "render",
        }
    }
}

/// A failed call: what a packed executable would report on stderr and the
/// exit code it would return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Why the call failed.
    pub kind: FailureKind,
    /// The rendered exception or panic, or the usage error; empty for `Exit`.
    pub message: String,
    /// The rendered `baml.errors.Context` of the exception, if it has one.
    pub context: Option<String>,
    /// The exit code a packed executable returns: `1` for an exception, `2`
    /// for a usage error, the program's code for `Exit`.
    pub exit_code: i32,
}

impl Failure {
    fn new(kind: FailureKind, message: String) -> Self {
        let exit_code = if kind == FailureKind::Arguments { 2 } else { 1 };
        Self {
            kind,
            message,
            context: None,
            exit_code,
        }
    }
}

/// The outcome of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// The call has not finished.
    Pending,
    /// The call returned.
    Returned {
        /// The result as JSON text (`null` for no value). Scalars and strings
        /// are rendered as JSON too.
        json: String,
        /// What a packed executable prints for the result (without the
        /// trailing newline): `None` for `null`, the plain text of a bool,
        /// int, float, or string, and the JSON text otherwise.
        display: Option<String>,
    },
    /// The call, its argument parsing, or program initialization failed.
    Failed(Failure),
}

// ============================================================================
// Resumable jobs
// ============================================================================

/// A resumable runtime step in progress. When the step asks for a BAML call,
/// the call runs as a root task and the step's state stays pinned in the
/// scheduler until the task finishes.
struct Job {
    status: u8,
    /// `[state, roots]` of the step, pinned while the hook call runs.
    pin: Option<u64>,
    /// The root task running the requested hook call.
    hook: Option<RootTaskId>,
}

enum JobPoll {
    /// Finished with this value; an exception may be pending on the worker.
    Done(Value),
    /// Waiting for a hook call to finish.
    Waiting,
}

enum Phase {
    /// Parsing argument `next` of the call; `args` holds the parsed values.
    ParseArgs {
        node_args: Vec<Option<serde_json::Value>>,
        next: usize,
        job: Option<Job>,
    },
    /// The function runs as a root task.
    Running(RootTaskId),
    /// Rendering the result as JSON; `display` is set for plain scalars.
    RenderingResult {
        job: Job,
        display: Option<String>,
    },
    /// Rendering an exception, then its context (pinned) if it has one.
    RenderingError {
        job: Job,
        context_pin: Option<u64>,
    },
    /// Rendering an exception's context; `message` is the exception's text.
    RenderingContext {
        job: Job,
        message: String,
    },
    Finished(CallOutcome),
}

struct Call {
    func: *const ExportedFunc,
    /// Pinned parsed argument values (index into the scheduler's pins).
    args_pin: u64,
    phase: Phase,
}

/// A registered program and its runtime. See the module documentation.
pub struct Embedding {
    scheduler: Arc<Scheduler>,
    worker: *mut OSWorker,
    funcs: &'static [ExportedFunc],
    init_task: Option<RootTaskId>,
    init_error: Option<Failure>,
    calls: HashMap<u64, Call>,
    next_call: u64,
}

static REGISTERED: Mutex<bool> = Mutex::new(false);

impl Embedding {
    /// Creates the runtime for `desc` and starts its initialization (see the
    /// module documentation). Only one program can be registered per process,
    /// because the worker lives in [`BAML_WASM_WORKER`].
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
        let mut emb = Self {
            scheduler,
            worker,
            funcs,
            init_task: None,
            init_error: None,
            calls: HashMap::new(),
            next_call: 0,
        };
        if let Some(init) = desc.init_trampoline {
            // SAFETY: `init` is the module's init trampoline.
            emb.init_task = unsafe {
                emb.scheduler
                    .spawn_program_init_trampoline(worker_ref, init)
            };
        } else if let Some(init) = desc.init_fn {
            // SAFETY: `init` is the module's init function.
            emb.init_task = unsafe { emb.scheduler.spawn_program_init(worker_ref, init) };
        }
        if let Some((exc, _ctx)) = worker_ref.take_exception() {
            emb.init_error = Some(emb.init_failure(exc));
        }
        Ok(emb)
    }

    /// The scheduler.
    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    /// The worker.
    pub fn worker(&mut self) -> &mut OSWorker {
        // SAFETY: initialized in `register_program` and never moved.
        unsafe { &mut *self.worker }
    }

    /// `true` once program initialization has finished successfully.
    pub fn is_initialized(&self) -> bool {
        self.init_task.is_none() && self.init_error.is_none()
    }

    /// Runs the driver, advancing calls between driver passes, until no task
    /// is ready (`Idle`) or `budget_ns` has elapsed (`Yielded`).
    pub fn run(&mut self, budget_ns: Option<u64>) -> DriverStatus {
        loop {
            let status = {
                // SAFETY: the worker lives for the process.
                let worker = unsafe { &mut *self.worker };
                self.scheduler.run_until_idle(worker, budget_ns)
            };
            let progressed = self.advance();
            if matches!(status, DriverStatus::Yielded) || !progressed {
                return status;
            }
        }
    }

    /// Advances initialization and every call as far as possible without
    /// running tasks. Returns `true` if anything changed.
    fn advance(&mut self) -> bool {
        let mut progressed = false;
        if let Some(id) = self.init_task
            && let Some(outcome) = self.scheduler.take_root_outcome(id)
        {
            self.init_task = None;
            progressed = true;
            if let RootTaskOutcome::Threw { value, context } = outcome {
                let mut failure = self.init_failure(value);
                if failure.kind == FailureKind::Init && !context.is_null() {
                    failure.context = self.render_value_now(context).filter(|c| !c.is_empty());
                }
                self.init_error = Some(failure);
            }
        }
        let ids: Vec<u64> = self.calls.keys().copied().collect();
        for id in ids {
            progressed |= self.advance_call(id);
        }
        progressed
    }

    fn find_func(&self, name: &str) -> Option<*const ExportedFunc> {
        self.funcs
            .iter()
            .find(|f| unsafe { raw_str(f.name_ptr.get(), usize_from_u64(f.name_len)) } == name)
            .map(ptr::from_ref)
    }

    /// Starts exported function `name` with arguments given as JSON: an object
    /// keyed by parameter name, or an array in parameter order. Arguments are
    /// parsed with the parameter types (running custom `FromJson` hooks as
    /// needed) before the function starts.
    pub fn start_call_json(&mut self, name: &str, json_args: &str) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        // SAFETY: `func` points into the static export table.
        let params = unsafe { func_params(&*func) };
        let parsed: serde_json::Value = if json_args.trim().is_empty() {
            serde_json::Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_str(json_args).map_err(|e| EmbedError::BadArguments(e.to_string()))?
        };
        let mut node_args: Vec<Option<serde_json::Value>> = Vec::with_capacity(params.len());
        match parsed {
            serde_json::Value::Object(mut map) => {
                for p in params {
                    let pname = unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) };
                    node_args.push(map.remove(pname));
                }
                if let Some(extra) = map.keys().next() {
                    return Err(EmbedError::BadArguments(format!(
                        "unknown parameter `{extra}`"
                    )));
                }
            }
            serde_json::Value::Array(items) => {
                if items.len() > params.len() {
                    return Err(EmbedError::BadArguments(format!(
                        "expected at most {} arguments, got {}",
                        params.len(),
                        items.len()
                    )));
                }
                node_args.extend(items.into_iter().map(Some));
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
                let pname = unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) };
                return Err(EmbedError::BadArguments(format!(
                    "missing argument `{pname}`"
                )));
            }
        }
        let args_pin = self
            .scheduler
            .pin_values(vec![Value::OMITTED; params.len()]);
        let id = self.new_call(Call {
            func,
            args_pin,
            phase: Phase::ParseArgs {
                node_args,
                next: 0,
                job: None,
            },
        });
        self.advance_call(id.0);
        Ok(id)
    }

    /// Starts exported function `name` with command-line arguments, as a
    /// packed executable receives them after the function or subcommand name:
    /// `--param value`, `--param=value`, a bare `--flag` for a `bool`
    /// parameter, and `--json-args '{...}'`. Values are converted by the
    /// parameter's type (a string parameter takes the text as is, an `int`
    /// parameter must parse as an integer, and other types are read as JSON,
    /// falling back to a JSON string) and then parsed like
    /// [`Self::start_call_json`] arguments. Usage errors use the packed
    /// executable's messages.
    pub fn start_call_cli(&mut self, name: &str, argv: &[String]) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        // SAFETY: `func` points into the static export table.
        let params = unsafe { func_params(&*func) };
        let node_args = cli_nodes(params, argv).map_err(EmbedError::BadArguments)?;
        let args_pin = self
            .scheduler
            .pin_values(vec![Value::OMITTED; params.len()]);
        let id = self.new_call(Call {
            func,
            args_pin,
            phase: Phase::ParseArgs {
                node_args,
                next: 0,
                job: None,
            },
        });
        self.advance_call(id.0);
        Ok(id)
    }

    /// Starts exported function `name` with already-built argument values
    /// (`Value::OMITTED` for a defaulted parameter).
    pub fn start_call_values(
        &mut self,
        name: &str,
        args: Vec<Value>,
    ) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        let args_pin = self.scheduler.pin_values(args);
        let id = self.new_call(Call {
            func,
            args_pin,
            phase: Phase::ParseArgs {
                node_args: Vec::new(),
                next: usize::MAX,
                job: None,
            },
        });
        self.advance_call(id.0);
        Ok(id)
    }

    fn new_call(&mut self, call: Call) -> CallId {
        self.next_call += 1;
        self.calls.insert(self.next_call, call);
        CallId(self.next_call)
    }

    /// The outcome of call `id`. A finished call's record is removed once its
    /// outcome has been returned.
    pub fn call_outcome(&mut self, id: CallId) -> CallOutcome {
        let finished = matches!(
            self.calls.get(&id.0).map(|c| &c.phase),
            Some(Phase::Finished(_))
        );
        if !finished {
            return CallOutcome::Pending;
        }
        let call = self.calls.remove(&id.0).expect("checked above");
        self.scheduler.unpin_values(call.args_pin);
        match call.phase {
            Phase::Finished(outcome) => outcome,
            _ => unreachable!(),
        }
    }

    /// Advances call `id`; returns `true` if its phase changed.
    fn advance_call(&mut self, id: u64) -> bool {
        let Some(mut call) = self.calls.remove(&id) else {
            return false;
        };
        let mut progressed = false;
        loop {
            let next =
                match std::mem::replace(&mut call.phase, Phase::Finished(CallOutcome::Pending)) {
                    Phase::Finished(outcome) => {
                        call.phase = Phase::Finished(outcome);
                        break;
                    }
                    Phase::ParseArgs {
                        node_args,
                        next,
                        job,
                    } => match self.step_parse_args(&call, node_args, next, job) {
                        Ok(phase) => phase,
                        Err(phase) => {
                            call.phase = phase;
                            break;
                        }
                    },
                    Phase::Running(root) => match self.scheduler.take_root_outcome(root) {
                        None => {
                            call.phase = Phase::Running(root);
                            break;
                        }
                        Some(RootTaskOutcome::Pending) => unreachable!(),
                        Some(RootTaskOutcome::Returned(v)) => self.start_render_result(v),
                        Some(RootTaskOutcome::Threw { value, context }) => {
                            self.start_render_error(value, context)
                        }
                    },
                    Phase::RenderingResult { mut job, display } => match self.poll_job(&mut job) {
                        JobPoll::Waiting => {
                            call.phase = Phase::RenderingResult { job, display };
                            break;
                        }
                        JobPoll::Done(v) => Phase::Finished(self.finish_render_result(v, display)),
                    },
                    Phase::RenderingError {
                        mut job,
                        context_pin,
                    } => match self.poll_job(&mut job) {
                        JobPoll::Waiting => {
                            call.phase = Phase::RenderingError { job, context_pin };
                            break;
                        }
                        JobPoll::Done(v) => self.finish_render_error(v, context_pin),
                    },
                    Phase::RenderingContext { mut job, message } => match self.poll_job(&mut job) {
                        JobPoll::Waiting => {
                            call.phase = Phase::RenderingContext { job, message };
                            break;
                        }
                        JobPoll::Done(v) => Phase::Finished(self.finish_render_context(v, message)),
                    },
                };
            call.phase = next;
            progressed = true;
        }
        self.calls.insert(id, call);
        progressed
    }

    /// One step of argument parsing. `Ok` moves to the returned phase; `Err`
    /// stays in the returned phase (waiting).
    fn step_parse_args(
        &mut self,
        call: &Call,
        node_args: Vec<Option<serde_json::Value>>,
        mut next: usize,
        mut job: Option<Job>,
    ) -> Result<Phase, Phase> {
        // SAFETY: points into the static export table.
        let func = unsafe { &*call.func };
        let params = unsafe { func_params(func) };
        if next != usize::MAX {
            while next < params.len() {
                let value = if let Some(j) = job.as_mut() {
                    match self.poll_job(j) {
                        JobPoll::Waiting => {
                            return Err(Phase::ParseArgs {
                                node_args,
                                next,
                                job,
                            });
                        }
                        JobPoll::Done(v) => v,
                    }
                } else if let Some(node) = &node_args[next] {
                    let Some(decode) = arg_decoder() else {
                        return Ok(Phase::Finished(CallOutcome::Failed(Failure::new(
                            FailureKind::Arguments,
                            "this module was linked without argument decoding \
                             (feature export `baml_feature_json_args`)"
                                .to_string(),
                        ))));
                    };
                    let ty = params[next].ty.get();
                    let node = node.clone();
                    let mut j = self.start_job(|w, step| unsafe {
                        decode(w, node, ty, JsonReadOpts::default(), step)
                    });
                    match self.poll_job(&mut j) {
                        JobPoll::Waiting => {
                            return Err(Phase::ParseArgs {
                                node_args,
                                next,
                                job: Some(j),
                            });
                        }
                        JobPoll::Done(v) => v,
                    }
                } else {
                    Value::OMITTED
                };
                job = None;
                if let Some((exc, ctx)) = self.worker().take_exception() {
                    let pname = unsafe {
                        raw_str(
                            params[next].name_ptr.get(),
                            usize_from_u64(params[next].name_len),
                        )
                    };
                    let _ = ctx;
                    let msg = self.render_value_now(exc).unwrap_or_else(unprintable);
                    return Ok(Phase::Finished(CallOutcome::Failed(Failure::new(
                        FailureKind::Arguments,
                        format!("invalid value for parameter `{pname}`: {msg}"),
                    ))));
                }
                self.scheduler.set_pinned_value(call.args_pin, next, value);
                next += 1;
            }
        }
        if let Some(err) = &self.init_error {
            return Ok(Phase::Finished(CallOutcome::Failed(err.clone())));
        }
        if self.init_task.is_some() {
            // Wait for program initialization before starting the function.
            return Err(Phase::ParseArgs {
                node_args,
                next: params.len().min(next),
                job: None,
            });
        }
        let args = self.scheduler.pinned_values(call.args_pin);
        // SAFETY: the export table's trampoline is a `TrampolineFn`.
        let root = unsafe {
            self.scheduler
                .spawn_root_task(func.trampoline.get(), args, Vec::new())
        };
        Ok(Phase::Running(root))
    }

    fn start_render_result(&mut self, value: Value) -> Phase {
        if value.is_null() {
            return Phase::Finished(CallOutcome::Returned {
                json: "null".into(),
                display: None,
            });
        }
        // A packed executable prints plain scalars and strings as text, and
        // everything else as JSON.
        let is_plain_scalar = value.as_boolean().is_some()
            || value.as_int().is_some()
            || value.as_float().is_some()
            || matches!(
                // SAFETY: `value` is a live value.
                unsafe { value_layout(value) },
                Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
            );
        let display = if is_plain_scalar {
            self.render_value_now(value)
        } else {
            None
        };
        let job = self.start_job(|w, step| {
            let (vh, vp) = value_to_parts(value);
            let (ih, ip) = value_to_parts(Value::int(0));
            unsafe { baml_rt_json_stringify_start(w, vh, vp, 0, ih, ip, 0, step) }
        });
        Phase::RenderingResult { job, display }
    }

    fn finish_render_result(&mut self, rendered: Value, display: Option<String>) -> CallOutcome {
        if let Some((exc, _)) = self.worker().take_exception() {
            let msg = self.render_value_now(exc).unwrap_or_else(unprintable);
            return CallOutcome::Failed(Failure::new(
                FailureKind::Render,
                format!("failed to format return value: {msg}"),
            ));
        }
        let json = unsafe { read_str(rendered) }.unwrap_or("").to_owned();
        let display = Some(display.unwrap_or_else(|| json.clone()));
        CallOutcome::Returned { json, display }
    }

    fn start_render_error(&mut self, value: Value, context: Value) -> Phase {
        if let Some(code) = self.exit_code(value) {
            return Phase::Finished(CallOutcome::Failed(Failure {
                kind: FailureKind::Exit,
                message: String::new(),
                context: None,
                exit_code: code,
            }));
        }
        let context_pin = (!context.is_null()).then(|| self.scheduler.pin_values(vec![context]));
        let job = self.start_job(|w, step| {
            let (vh, vp) = value_to_parts(value);
            unsafe { baml_rt_value_to_string_start(w, vh, vp, step) }
        });
        Phase::RenderingError { job, context_pin }
    }

    fn finish_render_error(&mut self, rendered: Value, context_pin: Option<u64>) -> Phase {
        let message = if self.worker().take_exception().is_some() {
            unprintable()
        } else {
            unsafe { read_str(rendered) }.unwrap_or("").to_owned()
        };
        let Some(pin) = context_pin else {
            return Phase::Finished(CallOutcome::Failed(Failure::new(
                FailureKind::Uncaught,
                message,
            )));
        };
        let context = self.scheduler.unpin_values(pin)[0];
        let job = self.start_job(|w, step| {
            let (vh, vp) = value_to_parts(context);
            unsafe { baml_rt_value_to_string_start(w, vh, vp, step) }
        });
        Phase::RenderingContext { job, message }
    }

    fn finish_render_context(&mut self, rendered: Value, message: String) -> CallOutcome {
        let context = if self.worker().take_exception().is_some() {
            None
        } else {
            unsafe { read_str(rendered) }
                .filter(|c| !c.is_empty())
                .map(str::to_owned)
        };
        let mut failure = Failure::new(FailureKind::Uncaught, message);
        failure.context = context;
        CallOutcome::Failed(failure)
    }

    /// The failure for an exception raised by program initialization.
    fn init_failure(&mut self, exc: Value) -> Failure {
        if let Some(code) = self.exit_code(exc) {
            return Failure {
                kind: FailureKind::Exit,
                message: String::new(),
                context: None,
                exit_code: code,
            };
        }
        let message = self.render_value_now(exc).unwrap_or_else(unprintable);
        Failure::new(FailureKind::Init, message)
    }

    /// The code of a `baml.panics.Exit` exception, or `None` for any other
    /// value.
    fn exit_code(&mut self, exc: Value) -> Option<i32> {
        let exit_cls = self
            .worker()
            .runtime()
            .well_known_class(WellKnownClass::Exit)?;
        // SAFETY: `exc` is a live value.
        if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
            return None;
        }
        let obj = exc.as_ptr()?;
        // SAFETY: an instance value points at an `InstanceObject`.
        let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
        if *inst.class() != exit_cls {
            return None;
        }
        // SAFETY: the well-known class is static metadata.
        let cls = unsafe { exit_cls.as_ref() };
        if *cls.field_count() < 1 {
            return Some(0);
        }
        let base = usize::from(*cls.type_args());
        // SAFETY: the instance has at least `base + 1` slots.
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(exc)) };
        let code = unsafe { (*slots.add(base)).get_relaxed() }
            .as_int()
            .unwrap_or(0);
        #[allow(clippy::cast_possible_truncation)]
        Some(code as i32)
    }

    /// Renders a value without running BAML hooks (for errors outside any
    /// call, where no task can run the hooks).
    fn render_value_now(&mut self, value: Value) -> Option<String> {
        let worker = self.worker();
        // SAFETY: `value` is a live value.
        let text = unsafe { format_value_to_string(worker, value) };
        if text.is_none() {
            let _ = worker.take_exception();
        }
        text
    }

    // ------------------------------------------------------------------
    // Jobs
    // ------------------------------------------------------------------

    /// Runs the first step of a resumable operation. Collect the result with
    /// [`Self::poll_job`].
    fn start_job(&mut self, start: impl FnOnce(&mut OSWorker, &mut HookStepOut) -> u8) -> Job {
        let mut step = HookStepOut::ZERO;
        let status = start(self.worker(), &mut step);
        let mut job = Job {
            status,
            pin: None,
            hook: None,
        };
        if let JobPoll::Done(v) = self.after_step(&mut job, &step) {
            // Keep the result, rooted, for `poll_job`.
            job.status = HOOK_STEP_DONE;
            job.pin = Some(self.scheduler.pin_values(vec![v]));
        }
        job
    }

    /// Handles a step's status: done, or start the requested hook call.
    fn after_step(&mut self, job: &mut Job, step: &HookStepOut) -> JobPoll {
        job.status = job.status.min(HOOK_STEP_TAIL_CALL);
        if job.status == HOOK_STEP_DONE {
            return JobPoll::Done(step.state_or_result);
        }
        #[allow(clippy::cast_possible_truncation)]
        let argc = (step.argc as usize).min(step.args.len());
        let args = step.args[..argc].to_vec();
        #[allow(clippy::cast_possible_truncation)]
        let type_arg_count = step.type_arg_count as usize;
        let type_args = if type_arg_count == 0 {
            Vec::new()
        } else {
            let arr_ptr = value_as_raw_ptr(step.type_args_arr).cast::<ArrayObject>();
            // SAFETY: the step wrote a live array of type objects.
            let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            (0..type_arg_count.min(len))
                .map(|i| unsafe { (*data.add(i)).get_relaxed() })
                .collect()
        };
        job.pin = Some(
            self.scheduler
                .pin_values(vec![step.state_or_result, step.roots]),
        );
        // SAFETY: the step's `fn_ptr` is a compiled `TrampolineFn`.
        let trampoline: TrampolineFn = unsafe { std::mem::transmute(step.fn_ptr.get()) };
        job.hook = Some(unsafe { self.scheduler.spawn_root_task(trampoline, args, type_args) });
        JobPoll::Waiting
    }

    /// Continues a job whose hook call may have finished.
    fn poll_job(&mut self, job: &mut Job) -> JobPoll {
        loop {
            if job.status == HOOK_STEP_DONE {
                let v = job
                    .pin
                    .take()
                    .map_or(Value::NULL, |p| self.scheduler.unpin_values(p)[0]);
                return JobPoll::Done(v);
            }
            let Some(hook) = job.hook else {
                return JobPoll::Waiting;
            };
            let Some(outcome) = self.scheduler.take_root_outcome(hook) else {
                return JobPoll::Waiting;
            };
            job.hook = None;
            let pinned = job
                .pin
                .take()
                .map_or_else(|| vec![Value::NULL; 2], |p| self.scheduler.unpin_values(p));
            let ret = match outcome {
                RootTaskOutcome::Returned(v) => v,
                RootTaskOutcome::Threw { value, context } => {
                    self.worker().rethrow_exception(value, context);
                    Value::NULL
                }
                RootTaskOutcome::Pending => unreachable!(),
            };
            if job.status == HOOK_STEP_TAIL_CALL {
                job.status = HOOK_STEP_DONE;
                job.pin = Some(self.scheduler.pin_values(vec![ret]));
                continue;
            }
            let (sh, sp) = value_to_parts(pinned[0]);
            let (rh, rp) = value_to_parts(pinned[1]);
            let (reth, retp) = value_to_parts(ret);
            let mut step = HookStepOut::ZERO;
            let worker = self.worker;
            // SAFETY: resumes the step with the hook's result.
            job.status =
                unsafe { baml_rt_driver_resume(worker, sh, sp, rh, rp, reth, retp, &raw mut step) };
            match self.after_step(job, &step) {
                JobPoll::Done(v) => {
                    job.status = HOOK_STEP_DONE;
                    job.pin = Some(self.scheduler.pin_values(vec![v]));
                }
                JobPoll::Waiting => return JobPoll::Waiting,
            }
        }
    }
}

fn param_name(p: &ExportedParam) -> &'static str {
    // SAFETY: export table strings are static UTF-8.
    unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) }
}

/// `ty` is `bool` or `bool | null`.
fn is_bool_like(ty: &RealizedTy<TypeHead>) -> bool {
    match ty {
        RealizedTy::Bool => true,
        RealizedTy::Union(members) => {
            let non_null: Vec<_> = members.iter().filter(|m| !m.is_null()).collect();
            non_null.len() == 1 && is_bool_like(non_null[0])
        }
        _ => false,
    }
}

/// Converts one command-line value to a JSON node for parameter type `ty`.
fn cli_value_node(raw: &str, ty: *const TypeObject) -> Result<serde_json::Value, String> {
    use serde_json::Value as J;
    if ty.is_null() {
        return Ok(J::String(raw.to_owned()));
    }
    // SAFETY: export table types are static.
    let ty = unsafe { &(*ty).ty };
    let json_or_string =
        || serde_json::from_str::<J>(raw).unwrap_or_else(|_| J::String(raw.to_owned()));
    match ty {
        RealizedTy::String | RealizedTy::Literal(..) | RealizedTy::Enum(_) => {
            Ok(J::String(raw.to_owned()))
        }
        RealizedTy::Null if raw == "null" => Ok(J::Null),
        RealizedTy::Null => Err(format!("expected `null`, got `{raw}`")),
        RealizedTy::Bool => match raw {
            "true" | "1" => Ok(J::Bool(true)),
            "false" | "0" => Ok(J::Bool(false)),
            _ => Err(format!("expected `true` or `false`, got `{raw}`")),
        },
        RealizedTy::Int => raw
            .parse::<i64>()
            .map(|n| J::Number(n.into()))
            .map_err(|e| format!("expected integer: {e}")),
        RealizedTy::Float => {
            let f = raw
                .parse::<f64>()
                .map_err(|e| format!("expected float: {e}"))?;
            Ok(
                serde_json::Number::from_f64(f)
                    .map_or_else(|| J::String(raw.to_owned()), J::Number),
            )
        }
        RealizedTy::Union(members) if raw == "null" && members.iter().any(RealizedTy::is_null) => {
            Ok(J::Null)
        }
        _ => Ok(json_or_string()),
    }
}

/// Parses packed-executable style arguments into one JSON node per
/// parameter (`None` for a defaulted parameter that was not given).
fn cli_nodes(
    params: &[ExportedParam],
    argv: &[String],
) -> Result<Vec<Option<serde_json::Value>>, String> {
    let index = |name: &str| params.iter().position(|p| param_name(p) == name);
    let mut flags: Vec<Option<String>> = vec![None; params.len()];
    let mut json_args: Option<String> = None;
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--json-args" || arg.starts_with("--json-args=") {
            if json_args.is_some() {
                return Err("duplicate `--json-args` option".into());
            }
            if let Some(rest) = arg.strip_prefix("--json-args=") {
                json_args = Some(rest.to_owned());
                i += 1;
            } else {
                match argv.get(i + 1) {
                    Some(v) if !v.starts_with("--") => json_args = Some(v.clone()),
                    _ => return Err("missing JSON payload after `--json-args`".into()),
                }
                i += 2;
            }
            continue;
        }
        let Some(body) = arg.strip_prefix("--") else {
            return Err(format!("unexpected positional argument `{arg}`"));
        };
        let (name, value, step) = if let Some((n, v)) = body.split_once('=') {
            (n, v.to_owned(), 1)
        } else {
            let Some(idx) = index(body) else {
                return Err(format!("unknown argument `--{body}`"));
            };
            // SAFETY: export table types are static.
            let bool_like = !params[idx].ty.get().is_null()
                && is_bool_like(unsafe { &(*params[idx].ty.get()).ty });
            match argv.get(i + 1) {
                next if bool_like && next.is_none_or(|n| n.starts_with("--")) => {
                    (body, "true".to_owned(), 1)
                }
                Some(v) if !v.starts_with("--") => (body, v.clone(), 2),
                _ => return Err(format!("missing value for `--{body}`")),
            }
        };
        let Some(idx) = index(name) else {
            return Err(format!("unknown argument `--{name}`"));
        };
        if flags[idx].replace(value).is_some() {
            return Err(format!("duplicate argument `--{name}`"));
        }
        i += step;
    }
    let json_obj = match json_args {
        Some(raw) => {
            let parsed: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|e| format!("invalid `--json-args` JSON: {e}"))?;
            let serde_json::Value::Object(map) = parsed else {
                return Err("`--json-args` must be a JSON object".into());
            };
            if let Some(k) = map.keys().find(|k| index(k).is_none()) {
                return Err(format!("unknown parameter `{k}` in `--json-args`"));
            }
            Some(map)
        }
        None => None,
    };
    let mut nodes = Vec::with_capacity(params.len());
    for (p, flag) in params.iter().zip(flags) {
        let name = param_name(p);
        let node = if let Some(raw) = flag {
            Some(
                cli_value_node(&raw, p.ty.get())
                    .map_err(|e| format!("invalid value for `--{name}`: {e}"))?,
            )
        } else if let Some(node) = json_obj.as_ref().and_then(|m| m.get(name)) {
            Some(node.clone())
        } else if p.has_default != 0 {
            None
        } else {
            return Err(format!("missing required parameter `--{name}`"));
        };
        nodes.push(node);
    }
    Ok(nodes)
}

/// Starts decoding one argument from JSON with its parameter type.
type ArgDecoderFn = unsafe fn(
    &mut OSWorker,
    serde_json::Value,
    *const TypeObject,
    JsonReadOpts,
    &mut HookStepOut,
) -> u8;

/// The argument decoder, held as a weak reference (the `__BAML_WEAK_` name
/// marker, see `baml_wasm::link::WEAK_MARKER`). JSON decoding with types
/// reaches most of the runtime's type machinery, and a program whose entry
/// points take no arguments never needs it. When a wasm module is linked,
/// this reference does not keep the decoder; the feature export
/// [`baml_feature_json_args`] does. If the linker removes the decoder, it
/// zeroes this static, which then reads as `None`. Natively it is always
/// `Some`.
static __BAML_WEAK_JSON_ARG_DECODER: Option<ArgDecoderFn> = Some(start_json_parse_from_node);

fn arg_decoder() -> Option<ArgDecoderFn> {
    // SAFETY: reads an initialized static. The volatile read keeps the
    // compiler from folding the load into a direct reference to the
    // decoder, which would keep it in every linked module.
    unsafe { std::ptr::read_volatile(&raw const __BAML_WEAK_JSON_ARG_DECODER) }
}

/// Feature export that keeps argument decoding ([`arg_decoder`]) in a
/// statically linked wasm module. `baml pack --wasm` keeps it when an entry
/// point takes parameters. Returns the decoder's address; hosts need not
/// call it.
#[unsafe(no_mangle)]
pub extern "C" fn baml_feature_json_args() -> usize {
    std::hint::black_box(start_json_parse_from_node as ArgDecoderFn) as usize
}

fn unprintable() -> String {
    "<unprintable exception>".to_string()
}

/// The parameter descriptors of `func`.
unsafe fn func_params(func: &ExportedFunc) -> &'static [ExportedParam] {
    if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        // SAFETY: the export table is static.
        unsafe {
            std::slice::from_raw_parts(func.params_ptr.get(), usize_from_u64(func.param_count))
        }
    }
}
