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
//!    [`Embedding::start_call_cli`], or [`Embedding::start_call_values`], and
//!    runs the driver with [`Embedding::run`] until [`Embedding::call_outcome`]
//!    is no longer pending. `run` never blocks: when nothing is ready it
//!    returns the next timer deadline, and the host calls it again then (or
//!    when it delivers an I/O completion).
//!
//! Argument parsing waits for static program initialization (`$init`) to finish
//! before invoking any custom `FromJson` hooks, and [`Embedding::run`] tracks
//! total elapsed budget across `advance()` passes.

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
    DriverStatus, RootTaskId, RootTaskOutcome, Scheduler, StacklessConfig, monotonic_now_ns,
    snapshot_array_len_and_storage,
};

pub use crate::embed_json::{JsonVal, parse_json, parse_json_bytes, write_escaped_str};
use crate::{
    embed_json::{
        JSON_LIMIT_MESSAGE, decode_value_lean, encode_value_json_lean, exceeds_json_limits,
        format_value_display_lean,
    },
    native_abi::baml_rt_init_static_metadata,
    ops::{HookKind, instance_class_ref, lookup_class_hook, raw_str, read_str},
    output::{OutputWriterFn, set_output_writer},
};

// ============================================================================
// Optional full resumable codec (linked only when custom hooks are present)
// ============================================================================

#[derive(Clone, Copy)]
struct FullCodecVtable {
    start_parse: unsafe fn(&mut OSWorker, &JsonVal, *const TypeObject, &mut HookStepOut) -> u8,
    start_stringify: unsafe fn(&mut OSWorker, Value, &mut HookStepOut) -> u8,
    start_to_string: unsafe fn(&mut OSWorker, Value, &mut HookStepOut) -> u8,
    driver_resume: unsafe fn(&mut OSWorker, Value, Value, Value, &mut HookStepOut) -> u8,
}

static FULL_CODEC: Mutex<Option<FullCodecVtable>> = Mutex::new(None);

fn full_codec() -> Option<FullCodecVtable> {
    *FULL_CODEC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Registers the full resumable JSON/Display codec (supporting custom
/// `FromJson`/`ToJson`/`ToString` hooks and full type normalization).
///
/// On wasm32, `baml_wasm` emits a call to this hook automatically only when a
/// program defines custom JSON/Display hooks or enables runtime compilation;
/// otherwise `wasm-ld --gc-sections` strips the entire resumable/normalization
/// subgraph (~480 KiB raw).
pub fn install_full_codec() {
    unsafe fn start_parse(
        w: &mut OSWorker,
        node: &JsonVal,
        ty: *const TypeObject,
        step: &mut HookStepOut,
    ) -> u8 {
        unsafe {
            crate::resumable::start_json_parse_from_node(
                w,
                node.to_serde_value(),
                ty,
                crate::json::JsonReadOpts::default(),
                step,
            )
        }
    }

    unsafe fn start_stringify(w: &mut OSWorker, value: Value, step: &mut HookStepOut) -> u8 {
        let (vh, vp) = value_to_parts(value);
        let (ih, ip) = value_to_parts(Value::int(0));
        unsafe { crate::resumable::baml_rt_json_stringify_start(w, vh, vp, 0, ih, ip, 0, step) }
    }

    unsafe fn start_to_string(w: &mut OSWorker, value: Value, step: &mut HookStepOut) -> u8 {
        let (vh, vp) = value_to_parts(value);
        unsafe { crate::resumable::baml_rt_value_to_string_start(w, vh, vp, step) }
    }

    unsafe fn driver_resume(
        w: &mut OSWorker,
        state: Value,
        roots: Value,
        ret: Value,
        step: &mut HookStepOut,
    ) -> u8 {
        let (sh, sp) = value_to_parts(state);
        let (rh, rp) = value_to_parts(roots);
        let (reth, retp) = value_to_parts(ret);
        unsafe { crate::resumable::baml_rt_driver_resume(w, sh, sp, rh, rp, reth, retp, step) }
    }

    *FULL_CODEC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FullCodecVtable {
        start_parse,
        start_stringify,
        start_to_string,
        driver_resume,
    });
}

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
/// [`Embedding::start_call_cli`], or [`Embedding::start_call_values`].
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
        node_args: Vec<Option<JsonVal>>,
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
        #[cfg(not(target_family = "wasm"))]
        install_full_codec();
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
    /// is ready (`Idle`) or total `budget_ns` has elapsed (`Yielded`).
    pub fn run(&mut self, budget_ns: Option<u64>) -> DriverStatus {
        self.run_or_stop(budget_ns, &|| false)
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
                // SAFETY: the worker lives for the process.
                let worker = unsafe { &mut *self.worker };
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
            let (progressed, yielded) = self.advance_with_deadline(deadline);
            if stop() || yielded {
                return DriverStatus::Yielded;
            }
            if !progressed {
                return status;
            }
        }
    }

    /// Advances initialization and pending calls while respecting `deadline`.
    /// Returns `(progressed, yielded)`.
    fn advance_with_deadline(&mut self, deadline: Option<u64>) -> (bool, bool) {
        let mut progressed = false;
        if let Some(id) = self.init_task
            && let Some(outcome) = self.scheduler.take_root_outcome(id)
        {
            self.init_task = None;
            progressed = true;
            if let RootTaskOutcome::Threw { value, context } = outcome {
                let mut failure = self.init_failure(value);
                if failure.kind == FailureKind::Init && !context.is_null() {
                    let rendered = self.render_value_now(context);
                    if !rendered.is_empty() {
                        failure.context = Some(rendered);
                    }
                }
                self.init_error = Some(failure);
            }
        }
        let ids: Vec<u64> = self.calls.keys().copied().collect();
        for id in ids {
            if let Some(dl) = deadline
                && monotonic_now_ns() >= dl
            {
                return (progressed, true);
            }
            progressed |= self.advance_call(id);
        }
        (progressed, false)
    }

    fn find_func(&self, name: &str) -> Option<*const ExportedFunc> {
        self.funcs
            .iter()
            .find(|f| unsafe { raw_str(f.name_ptr.get(), usize_from_u64(f.name_len)) } == name)
            .map(ptr::from_ref)
    }

    /// Starts exported function `name` with arguments given as JSON: an object
    /// keyed by parameter name, or an array in parameter order.
    pub fn start_call_json(&mut self, name: &str, json_args: &str) -> Result<CallId, EmbedError> {
        let func = self
            .find_func(name)
            .ok_or_else(|| EmbedError::UnknownFunction(name.to_owned()))?;
        // SAFETY: `func` points into the static export table.
        let params = unsafe { func_params(&*func) };
        let parsed: JsonVal = if json_args.trim().is_empty() {
            JsonVal::Object(Vec::new())
        } else {
            parse_json(json_args).map_err(EmbedError::BadArguments)?
        };
        let mut node_args: Vec<Option<JsonVal>> = Vec::with_capacity(params.len());
        match parsed {
            JsonVal::Object(entries) => {
                node_args.resize(params.len(), None);
                let pnames: Vec<&str> = params
                    .iter()
                    .map(|p| unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) })
                    .collect();
                for (k, v) in entries {
                    if let Some(idx) = pnames.iter().position(|&pn| pn == k) {
                        node_args[idx] = Some(v);
                    } else {
                        return Err(EmbedError::BadArguments(format!("unknown parameter `{k}`")));
                    }
                }
            }
            JsonVal::Array(items) => {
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
    /// packed executable receives them after the function or subcommand name.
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

    /// Returns `true` if call `id` has finished (ready to collect with [`Self::call_outcome`]).
    pub fn is_call_finished(&self, id: CallId) -> bool {
        matches!(
            self.calls.get(&id.0).map(|c| &c.phase),
            Some(Phase::Finished(_))
        )
    }

    /// Returns `true` if `id` refers to a known (pending or finished) call.
    pub fn has_call(&self, id: CallId) -> bool {
        self.calls.contains_key(&id.0)
    }

    /// Cancels every active call (including running root tasks and any in-flight
    /// resumable `FromJson`/`ToJson`/`ToString` hook roots and scheduler pins)
    /// and drives one bounded cancellation-cleanup turn so parked native async
    /// operations (such as dynamic module `_finish` loads) run their drop hooks.
    ///
    /// Returns `true` if the cleanup turn yielded and more cancellation work
    /// remains queued.
    pub fn cancel_all_calls(&mut self) -> bool {
        let cancel_job = |scheduler: &Scheduler, job: Job| {
            if let Some(hook) = job.hook {
                scheduler.cancel_root_task(hook);
            }
            if let Some(pin) = job.pin {
                scheduler.unpin_values(pin);
            }
        };
        let calls: Vec<Call> = self.calls.drain().map(|(_, c)| c).collect();
        for call in calls {
            self.scheduler.unpin_values(call.args_pin);
            match call.phase {
                Phase::ParseArgs { job: Some(job), .. }
                | Phase::RenderingResult { job, .. }
                | Phase::RenderingContext { job, .. } => cancel_job(&self.scheduler, job),
                Phase::RenderingError { job, context_pin } => {
                    cancel_job(&self.scheduler, job);
                    if let Some(pin) = context_pin {
                        self.scheduler.unpin_values(pin);
                    }
                }
                Phase::Running(root_id) => {
                    self.scheduler.cancel_root_task(root_id);
                }
                Phase::ParseArgs { job: None, .. } | Phase::Finished(_) => {}
            }
        }
        // Drain only ready cancelled tasks (bounded by a small budget so a
        // misbehaving shielded loop can never hang `close()`), without polling
        // timers/I/O or running unrelated/detached tasks after `close()`.
        // SAFETY: `&mut self` grants exclusive access to the embedding's worker.
        let worker = unsafe { &mut *self.worker };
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
        let call = self.calls.remove(&id.0).expect("checked above");
        self.scheduler.unpin_values(call.args_pin);
        let Phase::Finished(outcome) = call.phase else {
            unreachable!();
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
        node_args: Vec<Option<JsonVal>>,
        mut next: usize,
        mut job: Option<Job>,
    ) -> Result<Phase, Phase> {
        // Wait for static program initialization (`$init`) BEFORE decoding
        // arguments so any custom `FromJson` hook observes initialized globals.
        if let Some(err) = &self.init_error {
            return Ok(Phase::Finished(CallOutcome::Failed(err.clone())));
        }
        if self.init_task.is_some() {
            return Err(Phase::ParseArgs {
                node_args,
                next,
                job,
            });
        }
        // SAFETY: points into the static export table.
        let func = unsafe { &*call.func };
        let params = unsafe { func_params(func) };
        let full = full_codec();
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
                    let ty = params[next].ty.get();
                    if let Some(scalar) = try_decode_scalar(self.worker(), node, ty) {
                        scalar
                    } else if let Some(codec) = full {
                        let node = node.clone();
                        let mut j = self.start_job(|w, step| unsafe {
                            (codec.start_parse)(w, &node, ty, step)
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
                        let ty_ref = if ty.is_null() {
                            &RealizedTy::Unknown
                        } else {
                            // SAFETY: export table types are static.
                            unsafe { &(*ty).ty }
                        };
                        match decode_value_lean(self.worker(), node, ty_ref, 0) {
                            Ok(v) => v,
                            Err(msg) => {
                                let pname = unsafe {
                                    raw_str(
                                        params[next].name_ptr.get(),
                                        usize_from_u64(params[next].name_len),
                                    )
                                };
                                return Ok(Phase::Finished(CallOutcome::Failed(Failure::new(
                                    FailureKind::Arguments,
                                    format!("invalid value for parameter `{pname}`: {msg}"),
                                ))));
                            }
                        }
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
                    let msg = self.render_value_now(exc);
                    return Ok(Phase::Finished(CallOutcome::Failed(Failure::new(
                        FailureKind::Arguments,
                        format!("invalid value for parameter `{pname}`: {msg}"),
                    ))));
                }
                self.scheduler.set_pinned_value(call.args_pin, next, value);
                next += 1;
            }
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
            Some(self.render_value_now(value))
        } else {
            None
        };
        if let Some(codec) = full_codec() {
            // SAFETY: `value` is a live value.
            if unsafe { exceeds_json_limits(self.worker(), value) } {
                return Phase::Finished(CallOutcome::Failed(Failure::new(
                    FailureKind::Render,
                    format!("failed to format return value: {JSON_LIMIT_MESSAGE}"),
                )));
            }
            let job = self.start_job(|w, step| unsafe { (codec.start_stringify)(w, value, step) });
            return Phase::RenderingResult { job, display };
        }
        let mut json = String::new();
        match unsafe { encode_value_json_lean(self.worker(), value, &mut json) } {
            Ok(()) => {
                let display = Some(display.unwrap_or_else(|| json.clone()));
                Phase::Finished(CallOutcome::Returned { json, display })
            }
            Err(msg) => Phase::Finished(CallOutcome::Failed(Failure::new(
                FailureKind::Render,
                format!("failed to format return value: {msg}"),
            ))),
        }
    }

    fn finish_render_result(&mut self, rendered: Value, display: Option<String>) -> CallOutcome {
        if let Some((exc, _)) = self.worker().take_exception() {
            let msg = self.render_value_now(exc);
            return CallOutcome::Failed(Failure::new(
                FailureKind::Render,
                format!("failed to format return value: {msg}"),
            ));
        }
        let json = unsafe { read_str(rendered) }.unwrap_or("").to_owned();
        let display = Some(display.unwrap_or_else(|| json.clone()));
        CallOutcome::Returned { json, display }
    }

    /// Spawns a single class `ToString` hook as a tail-call `Job` (no resumable
    /// driver needed) when `value` is an instance whose class overrides `ToString`.
    fn try_start_direct_to_string(&mut self, value: Value) -> Option<Job> {
        let cls = unsafe { instance_class_ref(value) }?;
        let hook_ptr = lookup_class_hook(self.worker(), cls, HookKind::ToString)?;
        let n_targs = if unsafe { value_layout(value) } == Some(ObjectLayout::Instance) {
            usize::from(*cls.type_args())
        } else {
            0
        };
        let type_args = if n_targs == 0 {
            Vec::new()
        } else {
            let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(value)) };
            (0..n_targs)
                .map(|i| unsafe { (*slots.add(i)).get_relaxed() })
                .collect()
        };
        // SAFETY: class hook adapter has `TrampolineFn` signature.
        let trampoline: TrampolineFn = unsafe { std::mem::transmute(hook_ptr) };
        let hook = unsafe {
            self.scheduler
                .spawn_root_task(trampoline, vec![value], type_args)
        };
        Some(Job {
            status: HOOK_STEP_TAIL_CALL,
            pin: None,
            hook: Some(hook),
        })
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
        if let Some(codec) = full_codec() {
            let job = self.start_job(|w, step| unsafe { (codec.start_to_string)(w, value, step) });
            return Phase::RenderingError { job, context_pin };
        }
        if let Some(job) = self.try_start_direct_to_string(value) {
            return Phase::RenderingError { job, context_pin };
        }
        let message = self.render_value_now(value);
        self.finish_render_error_text(message, context_pin)
    }

    fn finish_render_error(&mut self, rendered: Value, context_pin: Option<u64>) -> Phase {
        let message = if self.worker().take_exception().is_some() {
            unprintable()
        } else {
            unsafe { read_str(rendered) }.unwrap_or("").to_owned()
        };
        self.finish_render_error_text(message, context_pin)
    }

    fn finish_render_error_text(&mut self, message: String, context_pin: Option<u64>) -> Phase {
        let Some(pin) = context_pin else {
            return Phase::Finished(CallOutcome::Failed(Failure::new(
                FailureKind::Uncaught,
                message,
            )));
        };
        let context = self.scheduler.unpin_values(pin)[0];
        if let Some(codec) = full_codec() {
            let job =
                self.start_job(|w, step| unsafe { (codec.start_to_string)(w, context, step) });
            return Phase::RenderingContext { job, message };
        }
        if let Some(job) = self.try_start_direct_to_string(context) {
            return Phase::RenderingContext { job, message };
        }
        let rendered_ctx = {
            let s = self.render_value_now(context);
            (!s.is_empty()).then_some(s)
        };
        let mut failure = Failure::new(FailureKind::Uncaught, message);
        failure.context = rendered_ctx;
        Phase::Finished(CallOutcome::Failed(failure))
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
        let message = self.render_value_now(exc);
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
    fn render_value_now(&mut self, value: Value) -> String {
        let worker = self.worker();
        // SAFETY: `value` is a live value.
        unsafe { format_value_display_lean(worker, value) }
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
            let Some(codec) = full_codec() else {
                job.status = HOOK_STEP_DONE;
                job.pin = Some(self.scheduler.pin_values(vec![ret]));
                continue;
            };
            let mut step = HookStepOut::ZERO;
            let worker = self.worker();
            // SAFETY: resumes the step with the hook's result.
            job.status =
                unsafe { (codec.driver_resume)(worker, pinned[0], pinned[1], ret, &mut step) };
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

/// Fast path for simple scalar parameter types (`null`, `bool`, `int`, `float`, `string`)
/// avoiding resumable JSON driver overhead on the happy path. Falls back to `None` on
/// type mismatch so the full/lean JSON decoder produces the exact diagnostic error.
fn try_decode_scalar(
    worker: &mut OSWorker,
    node: &JsonVal,
    ty: *const TypeObject,
) -> Option<Value> {
    if ty.is_null() {
        return None;
    }
    // SAFETY: export table types are static.
    let realized = unsafe { &(*ty).ty };
    match (realized, node) {
        (RealizedTy::Null, JsonVal::Null) => Some(Value::NULL),
        (RealizedTy::Bool, JsonVal::Bool(b)) => Some(Value::boolean(*b)),
        (RealizedTy::Int, JsonVal::Int(n)) => Some(Value::int(*n)),
        (RealizedTy::Float, JsonVal::Float(f)) => Some(Value::float(*f)),
        (RealizedTy::Float, JsonVal::Int(n)) =>
        {
            #[allow(clippy::cast_precision_loss)]
            Some(Value::float(*n as f64))
        }
        (RealizedTy::String, JsonVal::String(s)) => Some(worker.alloc_string_val(s)),
        _ => None,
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
fn cli_value_node(raw: &str, ty: *const TypeObject) -> Result<JsonVal, String> {
    if ty.is_null() {
        return Ok(JsonVal::String(raw.to_owned()));
    }
    // SAFETY: export table types are static.
    let ty = unsafe { &(*ty).ty };
    let json_or_string = || parse_json(raw).unwrap_or_else(|_| JsonVal::String(raw.to_owned()));
    match ty {
        RealizedTy::String | RealizedTy::Literal(..) | RealizedTy::Enum(_) => {
            Ok(JsonVal::String(raw.to_owned()))
        }
        RealizedTy::Null if raw == "null" => Ok(JsonVal::Null),
        RealizedTy::Null => Err(format!("expected `null`, got `{raw}`")),
        RealizedTy::Bool => match raw {
            "true" | "1" => Ok(JsonVal::Bool(true)),
            "false" | "0" => Ok(JsonVal::Bool(false)),
            _ => Err(format!("expected `true` or `false`, got `{raw}`")),
        },
        RealizedTy::Int => raw
            .parse::<i64>()
            .map(JsonVal::Int)
            .map_err(|e| format!("expected integer: {e}")),
        RealizedTy::Float => {
            let f = raw
                .parse::<f64>()
                .map_err(|e| format!("expected float: {e}"))?;
            if f.is_finite() {
                Ok(JsonVal::Float(f))
            } else {
                Ok(JsonVal::String(raw.to_owned()))
            }
        }
        RealizedTy::Union(members) if raw == "null" && members.iter().any(RealizedTy::is_null) => {
            Ok(JsonVal::Null)
        }
        _ => Ok(json_or_string()),
    }
}

/// Returns `true` if `argv` requests `--help` / `-h` for a parameterized target
/// (matching native `cli_entry::parse_cli_arguments` semantics).
///
/// Parameterless targets own their entire argv via `baml.sys.argv()`, so this
/// returns `false` when `func.param_count == 0`.
///
/// # Safety
/// `func` must point to valid static export-table descriptors.
pub unsafe fn cli_requests_help(func: &ExportedFunc, argv: &[String]) -> bool {
    if func.param_count == 0 || func.params_ptr.is_null() {
        return false;
    }
    let param_count = usize::try_from(func.param_count).unwrap_or(0);
    let params = unsafe { std::slice::from_raw_parts(func.params_ptr.get(), param_count) };
    let index = |name: &str| params.iter().position(|p| param_name(p) == name);
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--help" || arg == "-h" {
            return true;
        }
        if arg == "--json-args" {
            if argv.get(i + 1).is_some_and(|v| !v.starts_with("--")) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if arg.starts_with("--json-args=") {
            i += 1;
            continue;
        }
        if let Some(body) = arg.strip_prefix("--") {
            if body.contains('=') {
                i += 1;
                continue;
            }
            if let Some(idx) = index(body) {
                let bool_like = !params[idx].ty.get().is_null()
                    && is_bool_like(unsafe { &(*params[idx].ty.get()).ty });
                let next = argv.get(i + 1);
                if bool_like && next.is_none_or(|n| n.starts_with("--")) {
                    i += 1;
                } else if next.is_some_and(|n| !n.starts_with("--")) {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
        }
        i += 1;
    }
    false
}

/// Formats per-target CLI usage text matching native `cli_entry::print_func_usage`.
///
/// # Safety
/// `func` must point to valid static export-table descriptors.
pub unsafe fn format_func_usage(
    prog_name: &str,
    subcommand: Option<&str>,
    func: &ExportedFunc,
) -> String {
    use std::fmt::Write as _;

    let name_len = usize::try_from(func.name_len).unwrap_or(0);
    let fname = unsafe {
        std::str::from_utf8(std::slice::from_raw_parts(func.name_ptr.get(), name_len)).unwrap_or("")
    };
    let doc = if func.doc_len == 0 || func.doc_ptr.is_null() {
        ""
    } else {
        let doc_len = usize::try_from(func.doc_len).unwrap_or(0);
        unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(func.doc_ptr.get(), doc_len))
                .unwrap_or("")
        }
    };
    let mut out = String::new();
    if let Some(sub) = subcommand {
        let _ = writeln!(
            out,
            "Usage: {prog_name} {sub} [OPTIONS]  (function: {fname})"
        );
    } else {
        let _ = writeln!(out, "Usage: {prog_name} [OPTIONS]  (function: {fname})");
    }
    if !doc.is_empty() {
        let _ = writeln!(out, "\n{doc}");
    }
    let params = if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        let param_count = usize::try_from(func.param_count).unwrap_or(0);
        unsafe { std::slice::from_raw_parts(func.params_ptr.get(), param_count) }
    };
    if !params.is_empty() {
        let _ = writeln!(out, "\nOptions:");
        for p in params {
            let pname = param_name(p);
            let ty_desc = if p.ty.get().is_null() {
                "any"
            } else {
                match unsafe { &(*p.ty.get()).ty } {
                    RealizedTy::Null => "null",
                    RealizedTy::Bool => "bool",
                    RealizedTy::Int => "int",
                    RealizedTy::Float => "float",
                    RealizedTy::String => "string",
                    RealizedTy::Uint8Array => "uint8array",
                    RealizedTy::Bigint => "bigint",
                    RealizedTy::Class(..) => "json-object",
                    RealizedTy::Enum(..) | RealizedTy::EnumVariant(..) => "enum",
                    RealizedTy::Interface(..) => "interface",
                    RealizedTy::List(..) => "json-array",
                    RealizedTy::Map { .. } => "json-map",
                    RealizedTy::Tuple(..) => "json-tuple",
                    RealizedTy::Union(members) => {
                        if members.len() == 2 && members.iter().any(RealizedTy::is_null) {
                            "optional"
                        } else {
                            "union"
                        }
                    }
                    RealizedTy::Literal(..) => "literal",
                    RealizedTy::Function { .. } => "function",
                    RealizedTy::Future(..) => "future",
                    RealizedTy::Unknown
                    | RealizedTy::Resource
                    | RealizedTy::PromptAst
                    | RealizedTy::TypeAlias(..) => "json",
                    RealizedTy::Never => "never",
                    RealizedTy::Type => "type",
                }
            };
            let opt = if p.has_default != 0 {
                " [default]"
            } else {
                " (required)"
            };
            let _ = writeln!(out, "  --{pname} <{ty_desc}>{opt}");
        }
    }
    let _ = write!(
        out,
        "\n  --json-args <JSON>  Pass all parameters as a JSON object\n  -h, --help          Show this help message"
    );
    out
}

/// Parses packed-executable style arguments into one JSON node per
/// parameter (`None` for a defaulted parameter that was not given).
fn cli_nodes(params: &[ExportedParam], argv: &[String]) -> Result<Vec<Option<JsonVal>>, String> {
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
            let parsed =
                parse_json(&raw).map_err(|e| format!("invalid `--json-args` JSON: {e}"))?;
            let JsonVal::Object(entries) = parsed else {
                return Err("`--json-args` must be a JSON object".into());
            };
            if let Some((k, _)) = entries.iter().find(|(k, _)| index(k).is_none()) {
                return Err(format!("unknown parameter `{k}` in `--json-args`"));
            }
            Some(entries)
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
        } else if let Some((_, node)) = json_obj
            .as_ref()
            .and_then(|entries| entries.iter().rev().find(|(k, _)| k == name))
        {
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
