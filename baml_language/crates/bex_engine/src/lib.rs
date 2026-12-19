#![warn(clippy::disallowed_methods)]
#![allow(unsafe_code)]

mod bex_work;
mod conversion;
mod function_call_context;
mod future;
pub mod gc_settings;
mod hydrate;
pub use future::LeakedFuture;
#[cfg(not(target_arch = "wasm32"))]
mod host_instrumentation;
mod invocation;
mod json_arguments;
#[cfg(not(target_arch = "wasm32"))]
pub use btel_snapshot::host::HostValue as HostCapture;
#[cfg(not(target_arch = "wasm32"))]
pub use host_instrumentation::{
    CallbackHostInvocation, HostCallSite, HostDefinition, HostInvocation, capture_callback_inputs,
};
pub use json_arguments::JsonArgumentsError;
pub mod logger;
#[cfg(not(target_arch = "wasm32"))]
mod telemetry;
#[cfg(not(target_arch = "wasm32"))]
pub use bcs_api::diagnostics::Diagnostic as CloudAuthorizationFailure;
mod thread;
#[cfg(not(target_arch = "wasm32"))]
pub use btel_types::ProcessStatus;
#[cfg(all(not(target_arch = "wasm32"), feature = "telemetry_diagnostics"))]
pub use telemetry::append_diagnostics_line;
#[cfg(not(target_arch = "wasm32"))]
pub use telemetry::{BuildProvider, TelemetryRecording};
mod task_report;
pub use task_report::{StuckTask, TaskReport, Waiting, WaitsOn};
mod telemetry_network;
mod telemetry_state;
pub mod trace_heap;
mod trace_value_encode;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    num::NonZeroU64,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use ::bex_heap::{HeapPermit as _, Tlab};
use ::bex_vm_types::{RootHaver, RootHaverExt, types::FutureId};
use ::core::sync::atomic::AtomicBool;
use async_trait::async_trait;
#[cfg(target_arch = "wasm32")]
pub use bex_events::ids::configure_workerd_runtime;
pub use bex_events::{
    FunctionMetadataTable, ProgramMetadata,
    ids::{BexThreadId, EngineId, FunctionId, ProcessEuid, ProgramId},
};
pub use bex_external_types::{
    BexExternalValue, RuntimeTy, TypeName, UnionMetadata, WireFunctionParamTy, WireHead, WireTy,
};
use bex_heap::BexHeap;
pub use bex_heap::GcStats;
pub use bex_heap::{ActiveHeapPermit, HeapGuard, HeapPermitManager, InactiveHeapPermit};
use bex_vm::{BexVm, VmEventSourceLocation, VmExecState};
use bex_vm_types::{
    Admission, AdmissionTicket, FunctionMeta, FunctionOrigin, GlobalPool, HeapPtr, LimitSet,
    Object, RealizedTy, SharedGlobals, SysOp, Value, ValueKind, VmGlobals,
};
pub use function_call_context::{
    BoundaryContext, BoundaryStorageContext, FunctionCallContext, FunctionCallContextBuilder,
    InheritedInvocationState, InvocationCapture,
};
pub use gc_settings::{GcConfig, GcConfigError};
use indexmap::IndexMap;
use invocation::PreparedInvocation;
pub use sys_types::{CallId, ClassDefinition, ClassFieldDefinition};
use sys_types::{OpError, SysOpResult};
use telemetry_state::EngineTelemetry;
use thiserror::Error;
pub use tokio_util::sync::CancellationToken;

type RuntimeMountMap =
    IndexMap<bex_vm_types::RuntimePackageIdentity, bex_vm_types::RuntimePackageMount>;

struct PendingRuntimeCompile {
    request: bex_vm_types::RuntimeCompileRequest,
    pins: IndexMap<String, bex_external_types::Handle>,
}

pub trait RuntimeCompiler: Send + Sync + 'static {
    fn compile(
        &self,
        request: bex_vm_types::RuntimeCompileRequest,
    ) -> Result<bex_vm::RuntimeCompileArtifact, Vec<bex_vm_types::RuntimeCompileDiagnostic>>;

    fn declaration_fingerprints(
        &self,
        files: &IndexMap<String, String>,
    ) -> bex_vm_types::DeclFingerprints;
}

struct RuntimeSchemaOverlay {
    classes: indexmap::IndexMap<::sys_types::DefKey, sys_types::ClassDefinition>,
    enums: indexmap::IndexMap<::sys_types::DefKey, sys_types::EnumDefinition>,
}

struct GcCheckGuard<'a>(&'a AtomicBool);
impl Drop for GcCheckGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct ParkFlag {
    raised: Arc<AtomicBool>,
    open_requests: std::sync::Mutex<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
struct ParkRequestGuard {
    flag: Arc<ParkFlag>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ParkRequestGuard {
    fn new(flag: Arc<ParkFlag>) -> Self {
        let mut open = flag
            .open_requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *open += 1;
        flag.raised.store(true, Ordering::Relaxed);
        drop(open);
        Self { flag }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ParkRequestGuard {
    fn drop(&mut self) {
        let mut open = self
            .flag
            .open_requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *open -= 1;
        self.flag.raised.store(*open > 0, Ordering::Relaxed);
    }
}

struct AbortOnCollectionUnwind;

impl Drop for AbortOnCollectionUnwind {
    fn drop(&mut self) {
        if std::thread::panicking() {
            std::process::abort();
        }
    }
}

use crate::logger::{TraceLogMetadata, TraceLogger};
pub use crate::{
    future::{FutureManager, FutureManagerGuard, FutureManagerInner},
    thread::{BexThread, TaskCancel},
};

#[derive(Default)]
struct RuntimeTypeOverlay {
    class_definitions: indexmap::IndexMap<::sys_types::DefKey, sys_types::ClassDefinition>,
    class_handles: indexmap::IndexMap<::sys_types::DefKey, bex_external_types::Handle>,
    enum_definitions: indexmap::IndexMap<::sys_types::DefKey, sys_types::EnumDefinition>,
    enum_handles: indexmap::IndexMap<::sys_types::DefKey, bex_external_types::Handle>,
    llm_shapes: indexmap::IndexMap<::sys_types::SapTy, ::sys_types::SapTy>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnhandledSpawnError {
    pub report_id: usize,
    pub value: BexExternalValue,
    pub trace: Vec<bex_vm::StackFrame>,
    pub cancelled: bool,
    pub is_panic: bool,
}

impl UnhandledSpawnError {
    pub fn into_engine_error(self) -> EngineError {
        EngineError::UnhandledThrow {
            value: Box::new(self.value),
            trace: self.trace,
            is_panic: self.is_panic,
        }
    }
}

pub type UnhandledSpawnErrorHandler = Arc<dyn Fn(UnhandledSpawnError) + Send + Sync + 'static>;

#[derive(Clone)]
enum RootedUnhandledValue {
    Inline(Value),
    Handle(bex_external_types::Handle),
}

struct RootedPendingFinalizer {
    instance: bex_external_types::Handle,
    cleanup: bex_external_types::Handle,
}

struct FinalizerQueue {
    next_id: u64,
    pending: BTreeMap<u64, RootedPendingFinalizer>,
    in_flight: rustc_hash::FxHashSet<u64>,
}

const EXPLICIT_COLLECTION: &str = "explicit";

struct InFlightFinalizerGuard<'a> {
    engine: &'a BexEngine,
    id: u64,
}

impl Drop for InFlightFinalizerGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .engine
            .finalizers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.in_flight.remove(&self.id);
        drop(state);
        self.engine.finalizer_done.notify_waiters();
    }
}

struct ClaimedFinalizers<'a> {
    engine: &'a BexEngine,
    items: BTreeMap<u64, RootedPendingFinalizer>,
}

impl Drop for ClaimedFinalizers<'_> {
    fn drop(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let mut state = self
            .engine
            .finalizers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in self.items.keys() {
            state.in_flight.remove(id);
        }
        state.pending.append(&mut self.items);
        drop(state);
        self.engine.finalizer_done.notify_waiters();
    }
}

#[derive(Clone)]
struct RootedUnhandledSpawnError {
    report_id: usize,
    value: RootedUnhandledValue,
    trace: Vec<bex_vm::StackFrame>,
    cancelled: bool,
}

struct UnhandledSpawnState {
    handler: Option<UnhandledSpawnErrorHandler>,
    queued: VecDeque<UnhandledSpawnError>,
    delivering: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngineLifecycle {
    Running,
    Closing,
    Closed,
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum ThreadOutcome {
    RootValue(BexExternalValue),
    SettledChild(bex_vm::telemetry::InvocationOutcome),
}

#[derive(Debug, Clone)]
pub struct UserFunctionInfo {
    pub qualified_name: String,
    pub display_name: String,
    pub origin: FunctionOrigin,
    pub param_names: Vec<String>,
    pub param_types: Vec<RuntimeTy>,
    pub param_has_default: Vec<bool>,
    pub return_type: RuntimeTy,
    pub display_type_params: Vec<String>,
    pub display_param_types: Vec<String>,
    pub display_return_type: String,
    pub source_file: String,
    pub is_llm: bool,
}

pub struct UserFunctionCatalog {
    functions: HashMap<String, Option<UserFunctionInfo>>,
}

impl UserFunctionCatalog {
    pub fn from_program(program: &bex_vm_types::Program) -> Result<Self, EngineError> {
        let names = program.host_declaration_names();
        Ok(Self {
            functions: program
                .rendered_callables()
                .into_iter()
                .map(|(name, callable)| {
                    let info = match &program.objects[callable.object] {
                        Object::Function(func)
                            if func.origin.is_user_callable()
                                && matches!(func.kind, bex_vm_types::FunctionKind::Bytecode) =>
                        {
                            Some(UserFunctionInfo::from_function(&name, func, &mut |ty| {
                                ty.try_map_heads(&mut |head| names.type_head_name(head))
                                    .map_err(|head| EngineError::TypeMismatch {
                                        message: format!(
                                            "type names an unnameable declaration: {head}"
                                        ),
                                    })
                            })?)
                        }
                        _ => None,
                    };
                    Ok((name, info))
                })
                .collect::<Result<_, EngineError>>()?,
        })
    }

    pub fn find_user_function(&self, name: &str) -> Option<UserFunctionInfo> {
        let (_, info) = sys_types::resolve_name(&self.functions, name).found()?;
        info.clone()
    }

    pub fn user_functions(&self) -> Vec<UserFunctionInfo> {
        self.functions.values().filter_map(Clone::clone).collect()
    }
}

impl UserFunctionInfo {
    fn from_function<E>(
        name: &str,
        func: &bex_vm_types::Function,
        to_wire_ty: &mut impl FnMut(&bex_vm_types::RuntimeTy) -> Result<RuntimeTy, E>,
    ) -> Result<Self, E> {
        let display_param_types = if func.display_param_types.len() == func.param_names.len() {
            func.display_param_types.clone()
        } else {
            func.param_types.iter().map(ToString::to_string).collect()
        };
        let display_return_type = if func.display_return_type.is_empty() {
            func.return_type.to_string()
        } else {
            func.display_return_type.clone()
        };
        Ok(Self {
            qualified_name: name.to_string(),
            display_name: name.strip_prefix("user.").unwrap_or(name).to_string(),
            origin: func.origin,
            param_names: func.param_names.clone(),
            param_types: func
                .param_types
                .iter()
                .map(|t| to_wire_ty(&declared_symbolic(t, func)))
                .collect::<Result<_, E>>()?,
            param_has_default: func.param_has_default.clone(),
            return_type: to_wire_ty(&declared_symbolic(&func.return_type, func))?,
            display_type_params: func.display_type_params.clone(),
            display_param_types,
            display_return_type,
            source_file: func.source_file.clone(),
            is_llm: matches!(func.body_meta, Some(bex_vm_types::FunctionMeta::Llm)),
        })
    }
}

pub struct BexCallResult {
    pub value: Result<BexExternalValue, EngineError>,
}

#[derive(Clone)]
struct LogCaptureContext {
    boundary_id: bex_events::ids::BoundaryId,
    logger: TraceLogger,
}

#[derive(Debug, Clone)]
pub enum BexCallArg {
    Provided(Box<BexExternalValue>),
    OmittedDefault,
}

enum SentArgs {
    Host(Vec<BexCallArg>),
    Runtime(Vec<sys_types::OpValue>),
}

impl SentArgs {
    fn len(&self) -> usize {
        match self {
            SentArgs::Host(args) => args.len(),
            SentArgs::Runtime(args) => args.len(),
        }
    }

    fn is_omitted(&self, idx: usize) -> bool {
        match self {
            SentArgs::Host(args) => matches!(args.get(idx), Some(BexCallArg::OmittedDefault)),
            SentArgs::Runtime(_) => false,
        }
    }

    fn handle(&self, idx: usize) -> Option<&bex_external_types::Handle> {
        let value = match self {
            SentArgs::Host(args) => match args.get(idx)? {
                BexCallArg::Provided(value) => value.as_ref(),
                BexCallArg::OmittedDefault => return None,
            },
            SentArgs::Runtime(args) => match args.get(idx)? {
                sys_types::OpValue::External(value) => value,
                sys_types::OpValue::RustInstance { .. } | sys_types::OpValue::Instance { .. } => {
                    return None;
                }
            },
        };
        match value {
            BexExternalValue::Handle(handle)
            | BexExternalValue::Adt(bex_external_types::BexExternalAdt::TaggedHeapHandle {
                heap_handle: handle,
                ..
            }) => Some(handle),
            _ => None,
        }
    }
}

enum CallableArgs {
    Positional(Vec<BexExternalValue>),
    Named {
        required: indexmap::IndexMap<String, BexExternalValue>,
        optional: indexmap::IndexMap<String, BexExternalValue>,
    },
    Runtime(Vec<sys_types::OpValue>),
}

#[derive(Clone)]
struct ActiveCall {
    cancel: TaskCancel,
    pending: bool,
    frame: Option<(
        btel_types::context::Context,
        Option<bex_vm::telemetry::ThreadSpawnContext>,
        u64,
        bool,
        u64,
    )>,
}

struct RootCallWork {
    work_guard: bex_work::BexWorkGuard,
    engine: Arc<BexEngine>,
    call_id: CallId,
    reserved_id: Option<btel_types::TelemetryId>,
}

struct SpawnedWork<F> {
    future: F,
    work_guard: bex_work::BexWorkGuard,
}

impl<F: std::future::Future> SpawnedWork<F> {
    fn new(work_guard: bex_work::BexWorkGuard, future: F) -> Self {
        Self { future, work_guard }
    }

    async fn run(self) -> F::Output {
        let result = self.future.await;
        drop(self.work_guard);
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn(self)
    where
        F: Send + 'static,
        F::Output: Send + 'static,
    {
        tokio::spawn(self.run());
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(self)
    where
        F: std::future::Future<Output = ()> + 'static,
    {
        wasm_bindgen_futures::spawn_local(self.run());
    }
}

struct ShutdownGuard {
    engine: Arc<BexEngine>,
    completed: bool,
}

impl ShutdownGuard {
    fn complete(mut self) {
        *self
            .engine
            .lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = EngineLifecycle::Closed;
        self.completed = true;
        self.engine.bex_work.close();
        self.engine.lifecycle_changed.notify_waiters();
    }
}

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut lifecycle = self
            .engine
            .lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *lifecycle == EngineLifecycle::Closing {
            *lifecycle = EngineLifecycle::Running;
            self.engine.bex_work.resume();
        }
        drop(lifecycle);
        self.engine.lifecycle_changed.notify_waiters();
    }
}

impl RootCallWork {
    fn register(
        engine: Arc<BexEngine>,
        call_id: CallId,
        cancel: TaskCancel,
        reservation: Option<&bex_vm_types::trace::ReservedSpanData>,
    ) -> Result<Self, EngineError> {
        Self::register_with_cancellation_check(engine, call_id, cancel, reservation, true)
    }

    fn register_with_cancellation_check(
        engine: Arc<BexEngine>,
        call_id: CallId,
        cancel: TaskCancel,
        reservation: Option<&bex_vm_types::trace::ReservedSpanData>,
        reject_cancelled: bool,
    ) -> Result<Self, EngineError> {
        let lifecycle = engine
            .lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *lifecycle != EngineLifecycle::Running {
            return Err(EngineError::ShuttingDown);
        }
        let mut map = engine
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match map.get(&call_id) {
            Some(existing) if existing.pending => {
                map.remove(&call_id);
                return Err(cancelled_unhandled_throw());
            }
            Some(_) => return Err(EngineError::DuplicateCallId { call_id }),
            None => {}
        }
        if reject_cancelled && cancel.is_cancelled() {
            return Err(cancelled_unhandled_throw());
        }
        map.reserve(1);
        let work_guard = engine.bex_work.register_work();
        let reserved_id = reservation
            .map(|reservation| {
                reservation
                    .attach(engine.trace_scope)
                    .map_err(|error| EngineError::TypeMismatch {
                        message: format!("invalid trace reservation: {error:?}"),
                    })
            })
            .transpose()?;
        map.insert(
            call_id,
            ActiveCall {
                cancel,
                pending: false,
                frame: None,
            },
        );
        drop(map);
        drop(lifecycle);
        let registration = Self {
            work_guard,
            engine,
            call_id,
            reserved_id,
        };
        #[cfg(not(target_arch = "wasm32"))]
        registration.engine.ensure_idle_gc_worker();
        Ok(registration)
    }

    fn reserve_cancelled(engine: &BexEngine, call_id: CallId) {
        let lifecycle = engine
            .lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut map = engine
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match map.get(&call_id) {
            Some(existing) => existing.cancel.cancel(),
            None if *lifecycle == EngineLifecycle::Running => {
                let cancel = TaskCancel::detached([]);
                cancel.cancel();
                map.insert(
                    call_id,
                    ActiveCall {
                        cancel,
                        pending: true,
                        frame: None,
                    },
                );
            }
            None => {}
        }
        drop(map);
        drop(lifecycle);
    }
}

impl Drop for RootCallWork {
    fn drop(&mut self) {
        let mut map = self
            .engine
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.remove(&self.call_id);
        let no_active_calls = map.values().all(|call| call.pending);
        drop(map);
        if no_active_calls {
            self.engine.lifecycle_changed.notify_waiters();
        }
    }
}

struct CancelPendingSwaps<'a>(&'a BexHeap);

impl Drop for CancelPendingSwaps<'_> {
    fn drop(&mut self) {
        self.0.hotswap_cancel_pending();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HotswapError {
    #[error(
        "hot swapping is off: start with `baml run --hot`, or set `EngineConfig::hotswap_baseline` after `baml_env::set_hotswap_enabled`"
    )]
    Disabled,
    #[error("hot swapping needs a runtime compiler, and none is installed")]
    NoCompiler,
    #[error("the new source does not compile: {0}")]
    Compile(String),
    #[error("{}", .0.join("; "))]
    Rejected(Vec<String>),
    #[error("a changed client failed to build: {0}")]
    Initializer(String),
}

#[derive(Debug, PartialEq, Error, Clone)]
pub enum EngineError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("{0}")]
    CloudAuthorization(Box<CloudAuthorizationFailure>),

    #[error("BAML engine is shutting down")]
    ShuttingDown,

    #[error("Function call with ID {call_id} not found")]
    FunctionCallNotFound { call_id: CallId },

    #[error("Future with ID {future_id} not found")]
    FutureNotFound { future_id: FutureId },

    #[error("Function not found: {name}")]
    FunctionNotFound { name: String },

    #[error("Function `{name}` is not invokable as an entry point (kind: {kind})")]
    NotInvokableAsEntry { name: String, kind: String },

    #[error("VM internal error: {0}")]
    VmInternalError(bex_vm::errors::VmInternalError),

    #[error("{}", format_vm_internal_error(source, trace))]
    TracedVmInternalError {
        source: bex_vm::errors::VmInternalError,
        trace: Vec<bex_vm::StackFrame>,
    },

    #[error("{}", format_unhandled_throw(value, trace))]
    UnhandledThrow {
        value: Box<BexExternalValue>,
        trace: Vec<bex_vm::StackFrame>,
        is_panic: bool,
    },

    #[error("baml.sys.exit({code})")]
    Exit { code: i64 },

    #[error("Cannot convert object of type {type_name}")]
    CannotConvert { type_name: String },

    #[error("Type mismatch: {message}")]
    TypeMismatch { message: String },

    #[error("Schema inconsistency: {message}")]
    SchemaInconsistency { message: String },

    #[cfg(feature = "heap_debug")]
    #[error("Snapshot not possible for type: {type_name}")]
    CannotSnapshot { type_name: String },

    #[error("A function call with ID {call_id} is already in progress")]
    DuplicateCallId { call_id: CallId },

    #[error("Package initialization failed: {0}")]
    InitFailed(String),

    #[error("{0}")]
    Other(String),
}

fn format_vm_internal_error(
    err: &bex_vm::errors::VmInternalError,
    trace: &[bex_vm::StackFrame],
) -> String {
    use std::fmt::Write;
    let mut out = bex_vm::format_traceback(
        trace
            .iter()
            .map(|f| (f.file_path.as_str(), f.error_line, f.function_name.as_str())),
    );
    write!(out, "VM internal error: {err}").unwrap();
    out
}

fn extract_exit_code(value: &BexExternalValue) -> Option<i64> {
    match value {
        BexExternalValue::Instance {
            class_name, fields, ..
        } if class_name == bex_vm_types::PanicClass::Exit.fqn() => match fields.get("code")? {
            BexExternalValue::Int(code) => Some(*code),
            _ => None,
        },
        _ => None,
    }
}

fn describe_init_failure(
    heap: &Arc<BexHeap>,
    permit: bex_heap::PermitProof<'_>,
    package: &str,
    error: &bex_vm::errors::VmError,
    global_names: &HashMap<usize, String>,
) -> String {
    use bex_vm::errors::VmError;
    let trace: &[bex_vm::StackFrame] = match error {
        VmError::ThrownUnhandled { trace, .. } | VmError::TracedInternalError { trace, .. } => {
            trace
        }
        VmError::Thrown(_) | VmError::InternalError(_) => &[],
    };
    let global = init_global_on_stack(trace);
    let detail = match error {
        VmError::ThrownUnhandled { value, trace } => {
            let value = conversion::owned_external_value(heap, permit, *value);
            format_unhandled_throw(&value, trace)
        }
        VmError::TracedInternalError {
            source: bex_vm::errors::VmInternalError::GlobalReadBeforeInit { slot },
            trace,
        } => {
            use std::fmt::Write;
            let mut out = bex_vm::format_traceback(
                trace
                    .iter()
                    .map(|f| (f.file_path.as_str(), f.error_line, f.function_name.as_str())),
            );
            let read = global_names.get(&slot.raw()).map_or_else(
                || format!("slot {}", slot.raw()),
                |name| format!("`{name}`"),
            );
            write!(
                out,
                "global {read} was read before its initializer ran — globals are initialized \
                 in dependency order, but this read goes through a call the compiler cannot \
                 follow (a virtual interface method or a function value); reach it directly \
                 from the initializer, or move the read into the function that needs it"
            )
            .unwrap();
            out
        }
        VmError::TracedInternalError { source, trace } => format_vm_internal_error(source, trace),
        other => other.to_string(),
    };
    match global {
        Some(global) => format!(
            "`$init` of package `{package}` failed while initializing global `{global}`:\n{detail}"
        ),
        None => format!("`$init` of package `{package}` failed: {detail}"),
    }
}

fn permit_before_any_collector<T: RootHaver + 'static>(
    manager: &HeapPermitManager,
    holder: T,
) -> InactiveHeapPermit<T> {
    manager.try_new_permit(holder).unwrap_or_else(|_| {
        unreachable!("no collector exists during engine construction, so no guard holds the heap")
    })
}

fn acquire_before_any_collector<T: RootHaver>(
    permit: InactiveHeapPermit<T>,
) -> ActiveHeapPermit<T> {
    permit.try_acquire().unwrap_or_else(|_| {
        unreachable!("no collector exists during engine construction, so a permit is free")
    })
}

fn init_global_on_stack(trace: &[bex_vm::StackFrame]) -> Option<&str> {
    trace
        .iter()
        .rev()
        .find_map(|frame| bex_vm_types::init_let_helper_global(&frame.function_name))
}

fn describe_init_suspension(
    package: &str,
    state: &VmExecState,
    trace: &[bex_vm::StackFrame],
) -> String {
    let what = match state {
        VmExecState::Await(_) | VmExecState::AwaitAny(_) => {
            "waited on a future (`await`)".to_string()
        }
        VmExecState::Spawn { .. } => "launched a task (`spawn`)".to_string(),
        VmExecState::SysOp { operation, .. } => format!("performed io (`{operation:?}`)"),
        _ => "yielded to the engine".to_string(),
    };
    let traceback = bex_vm::format_traceback(
        trace
            .iter()
            .map(|f| (f.file_path.as_str(), f.error_line, f.function_name.as_str())),
    );
    let subject = match init_global_on_stack(trace) {
        Some(global) => format!("the initializer of global `{global}`"),
        None => "a top-level initializer".to_string(),
    };
    format!(
        "`$init` of package `{package}` failed: {subject} {what}, which cannot run while \
         the program starts — globals are evaluated once, before anything can be scheduled or \
         waited on\n{traceback}"
    )
}

fn format_unhandled_throw(value: &BexExternalValue, trace: &[bex_vm::StackFrame]) -> String {
    use std::fmt::Write;
    let mut out = bex_vm::format_traceback(trace.iter().map(|loc| {
        (
            loc.file_path.as_str(),
            loc.error_line,
            loc.function_name.as_str(),
        )
    }));
    write!(out, "uncaught throw: {}", value.render_readable()).unwrap();
    out
}

pub const CANCELLED_PANIC_CLASS: &str = "baml.panics.Cancelled";

pub fn is_cancelled_engine_error(err: &EngineError) -> bool {
    matches!(
        err,
        EngineError::UnhandledThrow { value, .. }
            if matches!(
                value.as_ref(),
                BexExternalValue::Instance { class_name, .. }
                    if class_name == CANCELLED_PANIC_CLASS
            )
    )
}

pub fn cancelled_unhandled_throw() -> EngineError {
    let mut fields = indexmap::IndexMap::new();
    fields.insert(
        "message".to_string(),
        BexExternalValue::String("operation cancelled".into()),
    );
    EngineError::UnhandledThrow {
        value: Box::new(BexExternalValue::Instance {
            class_name: CANCELLED_PANIC_CLASS.to_string(),
            type_args: vec![],
            fields,
        }),
        trace: Vec::new(),
        is_panic: true,
    }
}

pub struct EngineConfig {
    pub launch_context: btel_types::context::Context,
    pub runtime_compiler: Option<Arc<dyn RuntimeCompiler>>,
    pub hotswap_baseline: Option<bex_vm_types::DeclFingerprints>,
    pub clock_mode: btel_clock::ClockMode,
    pub artifact_telemetry: Option<btel_settings::artifact::ArtifactTelemetry>,
    #[cfg(not(target_arch = "wasm32"))]
    pub recording: Option<TelemetryRecording>,
    pub gc: GcConfig,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            launch_context: btel_types::context::Context::default(),
            runtime_compiler: None,
            hotswap_baseline: None,
            clock_mode: btel_settings::clock::DEFAULT_MODE,
            artifact_telemetry: None,
            #[cfg(not(target_arch = "wasm32"))]
            recording: None,
            gc: GcConfig::default(),
        }
    }
}

type ExtractedEnumDefinitions = (
    indexmap::IndexMap<::sys_types::DefKey, sys_types::EnumDefinition>,
    indexmap::IndexMap<::sys_types::DefKey, Vec<String>>,
);

const INIT_TASK: NonZeroU64 = NonZeroU64::MAX;

#[cfg(not(target_arch = "wasm32"))]
const TASK_REPORT_PAUSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

pub struct BexEngine {
    #[cfg(test)]
    completed_threads: std::sync::Mutex<Vec<(NonZeroU64, bex_vm::telemetry::InvocationOutcome)>>,
    process_euid: ProcessEuid,
    launch_context: btel_types::context::Context,
    root_panicked: std::sync::atomic::AtomicBool,
    engine_id: EngineId,
    invocation_clock: invocation::InvocationClock,
    #[cfg(not(target_arch = "wasm32"))]
    host_definitions: std::sync::Mutex<
        HashMap<host_instrumentation::HostDefinitionKey, Arc<btel_types::FunctionMetadata>>,
    >,
    program_id: ProgramId,
    source_snapshot_id: Option<bex_events::ids::SourceSnapshotId>,
    next_thread_id: AtomicU64,
    heap: Arc<BexHeap>,
    trace_scope: btel_types::RecordingId,
    telemetry: Option<EngineTelemetry>,
    #[cfg(not(target_arch = "wasm32"))]
    host_call_sites: Mutex<HashMap<HostCallSite, u32>>,
    globals: SharedGlobals,
    _globals_permit: bex_heap::InactiveHeapPermit<SharedGlobals>,
    resolved_function_names: HashMap<String, (HeapPtr, bex_vm_types::FunctionKind)>,
    method_owners: HashMap<HeapPtr, HeapPtr>,
    resolved_class_names: indexmap::IndexMap<String, HeapPtr>,
    #[cfg(not(target_arch = "wasm32"))]
    host_capture_declarations: HashMap<String, btel_snapshot::host::HostDeclaration>,
    resolved_enum_names: indexmap::IndexMap<String, HeapPtr>,
    sys_ops: std::sync::Arc<sys_ops::SysOps>,
    runtime_compiler: Option<Arc<dyn RuntimeCompiler>>,
    hotswap_lock: tokio::sync::Mutex<()>,
    hotswap_baseline: Option<bex_vm_types::DeclFingerprints>,
    hotswap_applied: std::sync::Mutex<bex_vm_types::DeclFingerprints>,
    sys_op_ctx: sys_types::EngineSysOpContext,
    argv: Arc<[String]>,

    heap_permit_manager: Arc<HeapPermitManager>,
    checking_gc: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    park_requested: Arc<ParkFlag>,

    active_calls: Mutex<HashMap<CallId, ActiveCall>>,
    lifecycle: Mutex<EngineLifecycle>,
    lifecycle_changed: tokio::sync::Notify,
    bex_work: Arc<bex_work::BexWork>,
    shutdown_required: AtomicBool,

    futures: FutureManager,

    rooted_unhandled_spawn_errors: Mutex<VecDeque<RootedUnhandledSpawnError>>,
    finalizers: Mutex<FinalizerQueue>,
    finalizer_done: tokio::sync::Notify,
    unhandled_spawn_state: Mutex<UnhandledSpawnState>,
    unhandled_spawn_delivery: tokio::sync::Mutex<()>,

    packages: Arc<bex_vm::package_load::PackageIndex>,

    runtime_built_classes: HashMap<HeapPtr, baml_base::LangItem>,

    dynamic_dispatch: Arc<bex_vm::package_load::DynDispatchTables>,
    _dynamic_dispatch_permit: bex_heap::InactiveHeapPermit<bex_vm::package_load::DynDispatchRoot>,

    monitors: Arc<bex_vm_types::MonitorTable>,
    _monitors_permit: bex_heap::InactiveHeapPermit<bex_vm::package_baml::MonitorRoot>,

    error_class_ptrs: Arc<[bex_vm_types::HeapPtr]>,
    panic_class_ptrs: Arc<[bex_vm_types::HeapPtr]>,
    stdlib_heads: Arc<bex_vm::package_load::StdlibHeads>,
}

impl Drop for BexEngine {
    fn drop(&mut self) {
        self.bex_work.close();
        let rooted = self
            .rooted_unhandled_spawn_errors
            .get_mut()
            .map_or(0, |errors| errors.len());
        let queued = self
            .unhandled_spawn_state
            .get_mut()
            .map_or(0, |state| state.queued.len());
        let count = rooted + queued;
        let shutdown_called = self
            .lifecycle
            .get_mut()
            .is_ok_and(|state| *state == EngineLifecycle::Closed);
        let shutdown_required = self.shutdown_required.load(Ordering::Acquire);
        if count != 0 || (shutdown_required && !shutdown_called) {
            tracing::warn!(
                count,
                shutdown_called,
                "dropping engine without a complete unhandled-spawn-error drain"
            );
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn _default_round_robin_start() -> usize {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn _default_round_robin_start() -> usize {
    use web_time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    #[allow(clippy::cast_possible_truncation)]
    {
        nanos as usize
    }
}

fn epoch_ms() -> u64 {
    use web_time::{SystemTime, UNIX_EPOCH};
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    u64::try_from(millis).unwrap_or(u64::MAX)
}

fn truncate_preview(mut value: String, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value;
    }
    let cut = value
        .char_indices()
        .nth(max_chars)
        .map_or(value.len(), |(idx, _)| idx);
    value.truncate(cut);
    value.push_str("...");
    value
}

fn host_callee(
    handle: Option<Value>,
) -> Result<
    (
        std::sync::Arc<bex_external_types::HostValueArc>,
        Vec<bex_vm_types::RealizedFunctionParamTy>,
    ),
    bex_vm::errors::VmInternalError,
> {
    let malformed = || bex_vm::errors::VmInternalError::BridgeFailure {
        message: "_call_host_value: missing or non-HostClosure handle in sysop arg slot 0"
            .to_string(),
    };
    let ptr = handle
        .as_ref()
        .and_then(Value::as_object_ptr)
        .ok_or_else(malformed)?;
    match unsafe { ptr.get() } {
        Object::HostClosure(closure) => Ok((
            std::sync::Arc::clone(&closure.handle),
            closure.params.as_ref().clone(),
        )),
        _ => Err(malformed()),
    }
}

pub(crate) fn op_error_to_throw_value(
    vm: &mut bex_vm::BexVm,
    kind: bex_vm::errors::VmRustFnError,
) -> Result<(Value, bex_vm::errors::ThrowKind), bex_vm::errors::VmInternalError> {
    use bex_vm::errors::{ThrowKind, VmRustFnError};
    match kind {
        VmRustFnError::BamlError(err) => Ok((vm.error_to_exception_value(err), ThrowKind::Fresh)),
        VmRustFnError::Panic(panic) => Ok((vm.panic_to_exception_value(panic), ThrowKind::Fresh)),
        VmRustFnError::Thrown { value, throw_kind } => Ok((value, throw_kind)),
        VmRustFnError::InternalError(err) => Err(err),
    }
}

enum Park<T> {
    Done(T),
    Cancelled,
}

const CANCEL_TOKEN_CLASS: &str = "baml.spawn.CancelToken";

#[derive(Clone, Copy)]
enum CancelSite {
    SysOp,
    Await,
}

struct SpawnRequest {
    body: SpawnedBody,
    context: btel_types::context::Context,
    name: Option<String>,
    returns: RealizedTy,
    throws: RealizedTy,
    root: bool,
    linked: Vec<bex_vm_types::cancellation::CancellationSource>,
}

struct SpawnedBody {
    entry: HeapPtr,
    gate: EntryGate,
}

enum EntryGate {
    Open,
    Limits(LimitSet),
}

enum EntryTicket {
    Open,
    Limits(AdmissionTicket),
}

#[expect(dead_code, reason = "held for its Drop, which releases the slots")]
enum EntryPermit {
    Open,
    Limits(Admission),
}

impl EntryGate {
    fn register(self) -> EntryTicket {
        match self {
            EntryGate::Open => EntryTicket::Open,
            EntryGate::Limits(limits) => EntryTicket::Limits(limits.admit()),
        }
    }
}

impl EntryTicket {
    async fn acquire(self, cancelled_by: &[CancellationToken]) -> Option<EntryPermit> {
        match self {
            EntryTicket::Open => Some(EntryPermit::Open),
            EntryTicket::Limits(ticket) => {
                ticket.acquire(cancelled_by).await.map(EntryPermit::Limits)
            }
        }
    }
}

fn named_ty(ty: &bex_vm_types::RuntimeTy) -> Result<RuntimeTy, EngineError> {
    ty.try_map_heads(&mut bex_vm_types::TypeHead::to_name)
        .map_err(|head| EngineError::TypeMismatch {
            message: format!("type names an unnameable declaration: {head}"),
        })
}

fn declared_symbolic(
    template: &bex_vm_types::TyTemplate,
    func: &bex_vm_types::Function,
) -> bex_vm_types::RuntimeTy {
    let slot_vars: Vec<bex_vm_types::RuntimeTy> = func
        .display_type_params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            bex_vm_types::RuntimeTy::TypeVar(baml_type::ParamTy::new(
                u32::try_from(i).unwrap_or(u32::MAX),
                baml_type::Name::new(p.split_whitespace().next().unwrap_or(p)),
            ))
        })
        .collect();
    template.substitute_symbolic(&slot_vars)
}

enum Callee {
    Function(HeapPtr),
    Host {
        signature: Box<CallSignature>,
        arity: usize,
        param_names: Vec<String>,
        param_has_default: Vec<bool>,
    },
}

struct CallSignature {
    type_args: IndexMap<String, bex_vm_types::RealizedTy>,
    params: Vec<bex_vm_types::RealizedTy>,
    ret: bex_vm_types::RealizedTy,
    throws: Option<bex_vm_types::RealizedTy>,
}

enum SignatureRefusal {
    Unbound(String),
    Internal(EngineError),
}

impl CallSignature {
    fn of_function(
        vm: &BexVm,
        function: &bex_vm_types::Function,
        slot_names: &[String],
        type_args: IndexMap<String, bex_vm_types::RuntimeTy>,
    ) -> Result<Self, SignatureRefusal> {
        let type_args = type_args
            .into_iter()
            .map(|(name, ty)| match bex_vm_types::RealizedTy::try_from(&ty) {
                Ok(realized) => Ok((name, realized)),
                Err(e) => Err(SignatureRefusal::Internal(EngineError::VmInternalError(
                    bex_vm::errors::VmInternalError::TypeSubstitution {
                        message: format!(
                            "the type argument bound to `{name}` is not realized: {e}"
                        ),
                    },
                ))),
            })
            .collect::<Result<IndexMap<_, _>, _>>()?;
        let throws = match &function.throws_type {
            baml_type::TyTemplate::Never => None,
            throws => Some(throws),
        };
        let templates = || {
            function
                .param_types
                .iter()
                .chain(std::iter::once(&function.return_type))
                .chain(throws)
        };
        let frame: Vec<Option<&bex_vm_types::RealizedTy>> =
            slot_names.iter().map(|name| type_args.get(name)).collect();
        let mut unbound = None;
        for template in templates() {
            template.for_each_type_arg_ref(&mut |slot| {
                if unbound.is_none()
                    && let Some(None) = frame.get(slot as usize)
                {
                    unbound = Some(slot as usize);
                }
            });
        }
        if let Some(slot) = unbound {
            return Err(SignatureRefusal::Unbound(slot_names[slot].clone()));
        }
        let frame: Vec<bex_vm_types::RealizedTy> = frame
            .into_iter()
            .map(|ty| ty.cloned().unwrap_or(bex_vm_types::RealizedTy::Unknown))
            .collect();
        let realize = |template: &bex_vm_types::TyTemplate| {
            template.substitute(&frame, vm).map_err(|error| {
                SignatureRefusal::Internal(EngineError::VmInternalError(
                    bex_vm::errors::VmInternalError::TypeSubstitution {
                        message: format!(
                            "`{}`'s signature does not realize at its call's type arguments: \
                             {error}",
                            function.name()
                        ),
                    },
                ))
            })
        };
        Ok(Self {
            params: function
                .param_types
                .iter()
                .map(realize)
                .collect::<Result<_, _>>()?,
            ret: realize(&function.return_type)?,
            throws: throws.map(realize).transpose()?,
            type_args,
        })
    }

    fn of_host_closure(host: &bex_vm_types::HostClosure) -> Self {
        Self {
            type_args: IndexMap::new(),
            params: host.params.iter().map(|param| param.ty.clone()).collect(),
            ret: (*host.ret_ty).clone(),
            throws: match &*host.throws_ty {
                bex_vm_types::RealizedTy::Never => None,
                throws => Some(throws.clone()),
            },
        }
    }
}

fn host_display_name(function_name: &str) -> &str {
    function_name.rsplit('.').next().unwrap_or(function_name)
}

fn friendly_must_specify(function_name: &str, generic_params: &[String], var: &str) -> String {
    let name = host_display_name(function_name);
    let placeholders = if generic_params.is_empty() {
        "int".to_string()
    } else {
        generic_params
            .iter()
            .map(|_| "int")
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "`{name}` is a generic BAML function, and BAML could not infer a type for its type \
         parameter `{var}` from the call arguments. Pass the type arguments explicitly, as \
         `{name}<{placeholders}>(...)` would in BAML."
    )
}

fn friendly_inference_conflict(function_name: &str, detail: &str) -> String {
    let name = host_display_name(function_name);
    format!("`{name}` was called with arguments whose types can't be reconciled. {detail}")
}

fn friendly_arg_type_mismatch(function_name: &str, arg_index: usize, detail: &str) -> String {
    let name = host_display_name(function_name);
    format!(
        "`{name}` was called with a value that doesn't match its type: argument {} {detail}.",
        arg_index + 1
    )
}

fn argument_refused(
    function_name: &str,
    params: &[(&str, bex_vm_types::RuntimeTy, bool)],
    arg_index: usize,
    refusal: &hydrate::Refusal,
) -> EngineError {
    let message = match params.get(arg_index) {
        Some((name, _, _)) => format!(
            "argument `{name}` of `{}`: {refusal}",
            host_display_name(function_name)
        ),
        None => format!(
            "argument {} of `{}`: {refusal}",
            arg_index + 1,
            host_display_name(function_name)
        ),
    };
    EngineError::TypeMismatch { message }
}

fn callable_argument_refused(arg_index: usize, refusal: &hydrate::Refusal) -> EngineError {
    EngineError::TypeMismatch {
        message: format!("argument {} of the callable: {refusal}", arg_index + 1),
    }
}

fn raise_fd_soft_limit() {
    #[cfg(unix)]
    {
        const TARGET: libc::rlim_t = 65536;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            let mut lim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut lim) != 0 {
                return;
            }
            let want = if lim.rlim_max == libc::RLIM_INFINITY {
                TARGET
            } else {
                lim.rlim_max.min(TARGET)
            };
            if lim.rlim_cur >= want {
                return;
            }
            let mut new = libc::rlimit {
                rlim_cur: want,
                rlim_max: lim.rlim_max,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const new) != 0
                && cfg!(target_os = "macos")
            {
                new.rlim_cur = lim.rlim_cur.max(10240.min(want));
                let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &raw const new);
            }
        });
    }
}

impl BexEngine {
    fn next_engine_id() -> EngineId {
        static NEXT_ENGINE_ID: AtomicU64 = AtomicU64::new(1);
        EngineId(NEXT_ENGINE_ID.fetch_add(1, Ordering::Relaxed))
    }

    pub fn new(
        bytecode_program: bex_vm_types::Program,
        sys_ops: std::sync::Arc<sys_ops::SysOps>,
        argv: Vec<String>,
    ) -> Result<Self, EngineError> {
        Self::new_with_config(bytecode_program, sys_ops, argv, EngineConfig::default())
    }

    pub fn new_with_runtime_compiler(
        bytecode_program: bex_vm_types::Program,
        sys_ops: std::sync::Arc<sys_ops::SysOps>,
        argv: Vec<String>,
        runtime_compiler: Arc<dyn RuntimeCompiler>,
    ) -> Result<Self, EngineError> {
        Self::new_with_config(
            bytecode_program,
            sys_ops,
            argv,
            EngineConfig {
                runtime_compiler: Some(runtime_compiler),
                ..EngineConfig::default()
            },
        )
    }

    pub fn new_with_telemetry_clock(
        bytecode_program: bex_vm_types::Program,
        sys_ops: Arc<sys_ops::SysOps>,
        argv: Vec<String>,
        runtime_compiler: Option<Arc<dyn RuntimeCompiler>>,
        clock_mode: btel_clock::ClockMode,
    ) -> Result<Self, EngineError> {
        Self::new_with_config(
            bytecode_program,
            sys_ops,
            argv,
            EngineConfig {
                runtime_compiler,
                clock_mode,
                ..EngineConfig::default()
            },
        )
    }

    pub fn reset_telemetry_clock_after_restore(&self) -> Option<Arc<btel_clock::ClockEpoch>> {
        self.telemetry
            .as_ref()
            .map(|telemetry| telemetry.clock.reset_after_restore())
    }

    pub fn new_with_config(
        bytecode_program: bex_vm_types::Program,
        sys_ops: std::sync::Arc<sys_ops::SysOps>,
        argv: Vec<String>,
        config: EngineConfig,
    ) -> Result<Self, EngineError> {
        let EngineConfig {
            launch_context,
            runtime_compiler,
            hotswap_baseline,
            clock_mode,
            artifact_telemetry,
            #[cfg(not(target_arch = "wasm32"))]
            recording,
            gc,
        } = config;
        let gc = gc
            .resolve()
            .map_err(|error| EngineError::Other(error.to_string()))?;
        let mut versions = btel_types::context::ContextPatch::default();
        versions.metadata.insert(
            "baml.ctx.baml_version".into(),
            Some(btel_types::context::ContextValue::String(
                baml_version::CANONICAL_VERSION.to_owned(),
            )),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let process_context =
            telemetry::environment::context(&launch_context.with_patch(&versions));
        #[cfg(not(target_arch = "wasm32"))]
        let mut launch_context = process_context.clone();
        #[cfg(target_arch = "wasm32")]
        let mut launch_context = launch_context.with_patch(&versions);
        if let Some(version) = bytecode_program
            .packages
            .get(bytecode_program.root as usize)
            .and_then(|package| package.metadata.as_ref())
            .and_then(|metadata| metadata.claimed.version.as_ref())
        {
            let mut app_version = btel_types::context::ContextPatch::default();
            app_version.metadata.insert(
                "baml.ctx.app_version".into(),
                Some(btel_types::context::ContextValue::String(version.clone())),
            );
            launch_context = launch_context.with_patch(&app_version);
        }
        let auto_telemetry_level = match &artifact_telemetry {
            Some(policy) => policy.resolve_level(),
            None => btel_settings::mode::from_env()
                .map_err(|error| EngineError::Other(error.to_string()))?,
        };
        let http_bodies = artifact_telemetry
            .as_ref()
            .is_none_or(|policy| !policy.omit_http_bodies);
        #[cfg(not(target_arch = "wasm32"))]
        let recording = recording.map(|recording| match artifact_telemetry {
            Some(policy) => recording.with_artifact_telemetry(policy),
            None => recording,
        });
        raise_fd_soft_limit();
        let argv: Arc<[String]> = Arc::from(argv);
        let process_euid = ProcessEuid::current();
        let engine_id = Self::next_engine_id();
        let program_id = bytecode_program
            .linked_id()
            .map_or_else(ProgramId::new_random, ProgramId);
        let source_snapshot_id = bytecode_program
            .source_content_hash
            .map(bex_events::ids::SourceSnapshotId);
        #[cfg(not(target_arch = "wasm32"))]
        let program_build = bytecode_program.build().cloned();
        #[cfg(not(target_arch = "wasm32"))]
        let trace_scope = recording
            .as_ref()
            .map_or_else(btel_types::new_recording_id, TelemetryRecording::id);
        #[cfg(target_arch = "wasm32")]
        let trace_scope = btel_types::new_recording_id();

        let init_order = bytecode_program.init_order.clone();

        let bytecode =
            bex_vm::vm::convert_program_for_load(bytecode_program, auto_telemetry_level.is_some())
                .map_err(EngineError::VmInternalError)?;

        let mut compile_time_objects: Vec<Object> = bytecode.objects.into_iter().collect();

        let boxed_constants = bex_vm_types::types::box_compile_time_constants(
            &mut compile_time_objects,
            &bytecode.globals,
        );

        bex_vm::prepare_compact_code(&mut compile_time_objects, &bytecode.globals)
            .map_err(EngineError::VmInternalError)?;

        let named =
            |table: fn(
                &bex_vm_types::types::ProgramPackage,
            )
                -> &IndexMap<bex_vm_types::types::LocalName, bex_vm_types::ObjectIndex>|
             -> Vec<(String, usize)> {
                bytecode
                    .packages
                    .iter()
                    .flat_map(|package| {
                        table(package).iter().map(|(path, object)| {
                            (path.under(&package.name).to_string(), object.raw())
                        })
                    })
                    .collect()
            };
        let class_indices = named(|package| &package.classes);
        let enum_indices = named(|package| &package.enums);

        let (heap, package_index) = bex_vm::package_load::build_heap_with_packages(
            compile_time_objects,
            &bytecode.packages,
            bytecode.root,
            gc,
        );
        let packages = Arc::new(package_index);
        let hotswap_baseline = hotswap_baseline.filter(|_| baml_env::hotswap_enabled());
        if hotswap_baseline.is_some() {
            heap.hotswap_enable();
        }
        let hotswap_applied = hotswap_baseline.clone().unwrap_or_default();
        let method_owners: HashMap<HeapPtr, HeapPtr> = packages
            .package_ptrs()
            .flat_map(|package_ptr| {
                let Object::Package(package) = (unsafe { package_ptr.get() }) else {
                    unreachable!("the package index holds packages")
                };
                package.classes.values().copied().collect::<Vec<_>>()
            })
            .flat_map(|class_ptr| {
                let Object::Class(class) = (unsafe { class_ptr.get() }) else {
                    unreachable!("a package's class table holds classes")
                };
                class
                    .methods
                    .values()
                    .map(|method| (method.function_ptr, class_ptr))
                    .collect::<Vec<_>>()
            })
            .collect();
        let dynamic_dispatch = Arc::new(bex_vm::package_load::DynDispatchTables::default());
        let bex_vm::vm::StdlibTables {
            error_class_ptrs,
            panic_class_ptrs,
            heads: stdlib_heads,
        } = bex_vm::vm::StdlibTables::resolve(&packages).map_err(EngineError::VmInternalError)?;

        let resolved_function_names: HashMap<String, (HeapPtr, bex_vm_types::FunctionKind)> =
            bytecode
                .resolved_function_names
                .into_iter()
                .map(|(name, (idx, kind))| {
                    let ptr = heap.compile_time_ptr(idx.into_raw());
                    (name, (ptr, kind))
                })
                .collect();

        let resolved_class_names: indexmap::IndexMap<String, HeapPtr> = class_indices
            .into_iter()
            .map(|(name, idx)| (name, heap.compile_time_ptr(idx)))
            .collect();

        let resolved_enum_names: indexmap::IndexMap<String, HeapPtr> = enum_indices
            .into_iter()
            .map(|(name, idx)| (name, heap.compile_time_ptr(idx)))
            .collect();

        let global_names: HashMap<usize, String> = bytecode
            .packages
            .iter()
            .flat_map(|package| {
                package.globals.keys().filter_map(move |path| match path {
                    bex_vm_types::DeclPath::Let(local) => package
                        .global_slot(path)
                        .map(|slot| (slot.raw(), local.render_under(Some(&package.name)))),
                    _ => None,
                })
            })
            .collect();
        let mut pending_globals: Box<[bool]> = vec![false; bytecode.globals.len()].into();
        for &slot in global_names.keys() {
            pending_globals[slot] = true;
        }

        let globals_vec: Vec<Value> = bytecode
            .globals
            .into_iter()
            .map(|cv| match boxed_constants.index_of(&cv) {
                Some(idx) => Value::object(heap.compile_time_ptr(idx)),
                None => cv.to_value(|idx| heap.compile_time_ptr(idx.into_raw())),
            })
            .collect();
        let mut globals_pool = GlobalPool::from_vec(globals_vec);

        #[cfg(not(target_arch = "wasm32"))]
        let park_requested = Arc::new(ParkFlag::default());

        let monitors = Arc::new(bex_vm_types::MonitorTable::new());

        let telemetry = auto_telemetry_level
            .map(|auto_level| {
                #[cfg(not(target_arch = "wasm32"))]
                let recording_id = recording.as_ref().map(TelemetryRecording::id);
                #[cfg(not(target_arch = "wasm32"))]
                let process_exit = recording.as_ref().map(TelemetryRecording::process_exit);
                #[cfg(not(target_arch = "wasm32"))]
                let (runtime, delivery) = match recording {
                    Some(recording) => recording.start(
                        source_snapshot_id.map(|id| id.0),
                        Some(program_id.0),
                        program_build,
                        Arc::new(heap.static_function_metadata()),
                        &process_context,
                    )?,
                    None => (
                        btel_processor::TelemetryRuntime::new().map_err(|error| {
                            EngineError::Other(format!("telemetry processor startup: {error}"))
                        })?,
                        None,
                    ),
                };
                Ok::<_, EngineError>(EngineTelemetry {
                    policies: Arc::new(
                        bex_vm::telemetry::TelemetryPolicies::with_auto_level(auto_level)
                            .with_http_bodies(http_bodies),
                    ),
                    clock: btel_clock::ClockRuntime::new(clock_mode),
                    network: Arc::default(),
                    #[cfg(not(target_arch = "wasm32"))]
                    recording_id,
                    #[cfg(not(target_arch = "wasm32"))]
                    runtime,
                    #[cfg(not(target_arch = "wasm32"))]
                    delivery,
                    #[cfg(not(target_arch = "wasm32"))]
                    process_exit,
                    #[cfg(not(target_arch = "wasm32"))]
                    gc_function: std::sync::OnceLock::new(),
                    #[cfg(all(not(target_arch = "wasm32"), feature = "telemetry_diagnostics"))]
                    diagnostics_file: telemetry::diagnostics_file(),
                })
            })
            .transpose()?;

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(telemetry) = &telemetry {
            telemetry.start_network_recording();
        }

        let heap_permit_manager = Arc::new(HeapPermitManager::new());

        for &ordinal in &init_order {
            let package = &bytecode.packages[ordinal as usize];
            let init_name = &package.name;
            let init = package
                .init
                .unwrap_or_else(|| unreachable!("the init order lists packages with an `$init`"));
            let init_ptr = heap.compile_time_ptr(init.into_raw());
            let mut vm = BexVm::new(
                Arc::clone(&heap),
                VmGlobals::Owned(std::mem::take(&mut globals_pool)),
                #[cfg(not(target_arch = "wasm32"))]
                Arc::clone(&park_requested.raised),
                Arc::clone(&argv),
                Arc::clone(&packages),
                Arc::clone(&dynamic_dispatch),
                Arc::clone(&error_class_ptrs),
                Arc::clone(&panic_class_ptrs),
                Arc::clone(&stdlib_heads),
                Arc::clone(&monitors),
                INIT_TASK,
                EngineTelemetry::new_root(telemetry.as_ref()),
                trace_scope,
            );
            vm.set_root_context(launch_context.clone());
            vm.pending_globals = Some(std::mem::take(&mut pending_globals));
            let thread = BexThread::new_root(vm, TaskCancel::root(CancellationToken::new()));
            let mut active = acquire_before_any_collector(permit_before_any_collector(
                &heap_permit_manager,
                thread,
            ));
            active.vm.set_entry_point(init_ptr, &[]);
            loop {
                match active.vm.exec() {
                    Ok(VmExecState::Complete(_)) => {
                        if let Some(telemetry) = &telemetry {
                            telemetry.validate(&active.vm, true);
                        }
                        active
                            .vm
                            .finish_telemetry(bex_vm::telemetry::InvocationOutcome::Ok);
                        pending_globals = active
                            .vm
                            .pending_globals
                            .take()
                            .unwrap_or_else(|| unreachable!("installed above"));
                        globals_pool = match std::mem::replace(
                            &mut active.vm.globals,
                            VmGlobals::Owned(GlobalPool::new()),
                        ) {
                            VmGlobals::Owned(pool) => pool,
                            VmGlobals::Shared(_) => {
                                unreachable!("$init VM constructed with Owned globals")
                            }
                        };
                        break;
                    }
                    Ok(VmExecState::Event { .. } | VmExecState::Log { .. }) => {
                        active.vm.stack.push(Value::NULL);
                    }
                    Ok(VmExecState::EarlyYield) => {
                        active = acquire_before_any_collector(active.release());
                    }
                    Ok(VmExecState::Checkpoint) => active.vm.pass_checkpoint(),
                    Ok(other) => {
                        if let Some(telemetry) = &telemetry {
                            telemetry.validate(&active.vm, true);
                        }
                        active
                            .vm
                            .finish_telemetry(bex_vm::telemetry::InvocationOutcome::Errored);
                        return Err(EngineError::InitFailed(describe_init_suspension(
                            init_name,
                            &other,
                            &active.vm.stack_trace(),
                        )));
                    }
                    Err(e) => {
                        if let Some(telemetry) = &telemetry {
                            telemetry.validate(&active.vm, true);
                        }
                        active
                            .vm
                            .finish_telemetry(bex_vm::telemetry::InvocationOutcome::Errored);
                        return Err(EngineError::InitFailed(describe_init_failure(
                            &heap,
                            active.proof(),
                            init_name,
                            &e,
                            &global_names,
                        )));
                    }
                }
            }
        }

        let globals = SharedGlobals::from_vec(globals_pool.0);

        let llm_functions = Self::extract_llm_function_info(&resolved_function_names);

        let class_definitions = Self::extract_class_definitions(&resolved_class_names);
        let (enum_definitions, host_enum_variants) =
            Self::extract_enum_definitions(&resolved_enum_names);
        #[cfg(not(target_arch = "wasm32"))]
        let host_capture_declarations = class_definitions
            .iter()
            .map(|(identity, definition)| {
                (
                    identity.name().to_string(),
                    btel_snapshot::host::HostDeclaration {
                        identity: identity.clone(),
                        fields: match &definition.body {
                            sys_types::ClassDefinitionBody::Fields(fields) => {
                                fields.iter().map(|field| field.name.clone()).collect()
                            }
                            sys_types::ClassDefinitionBody::RuntimeOwned => Vec::new(),
                        },
                        variants: None,
                    },
                )
            })
            .chain(enum_definitions.keys().map(|identity| {
                (
                    identity.name().to_string(),
                    btel_snapshot::host::HostDeclaration {
                        identity: identity.clone(),
                        fields: vec![],
                        variants: host_enum_variants.get(identity).cloned(),
                    },
                )
            }))
            .collect();
        #[cfg(target_arch = "wasm32")]
        let _ = host_enum_variants;

        let bex_work = bex_work::BexWork::new(&heap);
        let futures_permit = permit_before_any_collector(
            &heap_permit_manager,
            FutureManagerInner::new(Tlab::new_empty(Arc::clone(&heap)), Arc::clone(&bex_work)),
        );

        let globals_permit = permit_before_any_collector(&heap_permit_manager, globals.clone());
        let dynamic_dispatch_permit = permit_before_any_collector(
            &heap_permit_manager,
            bex_vm::package_load::DynDispatchRoot::new(Arc::clone(&dynamic_dispatch)),
        );
        let monitors_permit = permit_before_any_collector(
            &heap_permit_manager,
            bex_vm::package_baml::MonitorRoot::new(Arc::clone(&monitors)),
        );

        let runtime_io = sys_ops::build_runtime_io(
            &sys_ops,
            &heap,
            &heap_permit_manager,
            &sys_types::SysOpContext::empty(),
        );

        let sys_op_ctx = sys_types::EngineSysOpContext {
            http_readers: Arc::default(),
            llm_functions: Arc::new(llm_functions),
            class_definitions: Arc::new(class_definitions),
            enum_definitions: Arc::new(enum_definitions),
            type_alias_definitions: Arc::new(
                bex_vm::package_load::all_recursive_type_aliases(&packages)
                    .into_iter()
                    .filter_map(|(head, ty)| {
                        bex_vm_types::RuntimeTy::from(ty)
                            .try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name)
                            .ok()
                            .map(|ty| (head, ty))
                    })
                    .collect(),
            ),
            runtime_io,
        };

        Ok(Self {
            #[cfg(test)]
            completed_threads: std::sync::Mutex::new(Vec::new()),
            process_euid,
            launch_context,
            root_panicked: std::sync::atomic::AtomicBool::new(false),
            engine_id,
            invocation_clock: invocation::InvocationClock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            host_definitions: Mutex::default(),
            #[cfg(not(target_arch = "wasm32"))]
            host_call_sites: Mutex::default(),
            program_id,
            source_snapshot_id,
            next_thread_id: AtomicU64::new(1),
            heap,
            telemetry,
            trace_scope,
            globals,
            _globals_permit: globals_permit,
            resolved_function_names,
            method_owners,
            resolved_class_names,
            #[cfg(not(target_arch = "wasm32"))]
            host_capture_declarations,
            resolved_enum_names,
            sys_ops,
            runtime_compiler,
            hotswap_lock: tokio::sync::Mutex::new(()),
            hotswap_baseline,
            hotswap_applied: std::sync::Mutex::new(hotswap_applied),
            sys_op_ctx,
            argv,
            heap_permit_manager,
            checking_gc: AtomicBool::new(false),
            #[cfg(not(target_arch = "wasm32"))]
            park_requested,
            active_calls: Mutex::new(HashMap::new()),
            lifecycle: Mutex::new(EngineLifecycle::Running),
            lifecycle_changed: tokio::sync::Notify::new(),
            bex_work,
            shutdown_required: AtomicBool::new(true),
            futures: FutureManager::new(futures_permit),
            rooted_unhandled_spawn_errors: Mutex::new(VecDeque::new()),
            finalizers: Mutex::new(FinalizerQueue {
                next_id: 0,
                pending: BTreeMap::new(),
                in_flight: rustc_hash::FxHashSet::default(),
            }),
            finalizer_done: tokio::sync::Notify::new(),
            unhandled_spawn_state: Mutex::new(UnhandledSpawnState {
                handler: None,
                queued: VecDeque::new(),
                delivering: false,
            }),
            unhandled_spawn_delivery: tokio::sync::Mutex::new(()),
            runtime_built_classes: sys_types::generated::RUNTIME_BUILT_CLASSES
                .iter()
                .filter_map(|&item| Some((packages.lang_declaration(item)?, item)))
                .collect(),
            packages,
            dynamic_dispatch,
            _dynamic_dispatch_permit: dynamic_dispatch_permit,
            monitors,
            _monitors_permit: monitors_permit,
            error_class_ptrs,
            panic_class_ptrs,
            stdlib_heads,
        })
    }

    #[must_use]
    pub fn engine_id(&self) -> EngineId {
        self.engine_id
    }

    pub fn source_snapshot_id(&self) -> Option<[u8; 32]> {
        self.source_snapshot_id.map(|id| id.0)
    }

    pub async fn program_metadata(&self) -> ProgramMetadata {
        let inactive = self.heap_permit_manager.new_permit(()).await;
        let active = inactive.acquire().await;
        let function_table = self.heap.function_metadata_snapshot(active.proof());
        #[cfg(not(target_arch = "wasm32"))]
        let function_table = {
            let mut function_table = function_table;
            function_table.functions.extend(
                self.host_definitions
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .values()
                    .map(|metadata| (**metadata).clone()),
            );
            function_table
                .functions
                .sort_unstable_by_key(|metadata| metadata.function_id);
            function_table
        };
        ProgramMetadata {
            program_id: self.program_id,
            source_snapshot_id: self.source_snapshot_id,
            function_table,
        }
    }

    pub async fn function_metadata(&self, id: FunctionId) -> Option<btel_types::FunctionMetadata> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(metadata) = self
            .host_definitions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .find(|metadata| metadata.function_id == id)
        {
            return Some((**metadata).clone());
        }
        let inactive = self.heap_permit_manager.new_permit(()).await;
        let active = inactive.acquire().await;
        self.heap.function_metadata(active.proof(), id)
    }

    fn next_bex_thread_id(&self) -> NonZeroU64 {
        NonZeroU64::new(self.next_thread_id.fetch_add(1, Ordering::Relaxed))
            .expect("thread ids start at 1 and do not wrap")
    }

    fn extract_llm_function_info(
        resolved_function_names: &HashMap<String, (HeapPtr, bex_vm_types::FunctionKind)>,
    ) -> HashMap<String, sys_types::LlmFunctionInfo> {
        let mut llm_functions = HashMap::new();
        for (name, (ptr, _kind)) in resolved_function_names {
            let obj = unsafe { ptr.get() };
            if let Object::Function(func) = obj {
                if let Some(FunctionMeta::Llm) = &func.body_meta {
                    llm_functions.insert(
                        name.clone(),
                        sys_types::LlmFunctionInfo {
                            return_type: declared_symbolic(&func.return_type, func)
                                .try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name)
                                .unwrap_or_else(|_| ::sys_types::SapTy::unknown()),
                        },
                    );
                }
            }
        }
        llm_functions
    }

    fn extract_class_definitions(
        resolved_class_names: &indexmap::IndexMap<String, HeapPtr>,
    ) -> indexmap::IndexMap<::sys_types::DefKey, sys_types::ClassDefinition> {
        let mut defs = indexmap::IndexMap::new();
        for (_name, ptr) in resolved_class_names {
            let obj = unsafe { ptr.get() };
            if let Object::Class(cls) = obj {
                defs.insert(
                    ::sys_types::DefKey::new(cls.type_tag, cls.name()),
                    bex_vm::definitions::class_definition(cls),
                );
            }
        }
        defs
    }

    fn extract_enum_definitions(
        resolved_enum_names: &indexmap::IndexMap<String, HeapPtr>,
    ) -> ExtractedEnumDefinitions {
        let mut defs = indexmap::IndexMap::new();
        let mut capture_variants = indexmap::IndexMap::new();
        for (_name, ptr) in resolved_enum_names {
            let obj = unsafe { ptr.get() };
            if let Object::Enum(enm) = obj {
                capture_variants.insert(
                    ::sys_types::DefKey::new(enm.type_tag, enm.name()),
                    enm.variants
                        .iter()
                        .map(|variant| variant.name.clone())
                        .collect(),
                );
                defs.insert(
                    ::sys_types::DefKey::new(enm.type_tag, enm.name()),
                    bex_vm::definitions::enum_definition(enm),
                );
            }
        }
        (defs, capture_variants)
    }

    fn runtime_type_overlay(&self, vm: &BexVm, op: SysOp, args: &[Value]) -> RuntimeTypeOverlay {
        let mut overlay = RuntimeTypeOverlay::default();
        let describes_answer = matches!(
            op,
            SysOp::BamlJsonSchema
                | SysOp::AiInternalBuildOutputFormat
                | SysOp::AiInternalRenderOutputFormat
                | SysOp::AiInternalReachesMedia
        );
        for value in args {
            let Some(type_ptr) = value.as_object_ptr() else {
                continue;
            };
            let Object::Type(type_value) = vm.get_object(type_ptr) else {
                continue;
            };
            let mut reached = vec![type_value.ty.clone()];
            if describes_answer {
                for (ty, shape) in bex_vm::llm_shape::llm_shapes(vm, &type_value.ty) {
                    let (Ok(ty), Ok(lane_shape)) = (
                        ty.try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name),
                        shape.try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name),
                    ) else {
                        continue;
                    };
                    overlay.llm_shapes.insert(ty.into(), lane_shape.into());
                    reached.push(shape);
                }
            }
            for ty in reached {
                self.add_runtime_nominals(vm, &ty, &mut overlay);
            }
        }
        overlay
    }

    fn add_runtime_nominals(
        &self,
        vm: &BexVm,
        ty: &bex_vm_types::RealizedTy,
        overlay: &mut RuntimeTypeOverlay,
    ) {
        {
            let (classes, enums) = bex_vm::reachable::runtime_nominals(vm, ty);
            for class_ptr in classes {
                let Object::Class(class) = vm.get_object(class_ptr) else {
                    continue;
                };
                let head = ::sys_types::DefKey::new(class.type_tag, class.name());
                overlay
                    .class_definitions
                    .entry(head.clone())
                    .or_insert_with(|| bex_vm::definitions::class_definition(class));
                overlay
                    .class_handles
                    .entry(head)
                    .or_insert_with(|| self.heap.create_handle(class_ptr));
            }
            for enum_ptr in enums {
                let Object::Enum(enm) = vm.get_object(enum_ptr) else {
                    continue;
                };
                let head = ::sys_types::DefKey::new(enm.type_tag, enm.name());
                overlay
                    .enum_definitions
                    .entry(head.clone())
                    .or_insert_with(|| bex_vm::definitions::enum_definition(enm));
                overlay
                    .enum_handles
                    .entry(head)
                    .or_insert_with(|| self.heap.create_handle(enum_ptr));
            }
        }
    }

    fn runtime_schema_overlay(&self, vm: &BexVm, args: &[Value]) -> Option<RuntimeSchemaOverlay> {
        let mut pending = args
            .iter()
            .filter_map(Value::as_object_ptr)
            .filter_map(|ptr| match vm.get_object(ptr) {
                Object::Type(value) => Some(value.ty.clone()),
                _ => None,
            })
            .flat_map(|ty| {
                let (classes, enums) = bex_vm::reachable::runtime_nominals(vm, &ty);
                classes.into_iter().chain(enums)
            })
            .filter_map(|declaration| match vm.get_object(declaration) {
                Object::Class(class) => class.owner.package(),
                Object::Enum(enm) => enm.owner.package(),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::<usize>::new();
        let mut classes = IndexMap::new();
        let mut enums = IndexMap::new();

        while let Some(owner) = pending.pop() {
            if !seen.insert(owner.as_ptr() as usize) {
                continue;
            }
            let Object::Package(package) = vm.get_object(owner) else {
                continue;
            };
            if self.heap.is_compile_time_ptr(owner) {
                continue;
            }
            pending.extend(package.dependencies());
            for ptr in package.classes.values().copied() {
                let Object::Class(class) = vm.get_object(ptr) else {
                    continue;
                };
                classes.insert(
                    ::sys_types::DefKey::new(class.type_tag, class.name()),
                    bex_vm::definitions::class_definition(class),
                );
            }
            for ptr in package.enums.values().copied() {
                let Object::Enum(enm) = vm.get_object(ptr) else {
                    continue;
                };
                enums.insert(
                    ::sys_types::DefKey::new(enm.type_tag, enm.name()),
                    bex_vm::definitions::enum_definition(enm),
                );
            }
        }

        (!classes.is_empty() || !enums.is_empty())
            .then_some(RuntimeSchemaOverlay { classes, enums })
    }

    pub fn heap(&self) -> &Arc<BexHeap> {
        &self.heap
    }

    pub fn heap_stats(&self) -> bex_heap::HeapStats {
        self.heap.stats()
    }

    pub fn heap_permit_manager(&self) -> &Arc<HeapPermitManager> {
        &self.heap_permit_manager
    }

    pub async fn active_future_count(&self) -> usize {
        self.futures
            .active_future_count(&self.heap_permit_manager)
            .await
    }

    pub fn set_unhandled_spawn_error_handler(&self, handler: Option<UnhandledSpawnErrorHandler>) {
        self.unhandled_spawn_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .handler = handler;
        self.drain_unhandled_spawn_errors();
    }

    pub fn take_unhandled_spawn_errors(&self) -> Vec<UnhandledSpawnError> {
        self.unhandled_spawn_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queued
            .drain(..)
            .collect()
    }

    async fn begin_shutdown(self: &Arc<Self>) -> Option<ShutdownGuard> {
        loop {
            let notified = self.lifecycle_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut lifecycle = self
                    .lifecycle
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match *lifecycle {
                    EngineLifecycle::Running => {
                        *lifecycle = EngineLifecycle::Closing;
                        self.bex_work.suspend();
                        return Some(ShutdownGuard {
                            engine: Arc::clone(self),
                            completed: false,
                        });
                    }
                    EngineLifecycle::Closed => return None,
                    EngineLifecycle::Closing => {}
                }
            }
            notified.await;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn cancel_active_calls(&self) -> usize {
        let calls = self
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut cancelled = 0;
        for call in calls.values().filter(|call| !call.pending) {
            call.cancel.cancel();
            cancelled += 1;
        }
        cancelled
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn active_call_count(&self) -> usize {
        self.active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|call| !call.pending)
            .count()
    }

    async fn wait_for_active_calls(&self) {
        loop {
            let notified = self.lifecycle_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .active_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .values()
                .all(|call| call.pending)
            {
                return;
            }
            notified.await;
        }
    }

    pub async fn shutdown(self: &Arc<Self>) {
        self.shutdown_with_progress(Self::report_shutdown_wait)
            .await;
    }

    pub fn report_shutdown_wait(count: usize) {
        tracing::warn!(
            count,
            "BAML is still waiting for active futures to finish (press Ctrl+C to cancel now)"
        );
    }

    pub async fn shutdown_with_progress<F>(self: &Arc<Self>, on_wait: F)
    where
        F: FnMut(usize) + Send,
    {
        self.shutdown_with_deadline(None, on_wait, |_| {}).await;
    }

    pub async fn shutdown_with_deadline<F, G>(
        self: &Arc<Self>,
        grace: Option<std::time::Duration>,
        on_wait: F,
        on_leaks: G,
    ) where
        F: FnMut(usize) + Send,
        G: FnOnce(&[LeakedFuture]) + Send,
    {
        #[cfg(not(target_arch = "wasm32"))]
        const WAIT_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
        #[cfg(not(target_arch = "wasm32"))]
        const CANCEL_SETTLE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
        #[cfg(not(target_arch = "wasm32"))]
        let mut on_wait = on_wait;
        #[cfg(target_arch = "wasm32")]
        let _ = (on_wait, grace);
        #[cfg(target_arch = "wasm32")]
        let on_leaks: Option<G> = Some(on_leaks);

        let Some(shutdown) = self.begin_shutdown().await else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let deadline = grace.map(|grace| tokio::time::Instant::now() + grace);
        #[cfg(not(target_arch = "wasm32"))]
        let wait_step = || match deadline {
            Some(deadline) => WAIT_LOG_INTERVAL
                .min(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .max(std::time::Duration::from_millis(10)),
            None => WAIT_LOG_INTERVAL,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let past_deadline =
            || deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline);
        #[cfg(not(target_arch = "wasm32"))]
        let mut abandoned = false;
        #[cfg(not(target_arch = "wasm32"))]
        let mut last_wait_report = tokio::time::Instant::now();
        #[cfg(not(target_arch = "wasm32"))]
        loop {
            if tokio::time::timeout(wait_step(), self.wait_for_active_calls())
                .await
                .is_ok()
            {
                break;
            }
            if past_deadline() {
                let cancelled = self.cancel_active_calls();
                if tokio::time::timeout(CANCEL_SETTLE_GRACE, self.wait_for_active_calls())
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        cancelled,
                        abandoned = self.active_call_count(),
                        "shutdown deadline reached; abandoned in-flight calls that did not \
                         finish after cancellation"
                    );
                    abandoned = true;
                }
                break;
            }
            let count = self.active_call_count();
            if count != 0 && last_wait_report.elapsed() >= WAIT_LOG_INTERVAL {
                last_wait_report = tokio::time::Instant::now();
                on_wait(count);
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.wait_for_active_calls().await;

        #[cfg(not(target_arch = "wasm32"))]
        {
            last_wait_report = tokio::time::Instant::now();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let mut on_leaks = Some(on_leaks);
        loop {
            let handles = self
                .futures
                .pending_join_handles(&self.heap_permit_manager)
                .await;
            if handles.is_empty() {
                break;
            }
            let wait = async move {
                for handle in handles {
                    let _ = handle.wait().await;
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                if past_deadline() {
                    let report = self.task_report().await.unwrap_or_default();
                    let leaks = self
                        .futures
                        .cancel_pending_futures(&self.heap_permit_manager, &report)
                        .await;
                    let _ = tokio::time::timeout(CANCEL_SETTLE_GRACE, wait).await;
                    let forced = self
                        .futures
                        .force_settle_pending(&self.heap_permit_manager)
                        .await;
                    tracing::warn!(
                        leaked = leaks.len(),
                        force_settled = forced,
                        "shutdown deadline reached; abandoned leaked background futures"
                    );
                    if let Some(on_leaks) = on_leaks.take() {
                        on_leaks(&leaks);
                    }
                    abandoned = true;
                    continue;
                }
                if tokio::time::timeout(wait_step(), wait).await.is_err() {
                    let count = self.active_future_count().await;
                    if count != 0 && last_wait_report.elapsed() >= WAIT_LOG_INTERVAL {
                        last_wait_report = tokio::time::Instant::now();
                        on_wait(count);
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                wait.await;
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(on_leaks) = on_leaks {
            on_leaks(&[]);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !abandoned {
            let deadline = tokio::time::Instant::now() + CANCEL_SETTLE_GRACE;
            while self.bex_work.has_work() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }

        self.collect_garbage_with_reason("shutdown", 0).await;
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(error) = tokio::spawn(Arc::clone(self).finish_shutdown_native(shutdown)).await {
            tracing::error!(%error, "native shutdown task failed");
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.finish_network_spans();
            shutdown.complete();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn finish_shutdown_native(self: Arc<Self>, shutdown: ShutdownGuard) {
        #[cfg(not(target_arch = "wasm32"))]
        self.sys_op_ctx
            .http_readers
            .shutdown(std::time::Duration::from_millis(100))
            .await;
        self.finish_network_spans();
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(telemetry) = &self.telemetry {
                let runtime = Arc::clone(&telemetry.runtime);
                let delivery = telemetry.delivery.clone();
                match tokio::task::spawn_blocking(move || {
                    if let Some(sink) = &delivery {
                        sink.start_draining();
                    }
                    runtime.close_span_owners();
                    let processing = runtime.finish();
                    let delivery = delivery.map_or(Ok(()), |sink| sink.finish());
                    #[cfg(feature = "telemetry_diagnostics")]
                    shutdown.engine.report_telemetry_diagnostics();
                    shutdown.complete();
                    delivery.and(processing)
                })
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) if self.initial_telemetry_failure_handled() => {}
                    Ok(Err(error)) => tracing::error!(%error, "telemetry shutdown failed"),
                    Err(error) => tracing::error!(%error, "telemetry shutdown task failed"),
                }
            } else {
                shutdown.complete();
            }
            self.bex_work.join_worker().await;
        }
    }

    fn enqueue_unhandled_spawn_errors(
        &self,
        errors: impl IntoIterator<Item = UnhandledSpawnError>,
    ) {
        self.unhandled_spawn_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queued
            .extend(errors);
        self.drain_unhandled_spawn_errors();
    }

    fn drain_unhandled_spawn_errors(&self) {
        {
            let mut state = self
                .unhandled_spawn_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.delivering || state.handler.is_none() || state.queued.is_empty() {
                return;
            }
            state.delivering = true;
        }

        loop {
            let next = {
                let mut state = self
                    .unhandled_spawn_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(handler) = state.handler.clone() else {
                    state.delivering = false;
                    return;
                };
                let Some(error) = state.queued.pop_front() else {
                    state.delivering = false;
                    return;
                };
                (handler, error)
            };

            let (handler, error) = next;
            if catch_unwind(AssertUnwindSafe(|| handler(error.clone()))).is_err() {
                let mut state = self
                    .unhandled_spawn_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.queued.push_front(error);
                state.handler = None;
                state.delivering = false;
                drop(state);
                tracing::error!(
                    "unhandled spawn error handler panicked; handler removed and report requeued"
                );
                return;
            }
        }
    }

    async fn dispatch_unhandled_spawn_errors(&self) {
        let _delivery = self.unhandled_spawn_delivery.lock().await;
        let pending: Vec<_> = self
            .rooted_unhandled_spawn_errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        if pending.is_empty() {
            return;
        }
        let permit = self.heap_permit_manager.new_permit(()).await;
        let active = permit.acquire().await;
        let vm = self.new_vm(INIT_TASK, None);
        let errors: Vec<_> = pending
            .into_iter()
            .map(|error| {
                let value = match error.value {
                    RootedUnhandledValue::Inline(value) => value,
                    RootedUnhandledValue::Handle(handle) => {
                        let ptr = self
                            .resolve_handle(active.proof(), &handle)
                            .expect("fresh unhandled-error handle must resolve");
                        Value::object(ptr)
                    }
                };
                let is_panic = vm.is_panic(value);
                let value = self
                    .convert_vm_value_to_external_with_type(
                        value,
                        &bex_vm_types::RealizedTy::Unknown,
                        &vm,
                        active.proof(),
                    )
                    .unwrap_or_else(|error| BexExternalValue::String(format!("<{error}>").into()));
                UnhandledSpawnError {
                    report_id: error.report_id,
                    value,
                    trace: error.trace,
                    cancelled: error.cancelled,
                    is_panic,
                }
            })
            .collect();
        drop(active);
        self.enqueue_unhandled_spawn_errors(errors);
    }

    pub fn resolve_handle(
        &self,
        _permit: bex_heap::PermitProof<'_>,
        handle: &bex_external_types::Handle,
    ) -> Option<HeapPtr> {
        use bex_external_types::WeakHeapRef;
        if !self.heap.owns_handle(handle) {
            return None;
        }
        self.heap.resolve_handle_ptr(handle.slab_key())
    }

    pub fn owns_handle(&self, handle: &bex_external_types::Handle) -> bool {
        self.heap.owns_handle(handle)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn issue_cancel_token(
        &self,
        state: bex_vm_types::cancellation::CancelTokenState,
    ) -> Result<BexExternalValue, EngineError> {
        let class = self
            .packages
            .lang_declaration(bex_vm::lang_items::BAML_SPAWN_CANCEL_TOKEN)
            .ok_or_else(|| EngineError::TypeMismatch {
                message: format!("the program declares no `{CANCEL_TOKEN_CLASS}`"),
            })?;
        let bex_vm_types::Object::Class(declaration) = (unsafe { class.get() }) else {
            panic!("the CancelToken lang item is not a class")
        };
        let ty = crate::conversion::to_annotation(&bex_vm_types::RealizedTy::Class(
            bex_vm_types::TypeHead::new(class, declaration.type_tag),
            Box::new([]),
        ))?;
        Ok(BexExternalValue::Adt(
            bex_external_types::BexExternalAdt::CancelToken(
                bex_external_types::CancelTokenCapability::new(
                    Arc::new(state),
                    ty,
                    &(Arc::clone(&self.heap) as Arc<dyn bex_external_types::WeakHeapRef>),
                ),
            ),
        ))
    }

    pub(crate) fn issued(&self, token: &bex_external_types::CancelTokenCapability) -> bool {
        token.issued_by(&(Arc::clone(&self.heap) as Arc<dyn bex_external_types::WeakHeapRef>))
    }

    pub async fn collect_garbage(self: &Arc<Self>) -> bex_heap::GcStats {
        self.collect_garbage_with_reason(EXPLICIT_COLLECTION, 0)
            .await
    }

    pub async fn task_report(self: &Arc<Self>) -> Option<TaskReport> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            tokio::time::timeout(TASK_REPORT_PAUSE_LIMIT, self.task_report_unbounded())
                .await
                .ok()
        }
        #[cfg(target_arch = "wasm32")]
        {
            Some(self.task_report_unbounded().await)
        }
    }

    async fn task_report_for_task(self: &Arc<Self>) -> TaskReport {
        let (send, receive) = tokio::sync::oneshot::channel();
        let engine = Arc::clone(self);
        let build = async move {
            let _ = send.send(engine.task_report().await.unwrap_or_default());
        };
        #[cfg(not(target_arch = "wasm32"))]
        tokio::spawn(build);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(build);
        receive.await.unwrap_or_default()
    }

    async fn task_report_unbounded(self: &Arc<Self>) -> TaskReport {
        #[cfg(not(target_arch = "wasm32"))]
        let park_request_guard = ParkRequestGuard::new(Arc::clone(&self.park_requested));
        let mut heap_guard = self.heap_permit_manager.request_park().await;
        #[cfg(not(target_arch = "wasm32"))]
        drop(park_request_guard);
        let mut seen = Vec::new();
        let mut origins = HashMap::new();
        heap_guard.for_each_holder(|holder| {
            let Some(holder) = holder.as_any_mut() else {
                return;
            };
            if let Some(thread) = holder.downcast_mut::<BexThread>() {
                seen.push(task_report::SeenTask {
                    id: thread.vm.thread_id,
                    settles: thread.settles_future,
                    parked: thread.parked.clone(),
                    frames: thread.vm.stack_trace(),
                });
            } else if let Some(futures) = holder.downcast_mut::<future::FutureManagerInner>() {
                origins.extend(futures.origins());
            }
        });
        let blocked_by = self.monitors.blocked_by();
        drop(heap_guard);
        TaskReport::build(seen, &origins, &blocked_by)
    }

    fn answer_task_query(self: &Arc<Self>, op: SysOp, args: &[BexExternalValue]) -> SysOpResult {
        let future = match args.first() {
            Some(BexExternalValue::Int(id)) => usize::try_from(*id).ok().map(FutureId::from_usize),
            _ => None,
        };
        let engine = Arc::clone(self);
        SysOpResult::Async(Box::pin(async move {
            let report = match future {
                Some(_) => engine.task_report_for_task().await,
                None => TaskReport::default(),
            };
            Ok(sys_types::OpValue::External(
                if op == SysOp::BamlFutureTaskStack {
                    future
                        .and_then(|future| report.task_settling(future))
                        .map_or(BexExternalValue::Null, StuckTask::stack_trace_value)
                } else {
                    let held_up = future.map(|future| report.holding_up(future));
                    BexExternalValue::String(held_up.unwrap_or_default().to_string().into())
                },
            ))
        }))
    }

    async fn collect_garbage_with_reason(
        self: &Arc<Self>,
        reason: &'static str,
        finalizer_id: u64,
    ) -> bex_heap::GcStats {
        let cycle = bex_heap::GcCycleProfiler::start();
        #[cfg(not(target_arch = "wasm32"))]
        let park_request_guard = ParkRequestGuard::new(Arc::clone(&self.park_requested));
        let heap_guard = self.heap_permit_manager.request_park().await;
        #[cfg(not(target_arch = "wasm32"))]
        drop(park_request_guard);

        Box::pin(self.collect_garbage_parked(reason, heap_guard, cycle, finalizer_id)).await
    }

    async fn collect_garbage_parked(
        self: &Arc<Self>,
        reason: &'static str,
        mut heap_guard: HeapGuard<'_>,
        mut cycle: bex_heap::GcCycleProfiler,
        finalizer_id: u64,
    ) -> bex_heap::GcStats {
        #[cfg(not(target_arch = "wasm32"))]
        let mut gc_telemetry = telemetry_state::GcTelemetry::start(self.telemetry.as_ref());
        let cleanup_version = self.bex_work.cleanup_version();
        cycle.parked();

        let mut all_roots = self.heap.collect_handle_roots();

        heap_guard.collect_roots(&mut all_roots);
        all_roots.extend(self.heap.hotswap_roots());

        tracing::debug!(
            "GC: {} total roots from {} handles and {} parked heap permits",
            all_roots.len(),
            self.heap.stats().active_handles,
            heap_guard.num_permits(),
        );

        cycle.roots_scanned();

        let abort_on_unwind = AbortOnCollectionUnwind;

        let (mut stats, _remapped_roots, forwarding) =
            unsafe { self.heap.collect_garbage(&all_roots) };

        cycle.heap_done();

        #[cfg(feature = "heap_debug")]
        for &ptr in &all_roots {
            assert!(
                forwarding.get(ptr).is_some(),
                "heap_debug: post-GC integrity sweep — root {ptr:?} was not \
                 reached by the GC BFS (collect_roots produced it but it is \
                 not in the forwarding map)"
            );
        }

        heap_guard.forward_roots(&mut bex_vm_types::ForwardRoots::new(
            &forwarding,
            &*self.heap,
        ));
        self.heap.hotswap_forward(&heap_guard, &forwarding);

        #[cfg(feature = "heap_debug")]
        {
            let mut roots_after = self.heap.collect_handle_roots();
            heap_guard.collect_roots(&mut roots_after);
            for &ptr in &roots_after {
                assert!(
                    !forwarding.in_from_space(ptr),
                    "heap_debug: post-forward_roots — root {ptr:?} still points \
                     into the inactive space (forward_roots missed it)"
                );
            }
        }

        self.heap.verify_quick();
        drop(forwarding);

        drop(abort_on_unwind);

        let unhandled_spawn_errors = self
            .heap
            .take_unhandled_spawn_errors()
            .into_iter()
            .map(|error| {
                let value = error
                    .value
                    .as_object_ptr()
                    .map_or(RootedUnhandledValue::Inline(error.value), |ptr| {
                        RootedUnhandledValue::Handle(self.heap.create_handle(ptr))
                    });
                RootedUnhandledSpawnError {
                    report_id: error.future_id.as_usize(),
                    value,
                    trace: error.trace,
                    cancelled: error.cancelled,
                }
            })
            .collect::<VecDeque<_>>();
        self.rooted_unhandled_spawn_errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(unhandled_spawn_errors);

        let pending_finalizers = self
            .heap
            .take_pending_finalizers()
            .into_iter()
            .map(|(instance, cleanup)| RootedPendingFinalizer {
                instance: self.heap.create_handle(instance),
                cleanup: self.heap.create_handle(cleanup),
            })
            .collect::<Vec<_>>();
        let finalizer_target_id = {
            let mut state = self
                .finalizers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for item in pending_finalizers {
                state.next_id += 1;
                let id = state.next_id;
                state.pending.insert(id, item);
            }
            state.next_id
        };

        self.bex_work.collected(cleanup_version);
        drop(heap_guard);
        cycle.released();
        #[cfg(not(target_arch = "wasm32"))]
        gc_telemetry.finish(self.telemetry.as_ref(), &self.heap, &stats, reason);

        bex_external_types::host_value::host_release_dispatch::drain();

        self.dispatch_unhandled_spawn_errors().await;

        self.drain_finalizers(
            finalizer_target_id,
            finalizer_id,
            reason == EXPLICIT_COLLECTION,
        )
        .await;

        cycle.finish(&mut stats, reason, &self.heap);
        tracing::debug!(
            "GC completed: {} live, {} collected",
            stats.live_count,
            stats.collected_count
        );

        stats
    }

    pub async fn call_function(
        self: &Arc<Self>,
        function_name: &str,
        args: Vec<BexExternalValue>,
        call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexExternalValue, EngineError> {
        self.call_function_with_outcome(function_name, args, call_ctx, copy_objects)
            .await
            .and_then(|result| result.value)
    }

    pub async fn call_function_with_outcome(
        self: &Arc<Self>,
        function_name: &str,
        args: Vec<BexExternalValue>,
        mut call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexCallResult, EngineError> {
        call_ctx.bind_timeout(self.engine_id, self.invocation_clock)?;
        let args = args
            .into_iter()
            .map(|arg| BexCallArg::Provided(Box::new(arg)))
            .collect();
        self.call_function_bound_args_with_outcome(function_name, args, call_ctx, copy_objects)
            .await
    }

    pub async fn call_function_bound_args(
        self: &Arc<Self>,
        function_name: &str,
        args: Vec<BexCallArg>,
        call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexExternalValue, EngineError> {
        self.call_function_bound_args_with_outcome(function_name, args, call_ctx, copy_objects)
            .await
            .and_then(|result| result.value)
    }

    pub async fn call_function_bound_args_with_outcome(
        self: &Arc<Self>,
        function_name: &str,
        args: Vec<BexCallArg>,
        call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexCallResult, EngineError> {
        self.call_named_with_outcome(function_name, SentArgs::Host(args), call_ctx, copy_objects)
            .await
    }

    pub(crate) async fn call_function_for_runtime(
        self: &Arc<Self>,
        function_name: &str,
        args: Vec<sys_types::OpValue>,
        call_ctx: FunctionCallContext,
    ) -> Result<sys_types::OpValue, EngineError> {
        let result = self
            .call_named_with_outcome(
                function_name,
                SentArgs::Runtime(args),
                call_ctx,
                 false,
            )
            .await
            .and_then(|result| result.value)?;
        self.runtime_result(result).await
    }

    async fn call_named_with_outcome(
        self: &Arc<Self>,
        function_name: &str,
        args: SentArgs,
        mut call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexCallResult, EngineError> {
        call_ctx.bind_timeout(self.engine_id, self.invocation_clock)?;
        let (function, kind) = self.lookup_function(function_name)?;
        let result = self
            .call_resolved_with_trace(function, kind, function_name, args, call_ctx, copy_objects)
            .await;
        #[cfg(not(target_arch = "wasm32"))]
        if self
            .initial_cloud_auth_cancel()
            .is_some_and(CancellationToken::is_cancelled)
            && let Some(error) = self.initial_cloud_authorization_error()
        {
            return Err(error);
        }
        result
    }

    async fn call_resolved_with_trace(
        self: &Arc<Self>,
        function_index: HeapPtr,
        kind: bex_vm_types::FunctionKind,
        function_name: &str,
        args: SentArgs,
        FunctionCallContext {
            host_call_id,
            boundary,
            logger,
            cancel,
            cancel_tokens,
            inherited_state,
            trace_options,
            trace_reservation,
            host_environment,
            finalizer_id,
            timeout: _,
            deadline_ns: _,
            deadline,
            bound_runtime: _,
            type_args,
        }: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexCallResult, EngineError> {
        if matches!(kind, bex_vm_types::FunctionKind::NativeUnresolved) {
            return Err(EngineError::NotInvokableAsEntry {
                name: function_name.to_string(),
                kind: format!("{kind:?}"),
            });
        }
        Self::validate_bound_args(function_index, function_name, &args)?;
        let return_type = Self::function_return_type_of(function_index).unwrap_or(RuntimeTy::Null);
        let throws_type = Self::function_throws_type_of(function_index);

        let params = Self::function_params_of(function_index)?;
        let declared_param_types: Vec<bex_vm_types::RuntimeTy> =
            params.iter().map(|(_, ty, _)| (*ty).clone()).collect();

        let mut thread = self
            .new_entry_thread(CancellationToken::new(), inherited_state.as_ref())
            .await;
        self.prepare_invocation_state(
            &mut thread,
            inherited_state.as_ref(),
            trace_options,
            trace_reservation,
            host_environment,
            finalizer_id,
        )?;
        self.prepare_cancellation(
            &mut thread,
            Some(function_index),
            cancel,
            &cancel_tokens,
            inherited_state,
            deadline,
        )?;

        let host_named: Vec<String> = type_args.keys().cloned().collect();
        let mut type_args: IndexMap<String, bex_vm_types::RuntimeTy> = type_args
            .into_iter()
            .map(|(name, ty)| {
                self.anchor_wire_ty(thread.proof(), &thread.vm, &ty)
                    .map(|anchored| (name, bex_vm_types::RuntimeTy::from(anchored)))
            })
            .collect::<Result<_, _>>()?;
        for (idx, declared) in declared_param_types.iter().enumerate() {
            let Some(handle) = args.handle(idx) else {
                continue;
            };
            if let Some(ptr) = self.resolve_handle(thread.proof(), handle)
                && let Some(live) = Self::landed_ty(&thread.vm, Value::object(ptr))
            {
                crate::conversion::collect_live_type_var_bindings(declared, &live, &mut type_args);
            }
        }
        let landed = self
            .land_args(&mut thread, args)
            .map_err(|(idx, refusal)| argument_refused(function_name, &params, idx, &refusal))?;

        let declared_generic_params = Self::function_generic_params_of(function_index);
        if let Some(stray) = host_named
            .iter()
            .find(|name| !declared_generic_params.iter().any(|p| p == *name))
        {
            return Err(EngineError::TypeMismatch {
                message: format!(
                    "`{}` declares no type parameter `{}`; its type parameters are [{}]",
                    host_display_name(function_name),
                    bex_external_types::Bounded::text(stray),
                    declared_generic_params.join(", ")
                ),
            });
        }
        let callee_is_generic = !declared_generic_params.is_empty()
            || declared_param_types
                .iter()
                .chain(std::iter::once(&return_type))
                .chain(throws_type.iter())
                .any(crate::conversion::contains_type_var);

        if callee_is_generic {
            Self::infer_type_args_from_landed(
                &thread,
                &declared_param_types,
                &landed,
                &mut type_args,
                function_name,
            )?;
        }

        if callee_is_generic {
            let class_prefix = if self.method_owner(function_index).is_some() {
                self.enclosing_class_generic_param_count(function_index)
            } else {
                0
            };
            if let Some(name) = declared_generic_params
                .iter()
                .skip(class_prefix)
                .find(|p| !type_args.contains_key(p.as_str()))
            {
                return Err(EngineError::TypeMismatch {
                    message: friendly_must_specify(
                        function_name,
                        &declared_generic_params,
                        name.as_str(),
                    ),
                });
            }
        }
        let Object::Function(function) = (unsafe { function_index.get() }) else {
            return Err(EngineError::TypeMismatch {
                message: format!("`{function_name}` is not a function"),
            });
        };
        let signature =
            CallSignature::of_function(&thread.vm, function, &declared_generic_params, type_args)
                .map_err(|refusal| match refusal {
                SignatureRefusal::Unbound(name) => EngineError::TypeMismatch {
                    message: friendly_must_specify(
                        function_name,
                        &declared_generic_params,
                        name.as_str(),
                    ),
                },
                SignatureRefusal::Internal(error) => error,
            })?;

        let vm_args: Vec<Value> = landed
            .into_iter()
            .enumerate()
            .map(|(idx, value)| match value {
                Some(value) => {
                    Self::check_member(&thread, value, &signature.params[idx]).map_err(
                        |refusal| {
                            if callee_is_generic {
                                EngineError::TypeMismatch {
                                    message: friendly_arg_type_mismatch(
                                        function_name,
                                        idx,
                                        &format!("does not fit: {refusal}"),
                                    ),
                                }
                            } else {
                                argument_refused(function_name, &params, idx, &refusal)
                            }
                        },
                    )?;
                    Ok(value)
                }
                None => Ok(Value::OMITTED_ARG),
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        self.prepare_entry_point(
            thread,
            function_index,
            vm_args,
            signature,
            host_call_id,
            boundary,
            logger,
            copy_objects,
        )?
        .admit()?
        .execute()
        .await
    }

    #[cfg(test)]
    async fn new_root_thread(
        self: &Arc<Self>,
        cancel: CancellationToken,
    ) -> ActiveHeapPermit<BexThread> {
        self.new_entry_thread(cancel, None).await
    }

    async fn new_entry_thread(
        self: &Arc<Self>,
        cancel: CancellationToken,
        inherited: Option<&InheritedInvocationState>,
    ) -> ActiveHeapPermit<BexThread> {
        let mut vm = self.new_vm(
            self.next_bex_thread_id(),
            match inherited.and_then(|state| state.ancestry.as_ref()) {
                Some(ancestry) => {
                    EngineTelemetry::new_child(self.telemetry.as_ref(), Some(ancestry))
                }
                None => EngineTelemetry::new_root(self.telemetry.as_ref()),
            },
        );
        vm.set_root_context(self.launch_context.clone());
        let root_thread = BexThread::new_root(vm, TaskCancel::root(cancel));
        let inactive = self.heap_permit_manager.new_permit(root_thread).await;
        inactive.acquire().await
    }

    pub async fn hotswap_patch(
        self: &Arc<Self>,
        files: IndexMap<String, String>,
    ) -> Result<Vec<String>, HotswapError> {
        let Some(baseline) = &self.hotswap_baseline else {
            return Err(HotswapError::Disabled);
        };
        let compiler = self
            .runtime_compiler
            .clone()
            .ok_or(HotswapError::NoCompiler)?;
        let _serial = self.hotswap_lock.lock().await;
        let thread = self.new_admin_thread().await;
        let root = thread.vm.hotswap_root();
        let request = {
            let aliased = thread.vm.hotswap_dependencies(root);
            let packages = Self::mounts_reached(&thread.vm, &aliased)
                .map_err(|error| HotswapError::Compile(error.to_string()))?;
            bex_vm_types::RuntimeCompileRequest {
                files,
                packages,
                aliases: aliased
                    .iter()
                    .map(|(alias, ptr)| {
                        (
                            alias.clone(),
                            bex_vm_types::RuntimePackageIdentity::of(*ptr),
                        )
                    })
                    .collect(),
                record_build: None,
            }
        };
        let inactive = thread.release();
        let compiled = catch_unwind(AssertUnwindSafe(|| {
            let fingerprints = compiler.declaration_fingerprints(&request.files);
            compiler
                .compile(request)
                .map(|artifact| (artifact, fingerprints))
        }));
        let thread = inactive.acquire().await;
        let (artifact, fingerprints) = match compiled {
            Ok(Ok(compiled)) => compiled,
            Ok(Err(diagnostics)) => {
                let messages: Vec<String> = diagnostics
                    .into_iter()
                    .filter(|diagnostic| {
                        diagnostic.severity == bex_vm_types::RuntimeDiagnosticSeverity::Error
                    })
                    .map(|diagnostic| diagnostic.message)
                    .collect();
                return Err(HotswapError::Compile(messages.join("\n")));
            }
            Err(_) => return Err(HotswapError::Compile("the compiler panicked".to_string())),
        };
        let installed = self
            .hotswap_install(thread, &artifact, baseline, &fingerprints)
            .await;
        let reported = installed.map(|names| {
            let mut applied = self
                .hotswap_applied
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let changes = bex_vm::hotswap::hotswap_changes(&applied, &fingerprints);
            *applied = fingerprints;
            names
                .into_iter()
                .filter(|name| changes.contains(name))
                .collect()
        });
        self.maybe_collect_garbage(0).await;
        reported
    }

    async fn hotswap_install(
        self: &Arc<Self>,
        mut thread: ActiveHeapPermit<BexThread>,
        artifact: &bex_vm::RuntimeCompileArtifact,
        baseline: &bex_vm_types::DeclFingerprints,
        fingerprints: &bex_vm_types::DeclFingerprints,
    ) -> Result<Vec<String>, HotswapError> {
        let root = thread.vm.hotswap_root();
        let aliased = thread.vm.hotswap_dependencies(root);
        let applied = self
            .hotswap_applied
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let initializers = thread
            .vm
            .hotswap_prepare_patch(root, artifact, baseline, &applied, fingerprints, &aliased)
            .map_err(HotswapError::Rejected)?;
        for index in 0..initializers {
            let helper = thread.vm.hotswap_initializer(index);
            thread.vm.set_entry_point(helper, &[]);
            let value = loop {
                match thread.vm.exec() {
                    Ok(VmExecState::Complete(value)) => break value,
                    Ok(VmExecState::Event { .. } | VmExecState::Log { .. }) => {
                        thread.vm.stack.push(Value::NULL);
                    }
                    Ok(VmExecState::EarlyYield) => thread = thread.release().acquire().await,
                    Ok(VmExecState::Checkpoint) => thread.vm.pass_checkpoint(),
                    Ok(_) => {
                        return Err(HotswapError::Initializer(
                            "an initializer may not wait, spawn or perform io".to_string(),
                        ));
                    }
                    Err(error) => {
                        return Err(HotswapError::Initializer(describe_init_failure(
                            &self.heap,
                            thread.proof(),
                            &thread.vm.hotswap_package_name(),
                            &error,
                            &HashMap::new(),
                        )));
                    }
                }
            };
            thread.vm.hotswap_store_initialized(index, value);
        }
        let names = thread.vm.hotswap_queue();
        let _abandon = CancelPendingSwaps(&self.heap);
        drop(thread.release());
        {
            #[cfg(not(target_arch = "wasm32"))]
            let park_request_guard = ParkRequestGuard::new(Arc::clone(&self.park_requested));
            let parked = self.heap_permit_manager.request_park().await;
            #[cfg(not(target_arch = "wasm32"))]
            drop(park_request_guard);
            self.heap.hotswap_apply_pending(&parked);
        }
        Ok(names)
    }

    async fn new_admin_thread(self: &Arc<Self>) -> ActiveHeapPermit<BexThread> {
        let mut vm = self.new_vm(self.next_bex_thread_id(), None);
        vm.set_root_context(self.launch_context.clone());
        let thread = BexThread::new_root(vm, TaskCancel::root(CancellationToken::new()));
        self.heap_permit_manager
            .new_permit(thread)
            .await
            .acquire()
            .await
    }

    fn new_vm(
        &self,
        thread_id: NonZeroU64,
        telemetry: Option<bex_vm::telemetry::TelemetryState>,
    ) -> BexVm {
        BexVm::new(
            Arc::clone(&self.heap),
            VmGlobals::Shared(self.globals.clone()),
            #[cfg(not(target_arch = "wasm32"))]
            Arc::clone(&self.park_requested.raised),
            Arc::clone(&self.argv),
            Arc::clone(&self.packages),
            Arc::clone(&self.dynamic_dispatch),
            Arc::clone(&self.error_class_ptrs),
            Arc::clone(&self.panic_class_ptrs),
            Arc::clone(&self.stdlib_heads),
            Arc::clone(&self.monitors),
            thread_id,
            telemetry,
            self.trace_scope,
        )
    }

    fn infer_type_args_from_landed(
        thread: &ActiveHeapPermit<BexThread>,
        declared_param_types: &[bex_vm_types::RuntimeTy],
        landed: &[Option<Value>],
        type_args: &mut IndexMap<String, bex_vm_types::RuntimeTy>,
        function_name: &str,
    ) -> Result<(), EngineError> {
        let mut pairs: Vec<(bex_vm_types::RuntimeTy, bex_vm_types::RuntimeTy)> = Vec::new();
        for (declared, value) in declared_param_types.iter().zip(landed) {
            let Some(value) = value else {
                continue;
            };
            let Some(actual) = Self::landed_ty(&thread.vm, *value) else {
                continue;
            };
            pairs.push((declared.clone(), actual));
        }
        let inferred = crate::conversion::infer_bindings_runtime_checked(&pairs, &thread.vm)
            .map_err(|detail| EngineError::TypeMismatch {
                message: friendly_inference_conflict(function_name, &detail),
            })?;

        let poisoned = crate::conversion::closure_poisoned_vars(declared_param_types);
        for (name, ty) in inferred {
            if poisoned.contains(&name) {
                continue;
            }
            type_args.entry(name).or_insert(ty);
        }
        let mut absorbed = rustc_hash::FxHashSet::default();
        for (formal, actual) in &pairs {
            baml_type_runtime::absorbed_type_vars(
                &baml_type::Ty::from(formal),
                &baml_type::Ty::from(actual),
                &thread.vm,
                &mut absorbed,
            );
        }
        for name in absorbed {
            let name = name.to_string();
            if poisoned.contains(&name) {
                continue;
            }
            type_args
                .entry(name)
                .or_insert(bex_vm_types::RuntimeTy::Never);
        }
        Ok(())
    }

    fn check_type_arg_bounds(
        vm: &BexVm,
        entry_ptr: HeapPtr,
        type_args: &indexmap::IndexMap<String, bex_vm_types::RealizedTy>,
    ) -> Result<(), EngineError> {
        let Object::Function(func) = (unsafe { entry_ptr.get() }) else {
            return Ok(());
        };
        if func.generic_param_bounds.iter().all(Vec::is_empty) {
            return Ok(());
        }
        let full_name = func.name();
        let name = host_display_name(&full_name);
        let frame: Vec<Option<bex_vm_types::RealizedTy>> = func
            .type_param_names
            .iter()
            .map(|slot| type_args.get(slot).cloned())
            .collect();
        let slot_name = |slot: usize| {
            func.type_param_names
                .get(slot)
                .map_or_else(|| format!("#{slot}"), ToString::to_string)
        };
        let filled_frame: Vec<bex_vm_types::RealizedTy> = frame
            .iter()
            .map(|slot| slot.clone().unwrap_or(bex_vm_types::RealizedTy::Never))
            .collect();
        for (slot, bounds) in func.generic_param_bounds.iter().enumerate() {
            let Some(first) = bounds.first() else {
                continue;
            };
            let var = slot_name(slot);
            let Some(Some(ty)) = frame.get(slot) else {
                return Err(EngineError::TypeMismatch {
                    message: format!(
                        "`{name}` is a generic BAML function whose type parameter `{var}` must \
                         be one concrete type that implements `{}`, and this call does not \
                         bind `{var}`; pass it in `type_args`.",
                        bex_vm_types::Ty::Interface(first.interface, Box::new([]), Box::new([]))
                    ),
                });
            };
            if !vm.bound_admits(ty) {
                return Err(EngineError::TypeMismatch {
                    message: format!(
                        "`{name}` is a generic BAML function whose type parameter `{var}` must \
                         be one concrete type that implements `{}`; `{}` is not a concrete \
                         type.",
                        bex_vm_types::Ty::Interface(first.interface, Box::new([]), Box::new([])),
                        bex_external_types::Bounded::ty(ty.to_string())
                    ),
                });
            }
            for bound in bounds {
                let mut unbound_read: Option<usize> = None;
                let mut note_read = |slot: u32| {
                    let slot = slot as usize;
                    if unbound_read.is_none() && !matches!(frame.get(slot), Some(Some(_))) {
                        unbound_read = Some(slot);
                    }
                };
                for template in bound
                    .args
                    .iter()
                    .chain(bound.assoc.iter().map(|(_, template)| template))
                {
                    template.for_each_type_arg_ref(&mut note_read);
                }
                if let Some(read) = unbound_read {
                    let read = slot_name(read);
                    return Err(EngineError::TypeMismatch {
                        message: format!(
                            "`{name}` is a generic BAML function whose type parameter `{var}` has \
                             a bound that reads `{read}`, and this call does not bind `{read}`; \
                             pass it in `type_args`."
                        ),
                    });
                }
                let substitute = |template: &bex_vm_types::TyTemplate| {
                    template.substitute(&filled_frame, vm).map_err(|error| {
                        EngineError::VmInternalError(
                            bex_vm::errors::VmInternalError::TypeSubstitution {
                                message: format!(
                                    "bound of `{var}` on `{name}` is not realized: {error}"
                                ),
                            },
                        )
                    })
                };
                let args = bound
                    .args
                    .iter()
                    .map(substitute)
                    .collect::<Result<Box<[_]>, _>>()?;
                let assoc = bound
                    .assoc
                    .iter()
                    .map(|(assoc_name, template)| {
                        substitute(template).map(|ty| (assoc_name.clone(), ty))
                    })
                    .collect::<Result<Box<[_]>, _>>()?;
                let required = bex_vm_types::Ty::Interface(
                    bound.interface,
                    args.iter().cloned().map(bex_vm_types::Ty::from).collect(),
                    assoc
                        .iter()
                        .map(|(assoc_name, ty)| {
                            (assoc_name.clone(), bex_vm_types::Ty::from(ty.clone()))
                        })
                        .collect(),
                );
                match vm.check_bound(ty, (bound.interface, args, assoc), None) {
                    bex_vm::BoundCheck::Satisfied => {}
                    bex_vm::BoundCheck::NotConcrete => {
                        unreachable!("`bound_admits` held for `{ty}` above")
                    }
                    bex_vm::BoundCheck::NotImplemented => {
                        return Err(EngineError::TypeMismatch {
                            message: format!(
                                "`{name}` is a generic BAML function whose type parameter \
                                 `{var}` must implement `{}`; `{}` does not.",
                                bex_external_types::Bounded::ty(required.to_string()),
                                bex_external_types::Bounded::ty(ty.to_string())
                            ),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn prepare_entry_point(
        self: &Arc<Self>,
        thread: ActiveHeapPermit<BexThread>,
        entry_ptr: HeapPtr,
        vm_args: Vec<Value>,
        CallSignature {
            type_args,
            params: _,
            ret,
            throws,
        }: CallSignature,
        host_call_id: CallId,
        boundary: BoundaryContext,

        logger: TraceLogger,

        copy_objects: bool,
    ) -> Result<PreparedInvocation, EngineError> {
        Self::check_type_arg_bounds(&thread.vm, entry_ptr, &type_args)?;
        let return_type = self.hold_ty(ret);
        let throws_type = throws.map(|ty| self.hold_ty(ty));
        Ok(PreparedInvocation {
            runtime: Arc::clone(self),
            thread,
            entry_ptr,
            vm_args,
            type_args,
            return_type,
            throws_type,
            host_call_id,
            boundary,
            logger,
            copy_objects,
        })
    }

    pub async fn call_callable(
        self: &Arc<Self>,
        handle: bex_external_types::Handle,
        args: Vec<BexExternalValue>,
        call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexExternalValue, EngineError> {
        self.call_callable_with_outcome_impl(
            handle,
            CallableArgs::Positional(args),
            call_ctx,
            copy_objects,
        )
        .await
        .and_then(|result| result.value)
    }

    pub(crate) async fn call_callable_for_runtime(
        self: &Arc<Self>,
        handle: bex_external_types::Handle,
        args: Vec<sys_types::OpValue>,
        call_ctx: FunctionCallContext,
    ) -> Result<sys_types::OpValue, EngineError> {
        let result = self
            .call_callable_with_outcome_impl(
                handle,
                CallableArgs::Runtime(args),
                call_ctx,
                 false,
            )
            .await
            .and_then(|result| result.value)?;
        self.runtime_result(result).await
    }

    async fn runtime_result(
        &self,
        result: BexExternalValue,
    ) -> Result<sys_types::OpValue, EngineError> {
        let BexExternalValue::Handle(handle) = result else {
            return Ok(sys_types::OpValue::External(result));
        };
        let vm = self.new_vm(self.next_bex_thread_id(), None);
        let permit = self
            .heap_permit_manager
            .new_permit(())
            .await
            .acquire()
            .await;
        let ptr = self
            .resolve_handle(permit.proof(), &handle)
            .ok_or_else(|| EngineError::Other("a callback's result handle is stale".to_string()))?;
        self.runtime_value(&vm, permit.proof(), Value::object(ptr))
    }

    fn runtime_value(
        &self,
        vm: &BexVm,
        proof: bex_heap::PermitProof<'_>,
        value: Value,
    ) -> Result<sys_types::OpValue, EngineError> {
        if let Some(ptr) = value.as_object_ptr() {
            match unsafe { ptr.get() } {
                Object::RustInstance(instance) => {
                    if let Some(&class) = self.runtime_built_classes.get(&instance.class) {
                        return Ok(sys_types::OpValue::RustInstance {
                            class,
                            payload: instance.payload.clone(),
                        });
                    }
                }
                Object::Instance => {
                    let instance =
                        unsafe { bex_vm_types::InstanceRef::of(ptr) }.expect("an instance pointer");
                    if let Some(&class) = self.runtime_built_classes.get(&instance.class()) {
                        let fields = instance
                            .fields()
                            .map(|field| match field {
                                bex_vm_types::Field::Value(value) => {
                                    self.runtime_value(vm, proof, value)
                                }
                                bex_vm_types::Field::Float(float) => {
                                    Ok(sys_types::OpValue::External(BexExternalValue::Float(float)))
                                }
                                bex_vm_types::Field::Int(int) => {
                                    Ok(sys_types::OpValue::External(BexExternalValue::Int(int)))
                                }
                            })
                            .collect::<Result<_, _>>()?;
                        return Ok(sys_types::OpValue::Instance { class, fields });
                    }
                }
                _ => {}
            }
        }
        let own_ty = vm
            .value_concrete_ty(value)
            .ok_or_else(|| EngineError::TypeMismatch {
                message: "a callback returned a value with no BAML type".to_string(),
            })?;
        self.convert_vm_value_to_external_with_type(
            value,
            &bex_vm_types::RealizedTy::from(own_ty),
            vm,
            proof,
        )
        .map(sys_types::OpValue::External)
    }

    pub async fn call_callable_named(
        self: &Arc<Self>,
        handle: bex_external_types::Handle,
        required: indexmap::IndexMap<String, BexExternalValue>,
        optional: indexmap::IndexMap<String, BexExternalValue>,
        call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexExternalValue, EngineError> {
        self.call_callable_with_outcome_impl(
            handle,
            CallableArgs::Named { required, optional },
            call_ctx,
            copy_objects,
        )
        .await
        .and_then(|result| result.value)
    }

    async fn call_callable_with_outcome_impl(
        self: &Arc<Self>,
        handle: bex_external_types::Handle,
        args: CallableArgs,
        mut call_ctx: FunctionCallContext,
        copy_objects: bool,
    ) -> Result<BexCallResult, EngineError> {
        call_ctx.bind_timeout(self.engine_id, self.invocation_clock)?;
        let FunctionCallContext {
            host_call_id,
            boundary,
            logger,
            cancel,
            cancel_tokens,
            inherited_state,
            trace_options,
            trace_reservation,
            host_environment,
            finalizer_id,
            timeout: _,
            deadline_ns: _,
            deadline,
            bound_runtime: _,
            type_args,
        } = call_ctx;
        if !type_args.is_empty() {
            return Err(EngineError::TypeMismatch {
                message: "a callable value is already specialized and takes no type arguments"
                    .to_string(),
            });
        }
        let mut thread = self
            .new_entry_thread(CancellationToken::new(), inherited_state.as_ref())
            .await;

        let entry_ptr = self
            .resolve_handle(thread.proof(), &handle)
            .ok_or_else(|| {
                EngineError::Other("call_callable: stale callable handle".to_string())
            })?;

        let (entry, receiver, seed_type_args, callee) = match thread.vm.get_object(entry_ptr) {
            Object::Function(_) => (entry_ptr, None, Vec::new(), Callee::Function(entry_ptr)),
            Object::GenericFunction(gf) => {
                let type_args = gf.type_args.to_vec();
                let inner = thread.vm.globals.get(thread.proof(), gf.function);
                let func_ptr = inner.as_object_ptr().ok_or_else(|| {
                    EngineError::Other(
                        "call_callable: function wrapper resolves to no object".to_string(),
                    )
                })?;
                (func_ptr, None, type_args, Callee::Function(func_ptr))
            }
            Object::Closure(closure) => (
                entry_ptr,
                None,
                closure.captured_type_args.to_vec(),
                Callee::Function(closure.function),
            ),
            Object::BoundMethod(bm) => (
                bm.function,
                Some(bm.receiver),
                bm.type_args.to_vec(),
                Callee::Function(bm.function),
            ),
            Object::HostClosure(host) => {
                let param_names = host
                    .params
                    .iter()
                    .enumerate()
                    .map(|(index, param)| {
                        param
                            .name
                            .as_ref()
                            .map_or_else(|| format!("arg{index}"), ToString::to_string)
                    })
                    .collect();
                let param_has_default = host
                    .params
                    .iter()
                    .map(baml_type::RealizedFunctionParamTy::is_optional)
                    .collect();
                (
                    entry_ptr,
                    None,
                    Vec::new(),
                    Callee::Host {
                        signature: Box::new(CallSignature::of_host_closure(host)),
                        arity: host.arity,
                        param_names,
                        param_has_default,
                    },
                )
            }
            other => {
                return Err(EngineError::TypeMismatch {
                    message: format!("call_callable: handle is not callable ({other:?})"),
                });
            }
        };

        self.prepare_invocation_state(
            &mut thread,
            inherited_state.as_ref(),
            trace_options,
            trace_reservation,
            host_environment,
            finalizer_id,
        )?;
        self.prepare_cancellation(
            &mut thread,
            match &callee {
                Callee::Function(function) => Some(*function),
                Callee::Host { .. } => None,
            },
            cancel,
            &cancel_tokens,
            inherited_state,
            deadline,
        )?;

        let (declared, return_type, throws_type, arity, param_names, param_has_default, slot_names) =
            match &callee {
                Callee::Host {
                    signature,
                    arity,
                    param_names,
                    param_has_default,
                } => (
                    signature
                        .params
                        .iter()
                        .map(bex_vm_types::RuntimeTy::from)
                        .collect::<Vec<_>>(),
                    bex_vm_types::RuntimeTy::from(&signature.ret),
                    signature.throws.as_ref().map(bex_vm_types::RuntimeTy::from),
                    *arity,
                    param_names.clone(),
                    param_has_default.clone(),
                    Vec::new(),
                ),
                Callee::Function(function) => match thread.vm.get_object(*function) {
                    Object::Function(func) => {
                        if matches!(func.kind, bex_vm_types::FunctionKind::NativeUnresolved) {
                            return Err(EngineError::NotInvokableAsEntry {
                                name: func.name(),
                                kind: format!("{:?}", func.kind),
                            });
                        }
                        let slot_names: Vec<String> =
                            (0..func.display_type_params.len().max(seed_type_args.len()))
                                .map(|i| {
                                    func.display_type_params.get(i).map_or_else(
                                        || i.to_string(),
                                        |p| p.split_whitespace().next().unwrap_or(p).to_string(),
                                    )
                                })
                                .collect();
                        let slot_types: Vec<bex_vm_types::RuntimeTy> = slot_names
                            .iter()
                            .enumerate()
                            .map(|(i, name)| {
                                seed_type_args.get(i).map_or_else(
                                    || {
                                        bex_vm_types::RuntimeTy::TypeVar(baml_type::ParamTy::new(
                                            u32::try_from(i).unwrap_or(u32::MAX),
                                            baml_type::Name::new(name.as_str()),
                                        ))
                                    },
                                    bex_vm_types::RuntimeTy::from,
                                )
                            })
                            .collect();
                        (
                            func.param_types
                                .iter()
                                .map(|t| t.substitute_symbolic(&slot_types))
                                .collect(),
                            func.return_type.substitute_symbolic(&slot_types),
                            match &func.throws_type {
                                baml_type::TyTemplate::Never => None,
                                t => Some(t.substitute_symbolic(&slot_types)),
                            },
                            func.arity,
                            func.param_names.clone(),
                            func.param_has_default.clone(),
                            slot_names,
                        )
                    }
                    _ => {
                        return Err(EngineError::TypeMismatch {
                            message: "call_callable: value does not wrap a function".to_string(),
                        });
                    }
                },
            };

        let self_offset = usize::from(receiver.is_some());
        let user_arity = arity.saturating_sub(self_offset);
        let positional_arity = |given: usize| {
            if given == user_arity {
                Ok(())
            } else {
                Err(EngineError::TypeMismatch {
                    message: format!("callable expects {user_arity} argument(s), got {given}"),
                })
            }
        };
        let args = match args {
            CallableArgs::Positional(args) => {
                positional_arity(args.len())?;
                SentArgs::Host(
                    args.into_iter()
                        .map(|arg| BexCallArg::Provided(Box::new(arg)))
                        .collect(),
                )
            }
            CallableArgs::Runtime(args) => {
                positional_arity(args.len())?;
                SentArgs::Runtime(args)
            }
            CallableArgs::Named {
                required,
                mut optional,
            } => {
                let required_arity = (self_offset..arity)
                    .filter(|idx| !param_has_default.get(*idx).copied().unwrap_or(false))
                    .count();
                if required.len() != required_arity {
                    return Err(EngineError::TypeMismatch {
                        message: format!(
                            "callable expects {required_arity} required argument(s), got {}",
                            required.len()
                        ),
                    });
                }
                let mut required = required.into_values();
                let mut ordered = Vec::with_capacity(user_arity);
                for idx in self_offset..arity {
                    if !param_has_default.get(idx).copied().unwrap_or(false) {
                        ordered.push(BexCallArg::Provided(Box::new(
                            required
                                .next()
                                .expect("required callable arity was validated"),
                        )));
                        continue;
                    }
                    let name = param_names
                        .get(idx)
                        .ok_or_else(|| EngineError::TypeMismatch {
                            message: format!("callable parameter {idx} has no name"),
                        })?;
                    if let Some(value) = optional.shift_remove(name) {
                        ordered.push(BexCallArg::Provided(Box::new(value)));
                    } else {
                        ordered.push(BexCallArg::OmittedDefault);
                    }
                }
                if !optional.is_empty() {
                    let mut extra = optional.keys().cloned().collect::<Vec<_>>();
                    extra.sort();
                    return Err(EngineError::TypeMismatch {
                        message: format!(
                            "callable got unexpected argument(s): {}",
                            extra.join(", ")
                        ),
                    });
                }
                SentArgs::Host(ordered)
            }
        };

        let mut type_args: indexmap::IndexMap<String, bex_vm_types::RuntimeTy> = slot_names
            .iter()
            .cloned()
            .zip(seed_type_args.iter().map(bex_vm_types::RuntimeTy::from))
            .collect();

        let mut landed: Vec<Option<Value>> = Vec::with_capacity(args.len() + self_offset);
        if let Some(receiver) = receiver {
            landed.push(Some(receiver));
        }
        landed.extend(
            self.land_args(&mut thread, args)
                .map_err(|(idx, refusal)| callable_argument_refused(idx, &refusal))?,
        );

        let callee_is_generic = declared
            .iter()
            .chain(std::iter::once(&return_type))
            .chain(throws_type.iter())
            .any(crate::conversion::contains_type_var);
        if callee_is_generic {
            Self::infer_type_args_from_landed(
                &thread,
                &declared,
                &landed,
                &mut type_args,
                "the callable",
            )?;
        }
        let signature = match callee {
            Callee::Host { signature, .. } => *signature,
            Callee::Function(function) => match thread.vm.get_object(function) {
                Object::Function(func) => {
                    CallSignature::of_function(&thread.vm, func, &slot_names, type_args).map_err(
                        |refusal| match refusal {
                            SignatureRefusal::Unbound(name) => EngineError::TypeMismatch {
                                message: format!(
                                    "the callable's type variable `{name}` could not be inferred \
                                     from the arguments; specify it"
                                ),
                            },
                            SignatureRefusal::Internal(error) => error,
                        },
                    )?
                }
                _ => {
                    return Err(EngineError::TypeMismatch {
                        message: "call_callable: value does not wrap a function".to_string(),
                    });
                }
            },
        };

        let vm_args: Vec<Value> = landed
            .into_iter()
            .enumerate()
            .map(|(slot, value)| match value {
                Some(value) => {
                    let ty = signature.params.get(slot).ok_or_else(|| {
                        EngineError::VmInternalError(
                            bex_vm::errors::VmInternalError::TypeSubstitution {
                                message: format!(
                                    "the callable declares {} parameter type(s) but takes an \
                                     argument at position {slot}",
                                    signature.params.len()
                                ),
                            },
                        )
                    })?;
                    Self::check_member(&thread, value, ty).map_err(|refusal| {
                        callable_argument_refused(slot - self_offset, &refusal)
                    })?;
                    Ok(value)
                }
                None => Ok(Value::OMITTED_ARG),
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        self.prepare_entry_point(
            thread,
            entry,
            vm_args,
            signature,
            host_call_id,
            boundary,
            logger,
            copy_objects,
        )?
        .admit()?
        .execute()
        .await
    }

    pub fn bind_invocation_context(
        &self,
        mut context: FunctionCallContext,
    ) -> Result<FunctionCallContext, EngineError> {
        context.bind_timeout(self.engine_id, self.invocation_clock)?;
        Ok(context)
    }

    pub fn invocation_clock_ns(&self) -> Result<u64, EngineError> {
        self.invocation_clock.now_ns()
    }

    pub(crate) fn invocation_deadline_ns(
        &self,
        deadline: invocation::InvocationDeadline,
    ) -> Option<u64> {
        self.invocation_clock.deadline_ns(deadline)
    }

    fn prepare_invocation_state(
        &self,
        thread: &mut ActiveHeapPermit<BexThread>,
        inherited: Option<&InheritedInvocationState>,
        options: Option<bex_vm_types::trace::TraceOptionsData>,
        reservation: Option<Arc<bex_vm_types::trace::ReservedSpanData>>,
        host_environment: u64,
        finalizer_id: u64,
    ) -> Result<(), EngineError> {
        let mut context = self.launch_context.clone();
        if let Some(inherited) = inherited {
            if inherited.engine_id != self.engine_id {
                return Err(EngineError::TypeMismatch {
                    message: "inherited invocation state belongs to a different runtime".into(),
                });
            }
            context = inherited.context.clone();
            thread.host_environment = inherited.host_environment;
            thread.finalizer_id = inherited.finalizer_id;
            thread
                .vm
                .inherit_hook_suppression(inherited.hook_suppression);
        }
        if host_environment != 0 {
            thread.host_environment = host_environment;
        }
        if finalizer_id != 0 {
            thread.finalizer_id = finalizer_id;
        }
        let options = if let Some(reservation) = reservation {
            if reservation.is_forwarded_claim() {
                return Err(EngineError::TypeMismatch {
                    message: "a forwarded reservation claim cannot start an independent invocation"
                        .into(),
                });
            }
            reservation
                .validate(self.trace_scope)
                .map_err(|error| EngineError::TypeMismatch {
                    message: format!("invalid trace reservation: {error:?}"),
                })?;
            let options = reservation.options.clone();
            thread.entry_reservation = Some(reservation);
            Some(options)
        } else {
            options
        };
        if let Some(options) = options {
            thread.vm.set_entry_trace(&options, None);
        }
        thread.vm.set_root_context(context);
        thread.vm.mark_telemetry_running();
        Ok(())
    }

    pub(crate) fn record_invocation_frame(&self, call_id: CallId, thread: &BexThread) {
        if let Some(call) = self
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&call_id)
        {
            call.frame = Some((
                thread.vm.current_context().clone(),
                thread.vm.invocation_ancestry(),
                thread.host_environment,
                thread.vm.hooks_suppressed(),
                thread.finalizer_id,
            ));
        }
    }

    pub fn invocation_state(
        &self,
        call_id: CallId,
    ) -> Result<InheritedInvocationState, EngineError> {
        let calls = self
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let call = calls
            .get(&call_id)
            .filter(|call| !call.pending)
            .ok_or(EngineError::FunctionCallNotFound { call_id })?;
        let frame = call
            .frame
            .as_ref()
            .ok_or(EngineError::FunctionCallNotFound { call_id })?;
        Ok(InheritedInvocationState {
            engine_id: self.engine_id,
            cancellation: call.cancel.clone(),
            context: frame.0.clone(),
            ancestry: frame.1.clone(),
            host_environment: frame.2,
            hook_suppression: frame.3,
            finalizer_id: frame.4,
        })
    }

    fn prepare_cancellation(
        &self,
        thread: &mut ActiveHeapPermit<BexThread>,
        function: Option<HeapPtr>,
        explicit: CancellationToken,
        tokens: &[BexExternalValue],
        inherited: Option<InheritedInvocationState>,
        mut deadline: Option<invocation::InvocationDeadline>,
    ) -> Result<(), EngineError> {
        let mut sources = vec![bex_vm_types::cancellation::CancellationSource::from(
            explicit,
        )];
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(token) = self.initial_cloud_auth_cancel() {
            sources.push(bex_vm_types::cancellation::CancellationSource::from(
                token.clone(),
            ));
        }
        if !tokens.is_empty() {
            let class = thread
                .vm
                .lang_head(bex_vm::lang_items::BAML_SPAWN_CANCEL_TOKEN)
                .ok_or_else(|| EngineError::TypeMismatch {
                    message: format!("the program declares no `{CANCEL_TOKEN_CLASS}`"),
                })?;
            let token_ty = bex_vm_types::RealizedTy::Class(class, Box::new([]));
            for token in tokens {
                let value = self
                    .hydrate_host_value_into(thread, token, &token_ty)
                    .map_err(|refusal| EngineError::TypeMismatch {
                        message: format!(
                            "cancel token must be a generated {CANCEL_TOKEN_CLASS}: {refusal}"
                        ),
                    })?;
                sources.extend(
                    bex_vm::package_baml::cancel_token_members(&thread.vm, value).ok_or_else(
                        || EngineError::TypeMismatch {
                            message: format!(
                                "cancel token must be a generated {CANCEL_TOKEN_CLASS}"
                            ),
                        },
                    )?,
                );
            }
        }
        if let Some(inherited) = inherited {
            if inherited.engine_id != self.engine_id {
                return Err(EngineError::TypeMismatch {
                    message: "inherited invocation state belongs to a different runtime".into(),
                });
            }
            let control = function.is_some_and(|function| {
                ["new", "any", "cancel", "is_cancelled"]
                    .iter()
                    .any(|method| {
                        self.resolved_function_names
                            .get(&format!("baml.spawn.CancelToken.{method}"))
                            .is_some_and(|(ptr, _)| *ptr == function)
                    })
            });
            if !control {
                sources.extend(inherited.cancellation.sources());
                if let Some(parent_deadline) = inherited.cancellation.deadline() {
                    deadline =
                        Some(deadline.map_or(parent_deadline, |own| own.earliest(parent_deadline)));
                }
            }
        }
        thread.cancel = TaskCancel::detached(sources).with_deadline(deadline);
        Ok(())
    }

    pub fn cancel_function_call(&self, call_id: CallId) -> Result<(), EngineError> {
        RootCallWork::reserve_cancelled(self, call_id);
        Ok(())
    }

    pub fn release_prepared_call(&self, call_id: CallId) {
        let mut calls = self
            .active_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if calls.get(&call_id).is_some_and(|call| call.pending) {
            calls.remove(&call_id);
        }
    }

    fn validate_bound_args(
        function: HeapPtr,
        function_name: &str,
        args: &SentArgs,
    ) -> Result<(), EngineError> {
        let params = Self::function_params_of(function)?;
        if args.len() != params.len() {
            return Err(EngineError::TypeMismatch {
                message: format!(
                    "Function `{function_name}` expects {} argument(s), got {}",
                    params.len(),
                    args.len()
                ),
            });
        }

        for (idx, (name, _, has_default)) in params.iter().enumerate() {
            if args.is_omitted(idx) && !has_default {
                return Err(EngineError::TypeMismatch {
                    message: format!(
                        "Argument `{name}` for function `{function_name}` cannot be omitted; only parameters with defaults may use omitted defaults",
                    ),
                });
            }
        }

        Ok(())
    }

    fn lookup_function(
        &self,
        function_name: &str,
    ) -> Result<(HeapPtr, bex_vm_types::FunctionKind), EngineError> {
        sys_types::resolve_name(&self.resolved_function_names, function_name)
            .found()
            .map(|(_k, (ptr, kind))| (*ptr, *kind))
            .ok_or_else(|| EngineError::FunctionNotFound {
                name: function_name.to_string(),
            })
    }

    fn resolve_function_name<'a>(&'a self, name: &str) -> Option<&'a str> {
        sys_types::resolve_name(&self.resolved_function_names, name)
            .found()
            .map(|(k, _)| k)
    }

    fn function_return_type_of(function: HeapPtr) -> Option<bex_vm_types::RuntimeTy> {
        let obj = unsafe { function.get() };
        match obj {
            Object::Function(func) => Some(declared_symbolic(&func.return_type, func)),
            _ => None,
        }
    }

    fn function_throws_type_of(function: HeapPtr) -> Option<bex_vm_types::RuntimeTy> {
        let obj = unsafe { function.get() };
        match obj {
            Object::Function(func) => match &func.throws_type {
                baml_type::TyTemplate::Never => None,
                t => Some(declared_symbolic(t, func)),
            },
            _ => None,
        }
    }

    pub fn function_params(&self, name: &str) -> Result<Vec<(&str, RuntimeTy, bool)>, EngineError> {
        let resolved = self
            .resolve_function_name(name)
            .ok_or(EngineError::FunctionNotFound {
                name: name.to_string(),
            })?;
        let (ptr, _kind) =
            self.resolved_function_names
                .get(resolved)
                .ok_or(EngineError::FunctionNotFound {
                    name: name.to_string(),
                })?;
        Ok(Self::function_params_of(*ptr)?
            .into_iter()
            .map(|(name, ty, has_default)| {
                (
                    name,
                    named_ty(&ty).unwrap_or_else(|_| RuntimeTy::unknown()),
                    has_default,
                )
            })
            .collect())
    }

    fn function_params_of(
        function: HeapPtr,
    ) -> Result<Vec<(&'static str, bex_vm_types::RuntimeTy, bool)>, EngineError> {
        let obj = unsafe { function.get() };
        match obj {
            Object::Function(func) => Ok(func
                .param_names
                .iter()
                .zip(func.param_types.iter())
                .enumerate()
                .map(|(idx, (name, ty))| {
                    (
                        name.as_str(),
                        declared_symbolic(ty, func),
                        func.param_has_default.get(idx).copied().unwrap_or(false),
                    )
                })
                .collect()),
            other => Err(EngineError::TypeMismatch {
                message: format!("Expected Function, got {other:?}"),
            }),
        }
    }

    fn function_generic_params_of(function: HeapPtr) -> Vec<String> {
        match unsafe { function.get() } {
            Object::Function(func) => func
                .display_type_params
                .iter()
                .map(|p| p.split_whitespace().next().unwrap_or(p).to_string())
                .collect(),
            _ => vec![],
        }
    }

    fn method_owner(&self, function: HeapPtr) -> Option<HeapPtr> {
        self.method_owners.get(&function).copied()
    }

    fn enclosing_class_generic_param_count(&self, function: HeapPtr) -> usize {
        self.method_owner(function).map_or(0, |class| {
            match unsafe { class.get() } {
                Object::Class(class) => class.generic_param_count,
                _ => 0,
            }
        })
    }

    pub fn function_exists(&self, name: &str) -> bool {
        self.resolve_function_name(name).is_some()
    }

    pub fn set_argv(&mut self, argv: Vec<String>) {
        self.argv = Arc::from(argv);
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn find_user_function(&self, name: &str) -> Option<UserFunctionInfo> {
        let (qualified, _) =
            sys_types::resolve_name(&self.resolved_function_names, name).found()?;
        let qualified = qualified.to_string();
        self.user_functions()
            .into_iter()
            .find(|f| f.qualified_name == qualified)
    }

    pub fn user_functions(&self) -> Vec<UserFunctionInfo> {
        self.resolved_function_names
            .iter()
            .filter_map(|(name, (ptr, kind))| {
                if !matches!(kind, bex_vm_types::FunctionKind::Bytecode) {
                    return None;
                }
                let obj = unsafe { ptr.get() };
                match obj {
                    Object::Function(func) if func.origin.is_user_callable() => Some(
                        UserFunctionInfo::from_function(name, func, &mut |ty| {
                            Ok::<_, std::convert::Infallible>(
                                named_ty(ty).unwrap_or_else(|_| RuntimeTy::unknown()),
                            )
                        })
                        .unwrap_or_else(|never| match never {}),
                    ),
                    _ => None,
                }
            })
            .collect()
    }

    async fn gc_safepoint(
        self: &Arc<Self>,
        mut permit: ActiveHeapPermit<BexThread>,
    ) -> ActiveHeapPermit<BexThread> {
        let i_am_checking = self
            .checking_gc
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok();
        if i_am_checking {
            let checking = GcCheckGuard(&self.checking_gc);
            if self.heap.should_gc() {
                let finalizer_id = permit.finalizer_id;
                let inactive = permit.release();
                self.collect_garbage_with_reason("automatic", finalizer_id)
                    .await;
                permit = inactive.acquire().await;
            }
            drop(checking);
            permit.renew().await
        } else {
            permit.renew().await
        }
    }

    async fn maybe_collect_garbage(self: &Arc<Self>, finalizer_id: u64) {
        let i_am_checking = self
            .checking_gc
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok();
        if i_am_checking {
            let _checking = GcCheckGuard(&self.checking_gc);
            if self.heap.should_gc() {
                self.collect_garbage_with_reason("automatic", finalizer_id)
                    .await;
            }
        }
    }

    async fn drain_finalizers(self: &Arc<Self>, target_id: u64, finalizer_id: u64, wait: bool) {
        loop {
            let notified = self.finalizer_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let items = {
                let mut state = self
                    .finalizers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let later = state.pending.split_off(&(target_id + 1));
                let items = std::mem::replace(&mut state.pending, later);
                if items.is_empty()
                    && !(wait
                        && state
                            .in_flight
                            .iter()
                            .any(|&id| id > finalizer_id && id <= target_id))
                {
                    return;
                }
                state.in_flight.extend(items.keys());
                items
            };
            let Some((&last_id, _)) = items.last_key_value() else {
                notified.await;
                continue;
            };

            let mut claimed = ClaimedFinalizers {
                engine: self,
                items,
            };
            while let Some((id, RootedPendingFinalizer { instance, cleanup })) =
                claimed.items.pop_first()
            {
                let _guard = InFlightFinalizerGuard { engine: self, id };
                let mut ctx = FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
                ctx.finalizer_id = last_id.max(finalizer_id);
                let call = Box::pin(self.call_callable_for_runtime(
                    cleanup,
                    vec![sys_types::OpValue::External(BexExternalValue::Handle(
                        instance,
                    ))],
                    ctx,
                ));
                if let Err(e) = call.await {
                    tracing::warn!("BEP-042 cleanup finalizer failed: {e}");
                }
            }
        }
    }

    async fn settle_child_cancelled(
        &self,
        thread: &mut ActiveHeapPermit<BexThread>,
        future_id: FutureId,
    ) -> Result<(), EngineError> {
        let child_cancel = thread.vm_thread_cancel().clone();
        let mut guard = self.futures.acquire(thread.proof()).await;
        guard.cancel_future(future_id)?;
        drop(guard);
        child_cancel.cancel();
        Ok(())
    }

    async fn settle_child_errored(
        &self,
        thread: &mut ActiveHeapPermit<BexThread>,
        future_id: FutureId,
        value: Value,
        trace: Vec<bex_vm::StackFrame>,
    ) -> Result<(), EngineError> {
        let child_cancel = thread.vm_thread_cancel().clone();
        let cancelled = child_cancel.is_cancelled();
        thread.vm.link_escaped_error_to_future(future_id);
        let mut guard = self.futures.acquire(thread.proof()).await;
        if cancelled {
            guard.mark_cancelled(future_id)?;
        }
        guard.err_future(future_id, value, trace)?;
        drop(guard);
        child_cancel.cancel();
        Ok(())
    }

    fn capture_baml_log_event(
        &self,
        thread: &ActiveHeapPermit<BexThread>,
        capture: Option<&LogCaptureContext>,
        level: bex_vm::telemetry::LogLevel,
        event_name: Option<&str>,
        data: Value,
        source_location: Option<VmEventSourceLocation>,
    ) {
        let Some(capture) = capture else {
            return;
        };
        let call = bex_events::run::ThreadRef {
            process_euid: self.process_euid,
            engine_id: self.engine_id,
            thread_id: BexThreadId(thread.vm.thread_id.get()),
        };
        capture
            .logger
            .capture_with(capture.boundary_id, call, |trace_heap| {
                let metadata = TraceLogMetadata {
                    level,
                    event_name: event_name.map(str::to_owned),
                    source: Self::source_location_from_event(source_location),
                    timestamp_ms: epoch_ms(),
                    message_preview: Self::log_message_preview(data),
                };
                let snapshot =
                    trace_heap.copy_value_from_bex_heap(&self.heap, thread.proof(), data);
                (metadata, snapshot)
            });
    }

    fn source_location_from_event(
        source_location: Option<VmEventSourceLocation>,
    ) -> Option<bex_events::run::SourceLocation> {
        let VmEventSourceLocation {
            file_id,
            line,
            column,
            start_offset,
            end_offset,
        } = source_location?;
        Some(bex_events::run::SourceLocation {
            file_path: None,
            file_id: Some(u64::from(file_id)),
            line,
            column,
            end_line: None,
            end_column: None,
            start_offset: Some(start_offset),
            end_offset: Some(end_offset),
        })
    }

    fn log_message_preview(value: Value) -> Option<String> {
        let preview = match value.kind() {
            ValueKind::Null => "null".to_string(),
            ValueKind::Bool(value) => value.to_string(),
            ValueKind::Int(value) => value.to_string(),
            ValueKind::Float(value) => value.to_string(),
            ValueKind::OmittedArg => "<omitted argument>".to_string(),
            ValueKind::Object(ptr) => match unsafe { ptr.get() } {
                Object::String(value) => value.to_string(),
                Object::Bigint(value) => value.to_string(),
                Object::Float(value) => value.to_string(),
                Object::Int(value) => value.to_string(),
                _ => return None,
            },
        };
        Some(truncate_preview(preview, 160))
    }

    async fn route_unhandled_vm_throw(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        _call_id: CallId,
        value: Value,
        trace: Vec<bex_vm::StackFrame>,
        throws_type: Option<&crate::hydrate::HeldTy>,
    ) -> Result<ThreadOutcome, EngineError> {
        if let Some(future_id) = thread.vm_thread_settles_future() {
            let is_cancel_panic =
                thread.vm_thread_cancel().is_cancelled() && thread.vm.is_cancelled_panic(value);
            if is_cancel_panic {
                self.settle_child_cancelled(thread, future_id).await?;
                let _ = trace;
                return Ok(ThreadOutcome::SettledChild(
                    bex_vm::telemetry::InvocationOutcome::Cancelled,
                ));
            }
            let outcome = thread.vm.telemetry_outcome_for_exception(value);
            self.settle_child_errored(thread, future_id, value, trace)
                .await?;
            return Ok(ThreadOutcome::SettledChild(outcome));
        }
        thread.escaped_outcome = Some(thread.vm.telemetry_outcome_for_exception(value));
        let value_is_panic = thread.vm.is_panic(value);
        let external = match throws_type {
            Some(held) if !value_is_panic => {
                let ty = self.release_ty(thread.proof(), held.clone())?;
                self.convert_vm_value_to_external_with_type(value, &ty, &thread.vm, thread.proof())?
            }
            _ => self.convert_vm_value_to_external_with_type(
                value,
                &bex_vm_types::RealizedTy::Unknown,
                &thread.vm,
                thread.proof(),
            )?,
        };
        if let Some(code) = extract_exit_code(&external) {
            return Err(EngineError::Exit { code });
        }
        Err(EngineError::UnhandledThrow {
            value: Box::new(external),
            trace,
            is_panic: value_is_panic,
        })
    }

    fn land_host_outcome(
        &self,
        thread: &mut ActiveHeapPermit<BexThread>,
        outcome: bex_external_types::HostOutcome,
        declared_throws: &bex_vm_types::RealizedTy,
    ) -> Value {
        let violation = |thread: &mut ActiveHeapPermit<BexThread>,
                         reason: String,
                         class_name: Option<String>,
                         language: Option<String>| {
            let panic = bex_vm::errors::VmPanic::HostContractViolation {
                message: format!(
                    "host callable threw a value that is not in its declared throws contract \
                     (`{}`): {reason}",
                    bex_external_types::Bounded::ty(declared_throws.to_string())
                ),
                class_name,
                language,
            };
            thread.vm.panic_to_exception_value(panic)
        };
        match outcome {
            bex_external_types::HostOutcome::Thrown(thrown) => {
                let landed = match self.hydrate_host_value(thread, &thrown) {
                    Ok(landed) => landed,
                    Err(refusal) => return violation(thread, refusal.to_string(), None, None),
                };
                if thread.vm.is_panic(landed) {
                    return landed;
                }
                match Self::check_member(thread, landed, declared_throws) {
                    Ok(()) => landed,
                    Err(refusal) => violation(thread, refusal.to_string(), None, None),
                }
            }
            bex_external_types::HostOutcome::Raised(exception) => {
                let bex_external_types::HostException {
                    message,
                    class_name,
                    language,
                    traceback,
                    handle,
                } = *exception;
                let landed =
                    thread
                        .vm
                        .error_to_exception_value(bex_vm::errors::VmBamlError::HostCallable {
                            class_name: class_name.clone(),
                            message,
                            traceback,
                            language: Some(language.clone()),
                            handle,
                        });
                match Self::check_member(thread, landed, declared_throws) {
                    Ok(()) => landed,
                    Err(refusal) => violation(
                        thread,
                        refusal.to_string(),
                        Some(class_name),
                        Some(language),
                    ),
                }
            }
        }
    }

    async fn inject_sysop_throw(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        call_id: CallId,
        op_err: OpError,
        throws_type: Option<&crate::hydrate::HeldTy>,
        declared_throws: &bex_vm_types::RealizedTy,
    ) -> Result<Option<ThreadOutcome>, EngineError> {
        let operation = op_err.fn_name;
        let undeclared = |refusal: String| {
            EngineError::VmInternalError(bex_vm::errors::VmInternalError::UndeclaredThrow {
                operation: operation.to_string(),
                declared: declared_throws.to_string(),
                detail: refusal,
            })
        };
        let (vm_value, throw_kind) = match op_err.payload {
            sys_types::OpErrorPayload::Host(outcome) => (
                self.land_host_outcome(thread, outcome, declared_throws),
                bex_vm::errors::ThrowKind::Fresh,
            ),
            sys_types::OpErrorPayload::Engine(thrown) => {
                let landed = self
                    .land_op_result(thread, &thrown)
                    .map_err(|refusal| undeclared(refusal.to_string()))?;
                Self::check_member(thread, landed, declared_throws)
                    .map_err(|refusal| undeclared(refusal.to_string()))?;
                (landed, bex_vm::errors::ThrowKind::Fresh)
            }
            sys_types::OpErrorPayload::Vm(kind) => {
                let held_to_contract = matches!(kind, bex_vm::errors::VmRustFnError::BamlError(_))
                    .then(|| kind.to_string());
                let (landed, throw_kind) = op_error_to_throw_value(&mut thread.vm, kind)
                    .map_err(EngineError::VmInternalError)?;
                if let Some(described) = held_to_contract {
                    Self::check_member(thread, landed, declared_throws)
                        .map_err(|refusal| undeclared(format!("{refusal} ({described})")))?;
                }
                (landed, throw_kind)
            }
        };
        self.inject_thrown_value(thread, call_id, vm_value, throw_kind, throws_type)
            .await
    }

    async fn inject_thrown_value(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        call_id: CallId,
        vm_value: Value,
        throw_kind: bex_vm::errors::ThrowKind,
        throws_type: Option<&crate::hydrate::HeldTy>,
    ) -> Result<Option<ThreadOutcome>, EngineError> {
        Self::close_network_on_throw(thread, vm_value);
        let thrown = bex_vm::errors::VmThrown {
            value: vm_value,
            throw_kind,
            context: None,
        };
        self.unwind_injected_thrown(thread, call_id, thrown, throws_type)
            .await
    }

    async fn park<T>(
        self: &Arc<Self>,
        active: &mut Option<ActiveHeapPermit<BexThread>>,
        cancel: &TaskCancel,
        reason: task_report::Parked,
        wait: impl std::future::Future<Output = T>,
    ) -> (Park<T>, Option<bex_vm::telemetry::ClockDuration>) {
        use bex_vm::telemetry::{ClockDuration, ClockInstant};

        fn waited(
            wait: Option<&(usize, ClockInstant, Arc<btel_clock::ClockEpoch>)>,
        ) -> ClockDuration {
            wait.map_or(ClockDuration::ZERO, |(_, start, clock)| {
                start.elapsed_until(clock.read())
            })
        }

        let mut thread = active.take().expect("active execution permit");
        thread.parked = Some(reason);
        let fired_at_park = cancel.is_cancelled();
        let shielded_at_park = fired_at_park && thread.vm_thread_is_shielded();
        let telemetry_wait = thread.vm.take_telemetry_wait().map(|(frame, start)| {
            (
                frame,
                start,
                Arc::clone(
                    thread
                        .vm
                        .telemetry_clock()
                        .expect("observed wait has clock"),
                ),
            )
        });
        let finalizer_id = thread.finalizer_id;
        let inactive = thread.release();
        self.maybe_collect_garbage(finalizer_id).await;
        let mut wait = std::pin::pin!(wait);
        let done = tokio::select! {
            biased;
            () = cancel.cancelled(), if !shielded_at_park => None,
            value = &mut wait => Some(value),
        };
        let (thread, parked, elapsed) = match done {
            Some(value) => {
                let elapsed = waited(telemetry_wait.as_ref());
                (inactive.acquire().await, Park::Done(value), elapsed)
            }
            None => {
                let elapsed = waited(telemetry_wait.as_ref());
                let thread = inactive.acquire().await;
                if fired_at_park || !thread.vm_thread_is_shielded() {
                    (thread, Park::Cancelled, elapsed)
                } else {
                    let inactive = thread.release();
                    let value = wait.await;
                    let elapsed = waited(telemetry_wait.as_ref());
                    (inactive.acquire().await, Park::Done(value), elapsed)
                }
            }
        };
        let thread = active.insert(thread);
        thread.parked = None;
        let observed = telemetry_wait.is_some().then_some(elapsed);
        thread
            .vm
            .record_telemetry_wait(telemetry_wait.map(|(frame, _, _)| frame), elapsed);
        (parked, observed)
    }

    async fn inject_cancellation(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        call_id: CallId,
        site: CancelSite,
        throws_type: Option<&crate::hydrate::HeldTy>,
    ) -> Result<Option<ThreadOutcome>, EngineError> {
        debug_assert!(
            !thread.vm_thread_is_shielded(),
            "a shielded thread never observes the token"
        );
        match site {
            CancelSite::SysOp => {
                let (value, throw_kind) =
                    op_error_to_throw_value(&mut thread.vm, sys_types::VmPanic::Cancelled.into())
                        .map_err(EngineError::VmInternalError)?;
                self.inject_thrown_value(thread, call_id, value, throw_kind, throws_type)
                    .await
            }
            CancelSite::Await => {
                let (value, throw_kind) = op_error_to_throw_value(
                    &mut thread.vm,
                    bex_vm::errors::VmRustFnError::Panic(sys_types::VmPanic::Cancelled),
                )
                .map_err(EngineError::VmInternalError)?;
                let thrown = bex_vm::errors::VmThrown {
                    value,
                    throw_kind,
                    context: None,
                };
                self.unwind_injected_thrown(thread, call_id, thrown, throws_type)
                    .await
            }
        }
    }

    async fn unwind_injected_thrown(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        call_id: CallId,
        thrown: bex_vm::errors::VmThrown,
        throws_type: Option<&crate::hydrate::HeldTy>,
    ) -> Result<Option<ThreadOutcome>, EngineError> {
        let unwind_result = thread.vm.try_handle_external_thrown(thrown);

        match unwind_result {
            Ok(()) => Ok(None),
            Err(bex_vm::errors::VmError::ThrownUnhandled { value, trace }) => Ok(Some(
                self.route_unhandled_vm_throw(thread, call_id, value, trace, throws_type)
                    .await?,
            )),
            Err(bex_vm::errors::VmError::Thrown(thrown)) => Ok(Some(
                self.route_unhandled_vm_throw(
                    thread,
                    call_id,
                    thrown.value,
                    Vec::new(),
                    throws_type,
                )
                .await?,
            )),
            Err(bex_vm::errors::VmError::InternalError(err)) => {
                Err(EngineError::VmInternalError(err))
            }
            Err(bex_vm::errors::VmError::TracedInternalError { source, trace }) => {
                Err(EngineError::TracedVmInternalError { source, trace })
            }
        }
    }

    async fn spawn_edge(
        self: &Arc<Self>,
        thread: &mut ActiveHeapPermit<BexThread>,
        request: SpawnRequest,
        telemetry: Option<bex_vm::telemetry::ThreadSpawnContext>,
        call_id: CallId,
        cancel: &TaskCancel,
        log_capture: Option<&LogCaptureContext>,
    ) -> Result<(), EngineError> {
        let SpawnRequest {
            body: spawned,
            context,
            name: spawn_name,
            returns,
            throws,
            root,
            linked,
        } = request;
        #[cfg(not(target_arch = "wasm32"))]
        let linked = {
            let mut linked = linked;
            if let Some(token) = self.initial_cloud_auth_cancel() {
                linked.push(bex_vm_types::cancellation::CancellationSource::from(
                    token.clone(),
                ));
            }
            linked
        };
        let child_cancel = if root || thread.vm_thread_is_shielded() {
            TaskCancel::detached(linked)
        } else {
            cancel.child(linked)
        };
        let child_thread_id = self.next_bex_thread_id();
        let spawn_origin: std::sync::Arc<str> = spawn_name
            .clone()
            .or_else(|| thread.vm.current_function_name())
            .unwrap_or_else(|| "<unknown spawn site>".to_string())
            .into();
        let future_ptr = {
            let mut guard = self.futures.acquire(thread.proof()).await;
            let (future_id, future_ptr) =
                guard.new_future(returns, throws, child_cancel.own().clone(), spawn_origin);
            drop(guard);
            Arc::clone(self)
                .spawn_thread(
                    child_cancel,
                    spawned,
                    spawn_name,
                    call_id,
                    future_id,
                    child_thread_id,
                    telemetry,
                    context,
                    thread.vm.hooks_suppressed(),
                    thread.host_environment,
                    thread.finalizer_id,
                    log_capture.cloned(),
                )
                .await?;
            future_ptr
        };
        thread.vm.stack.push(Value::object(future_ptr));
        Ok(())
    }

    fn spawn_request(
        thread: &ActiveHeapPermit<BexThread>,
        plan: HeapPtr,
        context: btel_types::context::Context,
    ) -> Result<SpawnRequest, EngineError> {
        let launch = bex_vm::package_baml::spawn_launch(&thread.vm, Value::object(plan))
            .map_err(EngineError::VmInternalError)?;
        Ok(SpawnRequest {
            body: SpawnedBody {
                entry: launch.body,
                gate: if launch.limits.is_empty() {
                    EntryGate::Open
                } else {
                    EntryGate::Limits(launch.limits)
                },
            },
            context,
            name: launch.name,
            returns: launch.returns,
            throws: launch.throws,
            root: launch.root,
            linked: launch.cancel,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "spawn edge carries the full context"
    )]
    fn spawn_thread(
        self: Arc<Self>,
        child_cancel: TaskCancel,
        body: SpawnedBody,
        name: Option<String>,
        call_id: CallId,
        future_id: FutureId,
        thread_id: NonZeroU64,
        telemetry: Option<bex_vm::telemetry::ThreadSpawnContext>,
        context: btel_types::context::Context,
        hook_suppression: bool,
        host_environment: u64,
        finalizer_id: u64,
        log_capture: Option<LogCaptureContext>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(), EngineError>> + Send + 'static>,
    > {
        Box::pin(self.spawn_thread_inner(
            child_cancel,
            body,
            name,
            call_id,
            future_id,
            thread_id,
            telemetry,
            context,
            hook_suppression,
            host_environment,
            finalizer_id,
            log_capture,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_thread_inner(
        self: Arc<Self>,
        child_cancel: TaskCancel,
        body: SpawnedBody,
        name: Option<String>,
        call_id: CallId,
        future_id: FutureId,
        thread_id: NonZeroU64,
        telemetry: Option<bex_vm::telemetry::ThreadSpawnContext>,
        context: btel_types::context::Context,
        hook_suppression: bool,
        host_environment: u64,
        finalizer_id: u64,
        log_capture: Option<LogCaptureContext>,
    ) -> Result<(), EngineError> {
        let work_guard = self.bex_work.register_work();
        let SpawnedBody { entry, gate } = body;

        let entry_ticket = gate.register();

        let mut child_vm = BexVm::new(
            Arc::clone(&self.heap),
            VmGlobals::Shared(self.globals.clone()),
            #[cfg(not(target_arch = "wasm32"))]
            Arc::clone(&self.park_requested.raised),
            Arc::clone(&self.argv),
            Arc::clone(&self.packages),
            Arc::clone(&self.dynamic_dispatch),
            Arc::clone(&self.error_class_ptrs),
            Arc::clone(&self.panic_class_ptrs),
            Arc::clone(&self.stdlib_heads),
            Arc::clone(&self.monitors),
            thread_id,
            EngineTelemetry::new_child(self.telemetry.as_ref(), telemetry.as_ref()),
            self.trace_scope,
        );
        if let Some(name) = &name {
            child_vm.set_telemetry_thread_name(name);
        }

        child_vm.inherit_hook_suppression(hook_suppression);
        child_vm.set_root_context(context);
        child_vm.set_entry_point(entry, &[]);

        let mut child_thread =
            BexThread::new_child(child_vm, child_cancel.clone(), name, future_id);
        child_thread.host_environment = host_environment;
        child_thread.finalizer_id = finalizer_id;
        let inactive = self.heap_permit_manager.new_permit(child_thread).await;

        let engine = self;
        let return_type = engine.hold_ty(bex_vm_types::RealizedTy::Null);
        let task = async move {
            let admitted = tokio::select! { biased; () = child_cancel.cancelled() => None, admission = entry_ticket.acquire(&[]) => admission };
            let mut permit = inactive.acquire().await;
            let Some(_entry_permit) = admitted.filter(|_| !child_cancel.is_cancelled()) else {
                let settled = engine.settle_child_cancelled(&mut permit, future_id).await;
                engine.finish_thread_telemetry(
                    &mut permit,
                    if settled.is_ok() {
                        bex_vm::telemetry::InvocationOutcome::Cancelled
                    } else {
                        bex_vm::telemetry::InvocationOutcome::Errored
                    },
                );
                if let Err(err) = settled {
                    tracing::error!(
                        ?err,
                        ?future_id,
                        "failed to settle a spawn cancelled before it started"
                    );
                }
                return;
            };
            permit.parked = None;
            permit.vm.mark_telemetry_running();

            match engine
                .run_thread_event_loop(return_type, None, permit, call_id, log_capture, true)
                .await
            {
                Ok(ThreadOutcome::SettledChild(_)) => {}
                Ok(ThreadOutcome::RootValue(_)) => {
                    tracing::error!(
                        ?future_id,
                        "spawn thread returned a root value instead of settling its future"
                    );
                }
                Err(err) => {
                    tracing::error!(
                        ?err,
                        ?future_id,
                        "spawn thread terminated with engine error"
                    );
                    let admin = engine.heap_permit_manager.new_permit(()).await;
                    let active = admin.acquire().await;
                    engine
                        .futures
                        .acquire(active.proof())
                        .await
                        .settle_spawn_engine_error(future_id, err);
                    child_cancel.cancel();
                }
            }
        };
        SpawnedWork::new(work_guard, task).spawn();

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_thread_event_loop(
        self: &Arc<Self>,
        return_type: crate::hydrate::HeldTy,
        throws_type: Option<crate::hydrate::HeldTy>,
        thread: ActiveHeapPermit<BexThread>,
        call_id: CallId,
        log_capture: Option<LogCaptureContext>,
        copy_objects: bool,
    ) -> Result<ThreadOutcome, EngineError> {
        let execution = self.run_thread_event_loop_inner(
            return_type,
            throws_type,
            thread,
            call_id,
            log_capture,
            copy_objects,
        );
        #[cfg(not(target_arch = "wasm32"))]
        return match &self.telemetry {
            Some(telemetry) => telemetry.runtime.scope(execution).await,
            None => execution.await,
        };
        #[cfg(target_arch = "wasm32")]
        execution.await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_thread_event_loop_inner(
        self: &Arc<Self>,
        return_type: crate::hydrate::HeldTy,
        throws_type: Option<crate::hydrate::HeldTy>,
        thread: ActiveHeapPermit<BexThread>,
        call_id: CallId,

        log_capture: Option<LogCaptureContext>,
        copy_objects: bool,
    ) -> Result<ThreadOutcome, EngineError> {
        use bex_vm::telemetry::InvocationOutcome;

        let cancel = thread.vm_thread_cancel().clone();
        let cancel = &cancel;

        let mut active = Some(thread);
        let result = async {
            let mut thread = active.as_mut().expect("active execution permit");

            loop {
                if let Some(telemetry) = &self.telemetry {
                    telemetry.validate(&thread.vm, false);
                }
                let vm_exec_result = thread.vm.exec();
                if let Some(telemetry) = &self.telemetry {
                    telemetry.validate(&thread.vm, false);
                }

                let exec_result = match vm_exec_result {
                    Ok(state) => state,
                    Err(bex_vm::errors::VmError::ThrownUnhandled { value, trace }) => {
                        return self
                            .route_unhandled_vm_throw(
                                thread,
                                call_id,
                                value,
                                trace,
                                throws_type.as_ref(),
                            )
                            .await;
                    }
                    Err(bex_vm::errors::VmError::Thrown(thrown)) => {
                        return self
                            .route_unhandled_vm_throw(
                                thread,
                                call_id,
                                thrown.value,
                                Vec::new(),
                                throws_type.as_ref(),
                            )
                            .await;
                    }
                    Err(bex_vm::errors::VmError::InternalError(err)) => {
                        if let Some(future_id) = thread.vm_thread_settles_future() {
                            let mut guard = self.futures.acquire(thread.proof()).await;
                            guard.internal_error_future(
                                future_id,
                                EngineError::VmInternalError(err),
                            )?;
                            drop(guard);
                            thread.vm_thread_cancel().cancel();
                            return Ok(ThreadOutcome::SettledChild(InvocationOutcome::Errored));
                        }
                        return Err(EngineError::VmInternalError(err));
                    }
                    Err(bex_vm::errors::VmError::TracedInternalError { source, trace }) => {
                        if let Some(future_id) = thread.vm_thread_settles_future() {
                            let mut guard = self.futures.acquire(thread.proof()).await;
                            guard.internal_error_future(
                                future_id,
                                EngineError::TracedVmInternalError { source, trace },
                            )?;
                            drop(guard);
                            thread.vm_thread_cancel().cancel();
                            return Ok(ThreadOutcome::SettledChild(InvocationOutcome::Errored));
                        }
                        return Err(EngineError::TracedVmInternalError { source, trace });
                    }
                };
                match exec_result {
                    VmExecState::Complete(value) => {
                        if let Some(future_id) = thread.vm_thread_settles_future() {
                            let mut guard = self.futures.acquire(thread.proof()).await;
                            guard.fulfill_future(future_id, value)?;
                            return Ok(ThreadOutcome::SettledChild(InvocationOutcome::Ok));
                        }
                        let return_value = match value.as_object_ptr() {
                            Some(ptr)
                                if !copy_objects
                                    && !matches!(
                                        unsafe { ptr.get() },
                                        Object::Float(_) | Object::Int(_)
                                    ) =>
                            {
                                BexExternalValue::Handle(self.heap.create_handle(ptr))
                            }
                            _ => {
                                let declared =
                                    self.release_ty(thread.proof(), return_type.clone())?;
                                self.convert_vm_value_to_external_with_type(
                                    value,
                                    &declared,
                                    &thread.vm,
                                    thread.proof(),
                                )?
                            }
                        };
                        return Ok(ThreadOutcome::RootValue(return_value));
                    }

                    VmExecState::SysOp {
                        operation,
                        args,
                        return_type,
                        throws_type: op_throws_type,
                    } => {

                        if cancel.is_cancelled() && !thread.vm_thread_is_shielded() {
                            if let Some(outcome) = self
                                .inject_cancellation(
                                    thread,
                                    call_id,
                                    CancelSite::SysOp,
                                    throws_type.as_ref(),
                                )
                                .await?
                            {
                                return Ok(outcome);
                            }
                            continue;
                        }
                        let op_cancel = thread.sysop_cancel.clone();

                        let runtime_type_overlay =
                            self.runtime_type_overlay(&thread.vm, operation, &args);
                        let runtime_compile_request = match operation {
                            SysOp::ReflectPackageCompile => {
                                Some(Ok(Self::runtime_compile_request(&thread.vm, &args)?))
                            }
                            _ => None,
                        };
                        let runtime_schema_overlay = self.runtime_schema_overlay(&thread.vm, &args);

                        let bex_args: Vec<BexExternalValue> = if operation
                            == SysOp::BamlHostCallHostValue
                        {
                            let (callee, params) = host_callee(args.first().copied())
                                .map_err(EngineError::VmInternalError)?;
                            if args.len() != 4 {
                                return Err(EngineError::VmInternalError(
                                    bex_vm::errors::VmInternalError::BridgeFailure {
                                        message: format!(
                                            "_call_host_value: got {} sysop arguments, expected 4",
                                            args.len()
                                        ),
                                    },
                                ));
                            }
                            vec![
                                BexExternalValue::HostValue(callee),
                                self.convert_host_call_args_pack(
                                    args[1],
                                    &params,
                                    &thread.vm,
                                    thread.proof(),
                                )?,
                                self.vm_arg_to_bex_value(args[2]),
                                self.vm_arg_to_bex_value(args[3]),
                            ]
                        } else {
                            args.iter()
                                .map(|value| self.vm_arg_to_bex_value(*value))
                                .collect()
                        };

                        let declared_ret = self.hold_ty(return_type);
                        let declared_throws = self.hold_ty(op_throws_type);

                        let network = self.network_before(thread, operation, &args);
                        let sys_op_started = thread.vm.telemetry_clock().map(|clock| clock.read());
                        let sys_op_result = if let Some(request) = runtime_compile_request {
                            match request {
                                Ok(request) => self.execute_runtime_compile(request, operation),
                                Err(error) => SysOpResult::Ready(Err(error)),
                            }
                        } else {
                            let mut invocation = InheritedInvocationState {
                                engine_id: self.engine_id,
                                cancellation: thread.vm_thread_cancel().clone(),
                                context: thread.vm.current_context().clone(),
                                ancestry: thread.vm.invocation_ancestry(),
                                host_environment: thread.host_environment,
                                hook_suppression: thread.vm.hooks_suppressed(),
                                finalizer_id: thread.finalizer_id,
                            };
                            let host_options = (operation == SysOp::BamlHostCallHostValue)
                                .then(|| thread.vm.take_host_call_options());
                            #[cfg(not(target_arch = "wasm32"))]
                            let host =
                                if let (Some(call), Some(BexExternalValue::HostValue(value))) =
                                    (&host_options, bex_args.first())
                                {
                                    if let Some(marker) =
                                        value.annotation::<bex_vm_types::trace::HostMarker>()
                                    {
                                        let options =
                                            host_instrumentation::resolve_callback_options(
                                                &marker.options,
                                                call,
                                            );
                                        let inputs = (options.inputs == Some(true)).then(|| {
                                            host_instrumentation::capture_callback_inputs(
                                                &bex_args[1],
                                            )
                                        });
                                        let execution = self.begin_host_with_reservation(
                                            &marker.definition,
                                            Some(&invocation),
                                            &options,
                                            &HostCallSite {
                                                source_file: "<baml>".into(),
                                                line: 0,
                                            },
                                            inputs.as_ref(),
                                            call.reserved_id,
                                        );
                                        match execution {
                                            Ok(execution) => {
                                                invocation = execution.inherited_state();
                                                Some(Arc::new(CallbackHostInvocation::new(
                                                    execution,
                                                )))
                                            }
                                            Err(error) => {
                                                host_instrumentation::callback_entry_failed(&error);
                                                if let Some(patch) = &options.context {
                                                    invocation.context =
                                                        invocation.context.with_patch(patch);
                                                }
                                                invocation.cancellation =
                                                    invocation.cancellation.child([]);
                                                None
                                            }
                                        }
                                    } else {
                                        if let Some(patch) = &call.options.context {
                                            invocation.context =
                                                invocation.context.with_patch(patch);
                                        }
                                        None
                                    }
                                } else {
                                    None
                                };
                            #[cfg(target_arch = "wasm32")]
                            if let Some(patch) = host_options.and_then(|call| call.options.context)
                            {
                                invocation.context = invocation.context.with_patch(&patch);
                            }
                            let cancel_projection = if operation == SysOp::BamlHostCallHostValue {
                                let state = invocation.cancellation.clone();
                                let token = bex_vm::package_baml::alloc_projected_cancel_token(
                                    &mut thread.vm,
                                    state.own().clone(),
                                    vec![bex_vm_types::cancellation::CancellationSource::Observer(
                                        Arc::new(state),
                                    )],
                                );
                                Some(self.convert_vm_value_to_external_with_type(
                                    token,
                                    &bex_vm_types::RealizedTy::Unknown,
                                    &thread.vm,
                                    thread.proof(),
                                )?)
                            } else {
                                None
                            };
                            self.execute_sys_op(
                                operation,
                                &bex_args,
                                &runtime_type_overlay,
                                call_id,
                                &op_cancel,
                                InvocationCapture {
                                    runtime: Arc::clone(self),
                                    state: invocation,
                                    cancel: cancel_projection,
                                    #[cfg(not(target_arch = "wasm32"))]
                                    host,
                                },
                                thread.proof(),
                                runtime_schema_overlay.as_ref(),
                                network
                                    .as_ref()
                                    .and_then(telemetry_network::NetworkOp::context),
                            )
                        };

                        let outcome = match sys_op_result {
                            SysOpResult::Ready(r) => {
                                if let (Some(started), Some(clock)) =
                                    (sys_op_started, thread.vm.telemetry_clock())
                                {
                                    let elapsed = started.elapsed_until(clock.read());
                                    thread.vm.record_sysop_time(elapsed);
                                }
                                r
                            }
                            SysOpResult::Async(fut) => {

                                thread.vm.begin_sys_op_telemetry_wait();
                                let (parked, waited) = self
                                    .park(
                                        &mut active,
                                        cancel,
                                        task_report::Parked::SysOp(operation),
                                        fut,
                                    )
                                    .await;
                                thread = active.as_mut().expect("active execution permit");
                                if let Some(waited) = waited {
                                    thread.vm.record_sysop_time(waited);
                                }
                                match parked {
                                    Park::Cancelled => {
                                        thread.vm_thread_abort_sysop();
                                        self.drain_network_events(&mut thread.vm);
                                        thread.network_close = network
                                            .as_ref()
                                            .and_then(telemetry_network::NetworkOp::span_to_close);
                                        if let Some(outcome) = self
                                            .inject_cancellation(
                                                thread,
                                                call_id,
                                                CancelSite::SysOp,
                                                throws_type.as_ref(),
                                            )
                                            .await?
                                        {
                                            return Ok(outcome);
                                        }
                                        continue;
                                    }
                                    Park::Done(r) => r,
                                }
                            }
                        };
                        self.drain_network_events(&mut thread.vm);
                        if let Some(network) = &network {
                            match &outcome {
                                Ok(external) => {
                                    Self::network_after_ok(&mut thread.vm, network, external);
                                }
                                Err(_) => thread.network_close = network.span_to_close(),
                            }
                        }

                        let declared_ret = self.release_ty(thread.proof(), declared_ret)?;
                        let declared_throws = self.release_ty(thread.proof(), declared_throws)?;
                        match outcome {
                            Ok(external) => {
                                let landed = if operation == SysOp::BamlHostCallHostValue {
                                    let sys_types::OpValue::External(external) = external else {
                                        return Err(EngineError::VmInternalError(
                                            bex_vm::errors::VmInternalError::BridgeFailure {
                                                message: "a host callable completed with a \
                                                          runtime instance"
                                                    .to_string(),
                                            },
                                        ));
                                    };
                                    self.hydrate_host_value_into(thread, &external, &declared_ret)
                                } else {
                                    self.land_op_result_into(thread, external, &declared_ret)
                                };
                                let landed = match landed {
                                    Ok(landed) => Ok(landed),
                                    Err(refusal) if operation == SysOp::BamlHostCallHostValue => {
                                        Err(format!(
                                            "host callable returned a value that does not match \
                                             the declared return type `{}`: {refusal}",
                                            bex_external_types::Bounded::ty(
                                                declared_ret.to_string()
                                            )
                                        ))
                                    }
                                    Err(refusal) => {
                                        return Err(EngineError::VmInternalError(
                                            bex_vm::errors::VmInternalError::BridgeFailure {
                                                message: format!(
                                                    "sys-op `{operation}` returned a value that \
                                                     does not inhabit its declared return type \
                                                     `{declared_ret}`: {refusal}"
                                                ),
                                            },
                                        ));
                                    }
                                };
                                match landed {
                                    Ok(value) => thread.vm.stack.push(value),
                                    Err(message) => {
                                        let op_err = OpError::new(
                                            SysOp::BamlHostCallHostValue,
                                            sys_types::VmPanic::HostContractViolation {
                                                message,
                                                class_name: None,
                                                language: None,
                                            },
                                        );
                                        if let Some(outcome) = self
                                            .inject_sysop_throw(
                                                thread,
                                                call_id,
                                                op_err,
                                                throws_type.as_ref(),
                                                &declared_throws,
                                            )
                                            .await?
                                        {
                                            return Ok(outcome);
                                        }
                                    }
                                }
                            }
                            Err(op_err) => {
                                if let Some(outcome) = self
                                    .inject_sysop_throw(
                                        thread,
                                        call_id,
                                        op_err,
                                        throws_type.as_ref(),
                                        &declared_throws,
                                    )
                                    .await?
                                {
                                    return Ok(outcome);
                                }
                            }
                        }
                    }

                    VmExecState::Spawn {
                        plan,
                        telemetry,
                        context,
                    } => {
                        let request = Self::spawn_request(thread, plan, context)?;
                        self.spawn_edge(
                            thread,
                            request,
                            telemetry,
                            call_id,
                            cancel,
                            log_capture.as_ref(),
                        )
                        .await?;

                        let gc_requested = self.heap.should_gc();
                        #[cfg(not(target_arch = "wasm32"))]
                        let gc_requested =
                            gc_requested || self.park_requested.raised.load(Ordering::Relaxed);
                        if gc_requested {
                            let resumed = self
                                .gc_safepoint(active.take().expect("active execution permit"))
                                .await;
                            thread = active.insert(resumed);
                        }
                    }

                    VmExecState::Await(future_id) => {
                        if cancel.is_cancelled() && !thread.vm_thread_is_shielded() {
                            if let Some(outcome) = self
                                .inject_cancellation(
                                    thread,
                                    call_id,
                                    CancelSite::Await,
                                    throws_type.as_ref(),
                                )
                                .await?
                            {
                                return Ok(outcome);
                            }
                            continue;
                        }
                        let future = {
                            let mut g = self.futures.acquire(thread.proof()).await;
                            let future = g.future_ready(future_id);
                            drop(g);
                            future?
                        };
                        let (parked, _) = self
                            .park(
                                &mut active,
                                cancel,
                                task_report::Parked::Await(future_id),
                                future,
                            )
                            .await;
                        thread = active.as_mut().expect("active execution permit");
                        match parked {
                            Park::Cancelled => {
                                if let Some(outcome) = self
                                    .inject_cancellation(
                                        thread,
                                        call_id,
                                        CancelSite::Await,
                                        throws_type.as_ref(),
                                    )
                                    .await?
                                {
                                    return Ok(outcome);
                                }
                                continue;
                            }
                            Park::Done(r) => r?,
                        }
                    }

                    VmExecState::AwaitAny(future_ids) => {
                        if cancel.is_cancelled() && !thread.vm_thread_is_shielded() {
                            if let Some(outcome) = self
                                .inject_cancellation(
                                    thread,
                                    call_id,
                                    CancelSite::Await,
                                    throws_type.as_ref(),
                                )
                                .await?
                            {
                                return Ok(outcome);
                            }
                            continue;
                        }
                        let waiters = {
                            let mut g = self.futures.acquire(thread.proof()).await;
                            let mut ws = Vec::with_capacity(future_ids.len());
                            for future_id in &future_ids {
                                ws.push(g.future_ready(*future_id));
                            }
                            drop(g);
                            ws.into_iter().collect::<Result<Vec<_>, _>>()?
                        };

                        let first_settled = if waiters.is_empty() {
                            futures::future::Either::Left(std::future::pending::<
                                Result<(), EngineError>,
                            >())
                        } else {
                            futures::future::Either::Right(async move {
                                let (r, _idx, _rest) =
                                    futures::future::select_all(waiters.into_iter().map(Box::pin))
                                        .await;
                                r
                            })
                        };
                        let (parked, _) = self
                            .park(
                                &mut active,
                                cancel,
                                task_report::Parked::AwaitAny(future_ids),
                                first_settled,
                            )
                            .await;
                        thread = active.as_mut().expect("active execution permit");
                        match parked {
                            Park::Cancelled => {
                                if let Some(outcome) = self
                                    .inject_cancellation(
                                        thread,
                                        call_id,
                                        CancelSite::Await,
                                        throws_type.as_ref(),
                                    )
                                    .await?
                                {
                                    return Ok(outcome);
                                }
                                continue;
                            }
                            Park::Done(r) => r?,
                        }
                    }

                    VmExecState::Checkpoint => {
                        if cancel.is_cancelled() && !thread.vm_thread_is_shielded() {
                            if let Some(outcome) = self
                                .inject_cancellation(
                                    thread,
                                    call_id,
                                    CancelSite::Await,
                                    throws_type.as_ref(),
                                )
                                .await?
                            {
                                return Ok(outcome);
                            }
                            continue;
                        }
                        thread.vm.pass_checkpoint();
                    }

                    VmExecState::Log {
                        level,
                        event_name,
                        data,
                        source_location,
                    } => {
                        self.capture_baml_log_event(
                            thread,
                            log_capture.as_ref(),
                            level,
                            event_name.as_deref(),
                            data,
                            source_location,
                        );
                        thread.vm.stack.push(Value::NULL);
                    }
                    VmExecState::Event { .. } => {
                        thread.vm.stack.push(Value::NULL);
                    }

                    VmExecState::EarlyYield => {
                        let resumed = self
                            .gc_safepoint(active.take().expect("active execution permit"))
                            .await;
                        thread = active.insert(resumed);
                    }
                }
            }
        }
        .await;

        let outcome = match &result {
            Ok(ThreadOutcome::RootValue(_)) => InvocationOutcome::Ok,
            Ok(ThreadOutcome::SettledChild(outcome)) => *outcome,
            Err(error) if cancel.is_cancelled() && is_cancelled_engine_error(error) => {
                InvocationOutcome::Cancelled
            }
            Err(_) => active
                .as_mut()
                .and_then(|thread| thread.escaped_outcome.take())
                .unwrap_or(InvocationOutcome::Errored),
        };
        if outcome == InvocationOutcome::Panicked
            && active
                .as_ref()
                .is_some_and(|thread| thread.settles_future.is_none())
        {
            self.root_panicked
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.finish_thread_telemetry(active.as_mut().expect("restored execution permit"), outcome);
        result
    }

    fn finish_thread_telemetry(
        &self,
        thread: &mut BexThread,
        outcome: bex_vm::telemetry::InvocationOutcome,
    ) {
        if let Some(telemetry) = &self.telemetry {
            telemetry.validate(&thread.vm, thread.vm.is_telemetry_root());
        }
        thread.vm.finish_telemetry(outcome);
        #[cfg(test)]
        self.completed_threads
            .lock()
            .unwrap()
            .push((thread.vm.thread_id, outcome));
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_sys_op(
        self: &Arc<Self>,
        op: SysOp,
        args: &[BexExternalValue],
        runtime_type_overlay: &RuntimeTypeOverlay,
        call_id: CallId,
        cancel: &CancellationToken,
        invocation: InvocationCapture,
        permit: bex_heap::PermitProof<'_>,
        runtime_schema: Option<&RuntimeSchemaOverlay>,
        network: Option<sys_types::network::NetworkContext>,
    ) -> SysOpResult {
        if matches!(op, SysOp::BamlFutureTaskStack | SysOp::BamlFutureTaskReport) {
            return self.answer_task_query(op, args);
        }
        if op == SysOp::BamlSysCollectGarbage {
            let engine = self.clone();
            let finalizer_id = invocation.state.finalizer_id;
            return SysOpResult::Async(Box::pin(async move {
                engine
                    .collect_garbage_with_reason(EXPLICIT_COLLECTION, finalizer_id)
                    .await;
                Ok(BexExternalValue::Null.into())
            }));
        }
        let args = args.iter().map(std::convert::Into::into).collect();
        let fn_ptr = self.sys_ops.get(op);
        let spawner = Arc::new(InvocationSpawner {
            capture: invocation,
        });
        let mut ctx = self.sys_op_ctx.to_op_context(cancel.clone(), spawner);
        ctx.network = network;
        if let Some(runtime_schema) = runtime_schema {
            let mut classes = ctx.class_definitions.as_ref().clone();
            classes.extend(runtime_schema.classes.clone());
            ctx.class_definitions = Arc::new(classes);
            let mut enums = ctx.enum_definitions.as_ref().clone();
            enums.extend(runtime_schema.enums.clone());
            ctx.enum_definitions = Arc::new(enums);
        }
        if !runtime_type_overlay.class_definitions.is_empty() {
            let mut classes = ctx.class_definitions.as_ref().clone();
            classes.extend(runtime_type_overlay.class_definitions.clone());
            ctx.class_definitions = Arc::new(classes);
        }
        if !runtime_type_overlay.enum_definitions.is_empty() {
            let mut enums = ctx.enum_definitions.as_ref().clone();
            enums.extend(runtime_type_overlay.enum_definitions.clone());
            ctx.enum_definitions = Arc::new(enums);
        }
        if !runtime_type_overlay.llm_shapes.is_empty() {
            ctx.llm_shapes = Arc::new(runtime_type_overlay.llm_shapes.clone());
        }
        ctx.runtime_io =
            sys_ops::build_runtime_io(&self.sys_ops, &self.heap, &self.heap_permit_manager, &ctx);
        let result = fn_ptr(&self.heap, permit, args, &ctx, call_id);

        result
    }

    fn mounts_reached(
        vm: &BexVm,
        aliased: &IndexMap<String, bex_vm_types::HeapPtr>,
    ) -> Result<RuntimeMountMap, EngineError> {
        let mut packages = IndexMap::new();
        let mut pending: Vec<bex_vm_types::HeapPtr> = aliased.values().rev().copied().collect();
        while let Some(ptr) = pending.pop() {
            let identity = bex_vm_types::RuntimePackageIdentity::of(ptr);
            if packages.contains_key(&identity) {
                continue;
            }
            let (edges, surface) = match vm.get_object(ptr) {
                Object::Package(package) => {
                    let edges: IndexMap<_, _> = package
                        .edges
                        .iter()
                        .filter(|(_, edge)| {
                            edge.kind == bex_vm_types::types::EdgeKind::ReExported
                                || !vm.is_language_package(edge.target)
                        })
                        .map(|(name, edge)| (name.clone(), *edge))
                        .collect();
                    let surface = match &package.surface {
                        bex_vm_types::types::ExportSurface::Compiled(blob) => {
                            bex_vm_types::RuntimeMountSurface::Compiled(blob.clone())
                        }
                        bex_vm_types::types::ExportSurface::Projected { identity } => {
                            bex_vm_types::RuntimeMountSurface::Projected(Self::projected_surface(
                                vm,
                                ptr,
                                *identity,
                                &edges,
                                package
                                    .classes
                                    .iter()
                                    .chain(&package.enums)
                                    .chain(&package.interfaces)
                                    .chain(&package.type_aliases)
                                    .map(|(name, &declaration)| (name.clone(), declaration)),
                                &[],
                            )?)
                        }
                    };
                    (edges, surface)
                }
                Object::Class(_) | Object::Enum(_) => Self::declaration_mount(vm, ptr)?,
                _ => {
                    return Err(EngineError::TypeMismatch {
                        message: "a package edge reaches neither a package nor a declaration"
                            .to_string(),
                    });
                }
            };
            pending.extend(edges.values().map(|edge| edge.target));
            packages.insert(
                identity,
                bex_vm_types::RuntimePackageMount {
                    edges: edges
                        .into_iter()
                        .map(|(name, edge)| {
                            (
                                name,
                                bex_vm_types::RuntimeMountEdge {
                                    target: bex_vm_types::RuntimePackageIdentity::of(edge.target),
                                    kind: edge.kind,
                                },
                            )
                        })
                        .collect(),
                    surface,
                },
            );
        }
        Ok(packages)
    }

    fn declaration_mount(
        vm: &BexVm,
        declaration: bex_vm_types::HeapPtr,
    ) -> Result<
        (
            IndexMap<baml_type::Name, bex_vm_types::types::Edge>,
            bex_vm_types::RuntimeMountSurface,
        ),
        EngineError,
    > {
        let object = vm.get_object(declaration);
        let (item, identity, witnesses) = match object {
            Object::Class(class) => (
                class.path.name.clone(),
                class.type_tag,
                class.owner.witnesses().to_vec(),
            ),
            Object::Enum(enm) => (
                enm.path.name.clone(),
                enm.type_tag,
                enm.owner.witnesses().to_vec(),
            ),
            _ => unreachable!("a declaration mount is a class or an enum"),
        };
        let edges = bex_vm::reachable::declaration_edges(vm, declaration);
        let surface = Self::projected_surface(
            vm,
            declaration,
            identity,
            &edges,
            std::iter::once((
                bex_vm_types::types::LocalName {
                    namespace: Vec::new(),
                    name: item,
                },
                declaration,
            )),
            &witnesses,
        )?;
        Ok((edges, bex_vm_types::RuntimeMountSurface::Projected(surface)))
    }

    fn projected_surface(
        vm: &BexVm,
        own: bex_vm_types::HeapPtr,
        identity: baml_type::typetag::TypeTag,
        edges: &IndexMap<baml_type::Name, bex_vm_types::types::Edge>,
        exports: impl Iterator<Item = (bex_vm_types::types::LocalName, bex_vm_types::HeapPtr)>,
        rules: &[bex_vm_types::HeapPtr],
    ) -> Result<bex_vm_types::RuntimeProjectedSurface, EngineError> {
        use bex_vm::reachable::{Reached, declared_in};
        use bex_vm_types::{MountHead, types::LocalName};

        let internal = |message: String| EngineError::TypeMismatch { message };
        let path_of = |declaration: bex_vm_types::HeapPtr| -> Result<LocalName, EngineError> {
            match vm.get_object(declaration) {
                Object::Class(class) => Ok(class.path.clone()),
                Object::Enum(enm) => Ok(enm.path.clone()),
                Object::Interface(interface) => Ok(interface.path.clone()),
                Object::TypeAlias(alias) => Ok(alias.path.clone()),
                _ => Err(internal(
                    "a type head points at a non-declaration".to_string(),
                )),
            }
        };
        let is_own = |declaration: bex_vm_types::HeapPtr| -> Result<bool, EngineError> {
            match declared_in(vm.get_object(declaration), declaration) {
                Some(Reached::Package(package)) => Ok(package == own),
                Some(Reached::Anonymous(anonymous)) => Ok(anonymous == own),
                None => Err(internal("a table names a non-declaration".to_string())),
            }
        };
        let spell = |declaration: bex_vm_types::HeapPtr| -> Result<MountHead, EngineError> {
            let path = path_of(declaration)?;
            if is_own(declaration)? {
                return Ok(MountHead::Own(path));
            }
            let target = match declared_in(vm.get_object(declaration), declaration) {
                Some(Reached::Package(package)) => {
                    if let Object::Package(owner) = vm.get_object(package)
                        && let bex_vm_types::types::PackageKind::Language(language) = owner.kind
                    {
                        return Ok(MountHead::Prelude {
                            package: language,
                            path,
                        });
                    }
                    package
                }
                Some(Reached::Anonymous(anonymous)) => anonymous,
                None => {
                    return Err(internal(
                        "a type head points at a non-declaration".to_string(),
                    ));
                }
            };
            let (edge, _) = edges
                .iter()
                .find(|(_, edge)| edge.target == target)
                .ok_or_else(|| {
                    internal(format!(
                        "the mount reaches `{}` through no edge of its own",
                        path.name
                    ))
                })?;
            Ok(MountHead::Edge {
                edge: edge.clone(),
                path,
            })
        };
        let wire_ty =
            |ty: &bex_vm_types::RuntimeTy| -> Result<baml_type::Ty<MountHead>, EngineError> {
                let mapped: baml_type::RuntimeTy<MountHead> =
                    ty.try_map_heads(&mut |head: &bex_vm_types::TypeHead| {
                        if !head.is_resolved() {
                            return Err(internal(
                                "a projected type carries an unresolved head".to_string(),
                            ));
                        }
                        spell(head.ptr())
                    })?;
                Ok(baml_type::Ty::from(&mapped))
            };
        let wire_template = |template: &bex_vm_types::TyTemplate,
                             what: &str|
         -> Result<baml_type::Ty<MountHead>, EngineError> {
            let ty = bex_vm_types::RealizedTy::try_from(template).map_err(|error| {
                internal(format!("an impl rule's {what} is not realized: {error}"))
            })?;
            wire_ty(&bex_vm_types::RuntimeTy::from(ty))
        };

        let mut surface = bex_vm_types::RuntimeProjectedSurface {
            identity,
            classes: Vec::new(),
            enums: Vec::new(),
            aliases: Vec::new(),
            reexports: Vec::new(),
            impls: Vec::new(),
        };
        for (name, declaration) in exports {
            if !is_own(declaration)? {
                let kind = match vm.get_object(declaration) {
                    Object::Class(_) => bex_vm_types::RuntimeReExportKind::Class,
                    Object::Enum(_) => bex_vm_types::RuntimeReExportKind::Enum,
                    Object::Interface(_) => bex_vm_types::RuntimeReExportKind::Interface,
                    Object::TypeAlias(_) => bex_vm_types::RuntimeReExportKind::TypeAlias,
                    _ => return Err(internal("a table names a non-declaration".to_string())),
                };
                surface.reexports.push(bex_vm_types::RuntimeReExport {
                    name,
                    of: spell(declaration)?,
                    kind,
                });
                continue;
            }
            match vm.get_object(declaration) {
                Object::Class(class) => surface.classes.push(bex_vm_types::RuntimeMountedClass {
                    name: name.name,
                    docstring: class.docstring.clone(),
                    fields: class
                        .declared_fields()
                        .iter()
                        .map(|field| {
                            Ok((
                                baml_type::Name::new(&field.name),
                                wire_ty(&field.field_type)?,
                                bex_vm_types::RuntimeMountedFieldAttrs {
                                    alias: field.alias.clone(),
                                    description: field.description.clone(),
                                    docstring: field.docstring.clone(),
                                },
                            ))
                        })
                        .collect::<Result<Vec<_>, EngineError>>()?,
                }),
                Object::Enum(enm) => surface.enums.push(bex_vm_types::RuntimeMountedEnum {
                    name: name.name,
                    docstring: enm.docstring.clone(),
                    variants: enm
                        .variants
                        .iter()
                        .map(|variant| {
                            (
                                baml_type::Name::new(&variant.name),
                                bex_vm_types::RuntimeMountedVariantAttrs {
                                    docstring: variant.docstring.clone(),
                                },
                            )
                        })
                        .collect(),
                }),
                Object::TypeAlias(alias) => {
                    surface.aliases.push(bex_vm_types::RuntimeMountedAlias {
                        name,
                        ty: wire_ty(&bex_vm_types::RuntimeTy::from(alias.definition.clone()))?,
                    });
                }
                Object::Interface(_) => {
                    return Err(internal(
                        "a mount without a compile declares no interface".to_string(),
                    ));
                }
                _ => return Err(internal("a table names a non-declaration".to_string())),
            }
        }
        for &rule_ptr in rules {
            let Object::ImplRule(rule) = vm.get_object(rule_ptr) else {
                return Err(internal("a witness list names a non-rule".to_string()));
            };
            let Object::Interface(interface) = vm.get_object(rule.interface_head) else {
                return Err(internal(
                    "an impl rule implements a non-interface".to_string(),
                ));
            };
            let for_ty = wire_template(&rule.for_ty_pattern, "implementing type")?;
            let interface_args = rule
                .interface_args
                .iter()
                .map(|arg| wire_template(arg, "interface argument"))
                .collect::<Result<Vec<_>, EngineError>>()?;
            let associated_types = rule
                .interface_assoc
                .iter()
                .map(|(name, ty)| Ok((name.clone(), wire_template(ty, "associated type")?)))
                .collect::<Result<Vec<_>, EngineError>>()?;
            let implementor = match bex_vm_types::RealizedTy::try_from(&rule.for_ty_pattern) {
                Ok(bex_vm_types::RealizedTy::Class(head, _)) if head.is_resolved() => head.ptr(),
                _ => {
                    return Err(internal(
                        "a witness rule implements an interface for a non-class".to_string(),
                    ));
                }
            };
            let Object::Class(class) = vm.get_object(implementor) else {
                return Err(internal(
                    "a witness rule's implementor is not a class".to_string(),
                ));
            };
            if interface.fields.len() != rule.field_links.len() {
                return Err(internal(
                    "a witness rule has an incomplete field map".to_string(),
                ));
            }
            let field_links = interface
                .fields
                .iter()
                .zip(rule.field_links.iter())
                .map(|(field, slot)| {
                    let class_field =
                        class.declared_fields().get(*slot as usize).ok_or_else(|| {
                            internal("a witness rule has an out-of-range field link".to_string())
                        })?;
                    Ok((field.name.clone(), baml_type::Name::new(&class_field.name)))
                })
                .collect::<Result<Vec<_>, EngineError>>()?;
            surface.impls.push(bex_vm_types::RuntimeMountedImpl {
                interface: baml_type::Interface::new(
                    spell(rule.interface_head)?,
                    interface_args.into(),
                    associated_types.into(),
                ),
                for_ty,
                field_links,
            });
        }
        Ok(surface)
    }

    fn runtime_compile_request(
        vm: &BexVm,
        args: &[Value],
    ) -> Result<PendingRuntimeCompile, EngineError> {
        fn map_entries(
            vm: &BexVm,
            value: Value,
        ) -> Result<IndexMap<bex_str::BexStr, Value>, EngineError> {
            vm.as_string_map(&value)
                .map_err(|_| EngineError::TypeMismatch {
                    message: "Package.compile expected a string-keyed map".to_string(),
                })
        }

        let files_value = args
            .first()
            .copied()
            .ok_or_else(|| EngineError::TypeMismatch {
                message: "Package.compile is missing files".to_string(),
            })?;
        let packages_value = args
            .get(1)
            .copied()
            .ok_or_else(|| EngineError::TypeMismatch {
                message: "Package.compile is missing packages".to_string(),
            })?;
        let mut files = IndexMap::new();
        for (path, value) in map_entries(vm, files_value)? {
            let Some(ptr) = value.as_object_ptr() else {
                return Err(EngineError::TypeMismatch {
                    message: format!("Package.compile file `{path}` must be a string"),
                });
            };
            let Object::String(source) = vm.get_object(ptr) else {
                return Err(EngineError::TypeMismatch {
                    message: format!("Package.compile file `{path}` must be a string"),
                });
            };
            files.insert(path.to_string(), source.to_string());
        }

        let mut aliased = IndexMap::new();
        let mut pins = IndexMap::new();
        for (alias, value) in map_entries(vm, packages_value)? {
            let Some(wrapper_ptr) = value.as_object_ptr() else {
                return Err(EngineError::TypeMismatch {
                    message: format!("Package.compile dependency `{alias}` must be a Package"),
                });
            };
            let package_ptr = match vm.get_object(wrapper_ptr) {
                Object::Package(_) => wrapper_ptr,
                Object::Instance => {
                    let wrapper = vm.get_instance(wrapper_ptr).expect("an instance pointer");
                    wrapper.load_value(0).as_object_ptr().ok_or_else(|| {
                        EngineError::TypeMismatch {
                            message: format!(
                                "Package.compile dependency `{alias}` is not initialized"
                            ),
                        }
                    })?
                }
                _ => {
                    return Err(EngineError::TypeMismatch {
                        message: format!("Package.compile dependency `{alias}` must be a Package"),
                    });
                }
            };
            if !matches!(vm.get_object(package_ptr), Object::Package(_)) {
                return Err(EngineError::TypeMismatch {
                    message: format!("Package.compile dependency `{alias}` is not initialized"),
                });
            }
            aliased.insert(alias.to_string(), package_ptr);
            pins.insert(alias.to_string(), vm.heap.create_handle(package_ptr));
        }
        let packages = Self::mounts_reached(vm, &aliased)?;
        Ok(PendingRuntimeCompile {
            request: bex_vm_types::RuntimeCompileRequest {
                files,
                packages,
                aliases: aliased
                    .iter()
                    .map(|(alias, ptr)| {
                        (
                            alias.clone(),
                            bex_vm_types::RuntimePackageIdentity::of(*ptr),
                        )
                    })
                    .collect(),
                record_build: None,
            },
            pins,
        })
    }

    fn execute_runtime_compile(
        &self,
        pending: PendingRuntimeCompile,
        operation: SysOp,
    ) -> SysOpResult {
        fn string(value: impl Into<String>) -> BexExternalValue {
            BexExternalValue::String(value.into().into())
        }
        fn reflect_class(name: &str) -> bex_external_types::WireTy {
            baml_type::RealizedTy::Class(
                bex_external_types::WireHead::Static(baml_type::TypeName::from_dotted_path(
                    &format!("reflect.{name}"),
                )),
                Box::new([]),
            )
        }
        fn span(value: bex_vm_types::RuntimeSourceSpan) -> BexExternalValue {
            BexExternalValue::Instance {
                class_name: "reflect.Span".to_string(),
                type_args: Vec::new(),
                fields: indexmap::indexmap! {
                    "file".to_string() => string(value.file),
                    "start".to_string() => BexExternalValue::Int(i64::try_from(value.start).expect("source offsets fit BAML int")),
                    "end".to_string() => BexExternalValue::Int(i64::try_from(value.end).expect("source offsets fit BAML int")),
                },
            }
        }
        fn highlights(values: Vec<bex_vm_types::RuntimeDiagnosticHighlight>) -> BexExternalValue {
            let items = values
                .into_iter()
                .map(|value| {
                    let kind = match value.kind {
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierType => {
                            "identifier.type"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierFunction => {
                            "identifier.function"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierField => {
                            "identifier.field"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierVariable => {
                            "identifier.variable"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierEnumVariant => {
                            "identifier.enum_variant"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierAttribute => {
                            "identifier.attribute"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::TypeExpression => {
                            "type_expression"
                        }
                        bex_vm_types::RuntimeDiagnosticHighlightKind::Code => "code",
                    };
                    BexExternalValue::Instance {
                        class_name: "reflect.DiagnosticHighlight".to_string(),
                        type_args: Vec::new(),
                        fields: indexmap::indexmap! {
                            "start".to_string() => BexExternalValue::Int(i64::from(value.start)),
                            "end".to_string() => BexExternalValue::Int(i64::from(value.end)),
                            "kind".to_string() => string(kind),
                        },
                    }
                })
                .collect();
            BexExternalValue::Array {
                element_type: baml_type::RealizedTy::Class(
                    bex_external_types::WireHead::Static(baml_type::TypeName::from_dotted_path(
                        "reflect.DiagnosticHighlight",
                    )),
                    Box::new([]),
                ),
                items,
            }
        }
        fn diagnostic(value: bex_vm_types::RuntimeCompileDiagnostic) -> BexExternalValue {
            let span_value = value.span.map_or(BexExternalValue::Null, span);
            let severity = match value.severity {
                bex_vm_types::RuntimeDiagnosticSeverity::Error => "error",
                bex_vm_types::RuntimeDiagnosticSeverity::Warning => "warning",
                bex_vm_types::RuntimeDiagnosticSeverity::Info => "info",
            };
            let (phase, headline, primary_label, message_highlights, annotations, related_info) =
                value.details.map_or_else(
                    || {
                        (
                            BexExternalValue::Null,
                            string(value.message.clone()),
                            BexExternalValue::Null,
                            highlights(Vec::new()),
                            BexExternalValue::Array {
                                element_type: reflect_class("DiagnosticAnnotation"),
                                items: Vec::new(),
                            },
                            BexExternalValue::Array {
                                element_type: reflect_class("DiagnosticRelatedInfo"),
                                items: Vec::new(),
                            },
                        )
                    },
                    |details| {
                        let phase = match details.phase {
                            bex_vm_types::RuntimeDiagnosticPhase::Parse => "parse",
                            bex_vm_types::RuntimeDiagnosticPhase::Hir => "hir",
                            bex_vm_types::RuntimeDiagnosticPhase::Validation => "validation",
                            bex_vm_types::RuntimeDiagnosticPhase::Type => "type",
                        };
                        let annotations = details
                            .annotations
                            .into_iter()
                            .map(|annotation| BexExternalValue::Instance {
                                class_name: "reflect.DiagnosticAnnotation".to_string(),
                                type_args: Vec::new(),
                                fields: indexmap::indexmap! {
                                    "span".to_string() => span(annotation.span),
                                    "message".to_string() => annotation.message.map_or(BexExternalValue::Null, string),
                                    "message_highlights".to_string() => highlights(annotation.message_highlights),
                                    "is_primary".to_string() => BexExternalValue::Bool(annotation.is_primary),
                                },
                            })
                            .collect();
                        let related_info = details
                            .related_info
                            .into_iter()
                            .map(|related| BexExternalValue::Instance {
                                class_name: "reflect.DiagnosticRelatedInfo".to_string(),
                                type_args: Vec::new(),
                                fields: indexmap::indexmap! {
                                    "span".to_string() => span(related.span),
                                    "message".to_string() => string(related.message),
                                    "message_highlights".to_string() => highlights(related.message_highlights),
                                    "file_path".to_string() => related.file_path.map_or(BexExternalValue::Null, string),
                                },
                            })
                            .collect();
                        (
                            string(phase),
                            string(details.headline),
                            details.primary_label.map_or(BexExternalValue::Null, string),
                            highlights(details.message_highlights),
                            BexExternalValue::Array {
                                element_type: reflect_class("DiagnosticAnnotation"),
                                items: annotations,
                            },
                            BexExternalValue::Array {
                                element_type: reflect_class("DiagnosticRelatedInfo"),
                                items: related_info,
                            },
                        )
                    },
                );
            BexExternalValue::Instance {
                class_name: "reflect.Diagnostic".to_string(),
                type_args: Vec::new(),
                fields: indexmap::indexmap! {
                    "code".to_string() => string(value.code),
                    "message".to_string() => string(value.message),
                    "span".to_string() => span_value,
                    "severity".to_string() => string(severity),
                    "phase".to_string() => phase,
                    "headline".to_string() => headline,
                    "primary_label".to_string() => primary_label,
                    "message_highlights".to_string() => message_highlights,
                    "annotations".to_string() => annotations,
                    "related_info".to_string() => related_info,
                },
            }
        }

        #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
        let PendingRuntimeCompile { mut request, pins } = pending;
        let compiler = self.runtime_compiler.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let delivery = self
            .telemetry
            .as_ref()
            .and_then(|telemetry| telemetry.delivery.clone());
        #[cfg(not(target_arch = "wasm32"))]
        {
            request.record_build = delivery
                .as_ref()
                .and_then(telemetry::RecordingDelivery::record_build);
        }
        let compile = async move {
            let Some(compiler) = compiler else {
                return Err(OpError::new(
                    operation,
                    bex_vm_types::errors::VmPanic::HostUnavailable {
                        resource: "runtime-compiler".to_string(),
                        message: "runtime compiler was not installed by the host".to_string(),
                    },
                ));
            };
            let compiled = catch_unwind(AssertUnwindSafe(|| compiler.compile(request)))
                .unwrap_or_else(|panic| {
                    let message = panic
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_string()))
                        .unwrap_or_else(|| "unknown panic".to_string());
                    Err(vec![bex_vm_types::RuntimeCompileDiagnostic {
                        code: "E_RUNTIME_INTERNAL".to_string(),
                        message: format!("internal compiler error: {message}"),
                        severity: bex_vm_types::RuntimeDiagnosticSeverity::Error,
                        span: None,
                        details: None,
                    }])
                });
            #[cfg(not(target_arch = "wasm32"))]
            if let (Some(delivery), Ok(artifact)) = (&delivery, &compiled) {
                if let Some(build) = &artifact.build {
                    delivery.register_build(build);
                }
            }
            match compiled {
                Ok(artifact) => Ok(sys_types::OpValue::RustInstance {
                    class: bex_vm::lang_items::REFLECT_COMPILE_ARTIFACT,
                    payload: bex_vm_types::RustPayload::Foreign(Arc::new(
                        bex_vm::RuntimeCompileArtifactSlot::new(bex_vm::PinnedArtifact {
                            artifact,
                            pins,
                        }),
                    )),
                }),
                Err(diagnostics) => {
                    let message = diagnostics
                        .iter()
                        .find(|diagnostic| {
                            diagnostic.severity == bex_vm_types::RuntimeDiagnosticSeverity::Error
                        })
                        .map_or_else(
                            || "runtime compilation failed".to_string(),
                            |diagnostic| diagnostic.message.clone(),
                        );
                    let items = diagnostics.into_iter().map(diagnostic).collect();
                    Err(OpError::engine_thrown(
                        operation,
                        BexExternalValue::Instance {
                            class_name: "reflect.errors.CompilationError".to_string(),
                            type_args: Vec::new(),
                            fields: indexmap::indexmap! {
                                "message".to_string() => string(message),
                                "diagnostics".to_string() => BexExternalValue::Array {
                                    element_type: reflect_class("Diagnostic"),
                                    items,
                                },
                            },
                        },
                    ))
                }
            }
        };
        SysOpResult::Async(Box::pin(compile))
    }
}

#[async_trait]
impl sys_types::VmSpawner for BexEngine {
    async fn spawn_with_function(
        self: Arc<Self>,
        function_name: String,
        args: Vec<sys_types::OpValue>,
        cancel: CancellationToken,
    ) -> Result<sys_types::OpValue, Box<dyn Send + Sync + 'static>> {
        self.call_function_for_runtime(
            &function_name,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_cancel_token(cancel)
                .build(),
        )
        .await
        .map_err(|e| Box::new(e) as Box<dyn Send + Sync + 'static>)
    }

    async fn spawn_with_callable(
        self: Arc<Self>,
        callable: bex_external_types::Handle,
        args: Vec<sys_types::OpValue>,
        cancel: CancellationToken,
    ) -> Result<sys_types::OpValue, Box<dyn Send + Sync + 'static>> {
        self.call_callable_for_runtime(
            callable,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_cancel_token(cancel)
                .build(),
        )
        .await
        .map_err(|e| Box::new(e) as Box<dyn Send + Sync + 'static>)
    }
}

struct InvocationSpawner {
    capture: InvocationCapture,
}

#[async_trait]
impl sys_types::VmSpawner for InvocationSpawner {
    fn capture_invocation(&self) -> Option<Arc<dyn bex_vm_types::BexRustData>> {
        Some(Arc::new(self.capture.clone()))
    }
    async fn spawn_with_function(
        self: Arc<Self>,
        function_name: String,
        args: Vec<sys_types::OpValue>,
        cancel: CancellationToken,
    ) -> Result<sys_types::OpValue, Box<dyn Send + Sync + 'static>> {
        self.capture
            .runtime
            .call_function_for_runtime(
                &function_name,
                args,
                FunctionCallContextBuilder::new(sys_types::CallId::next())
                    .with_cancel_token(cancel)
                    .with_inherited_state(self.capture.state.clone())
                    .build(),
            )
            .await
            .map_err(|e| Box::new(e) as Box<dyn Send + Sync + 'static>)
    }

    async fn spawn_with_callable(
        self: Arc<Self>,
        callable: bex_external_types::Handle,
        args: Vec<sys_types::OpValue>,
        cancel: CancellationToken,
    ) -> Result<sys_types::OpValue, Box<dyn Send + Sync + 'static>> {
        self.capture
            .runtime
            .call_callable_for_runtime(
                callable,
                args,
                FunctionCallContextBuilder::new(sys_types::CallId::next())
                    .with_cancel_token(cancel)
                    .with_inherited_state(self.capture.state.clone())
                    .build(),
            )
            .await
            .map_err(|e| Box::new(e) as Box<dyn Send + Sync + 'static>)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod trace_scope_tests {
    use super::*;

    #[test]
    fn recording_scope_is_retained_even_when_telemetry_is_off() {
        use sys_native::SysOpsExt;

        const CHILD: &str = "BAML_TEST_TRACE_SCOPE_CHILD";
        if !baml_env::has_var(CHILD) {
            for mode in ["off", "medium"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "trace_scope_tests::recording_scope_is_retained_even_when_telemetry_is_off",
                        "--nocapture",
                    ])
                    .env(CHILD, "1")
                    .env("BAML_TELEMETRY", mode)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{mode}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let recording = TelemetryRecording::local_files_in(
                directory.path(),
                btel_recorder::RecordingConfig::default(),
            );
            let scope = recording.id();
            let engine = BexEngine::new_with_telemetry_recording(
                baml_test_support::compile_source(""),
                Arc::new(sys_native::SysOps::native()),
                vec![],
                None,
                btel_clock::ClockMode::Monotonic,
                recording,
            )
            .unwrap();
            assert_eq!(engine.trace_scope, scope);
            let other = BexEngine::new(
                baml_test_support::compile_source(""),
                Arc::new(sys_native::SysOps::native()),
                vec![],
            )
            .unwrap();
            assert_ne!(other.trace_scope, engine.trace_scope);
            Arc::new(engine).shutdown().await;
            Arc::new(other).shutdown().await;
        });
    }
}

#[cfg(test)]
mod concurrent_tests {
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn cancelling_pending_gc_park_request_clears_vm_flag() {
        use std::{
            sync::{Arc, atomic::Ordering},
            time::Duration,
        };

        use super::{ParkFlag, ParkRequestGuard};
        use crate::HeapPermitManager;

        let permit_manager = Arc::new(HeapPermitManager::new());
        let active_permit = permit_manager.new_permit(()).await.acquire().await;
        let park_requested = Arc::new(ParkFlag::default());

        let request = {
            let permit_manager = Arc::clone(&permit_manager);
            let park_requested = Arc::clone(&park_requested);
            tokio::spawn(async move {
                let park_request_guard = ParkRequestGuard::new(park_requested);
                let _heap_guard = permit_manager.request_park().await;
                drop(park_request_guard);
            })
        };

        tokio::time::timeout(Duration::from_secs(1), async {
            while !park_requested.raised.load(Ordering::Relaxed) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("GC request should set the VM park flag");
        assert!(
            !request.is_finished(),
            "the active heap permit should keep the GC request pending"
        );

        request.abort();
        let join_error = request
            .await
            .expect_err("aborted GC request should not complete normally");
        assert!(join_error.is_cancelled());
        assert!(
            !park_requested.raised.load(Ordering::Relaxed),
            "cancelling the GC request must clear the VM park flag"
        );

        drop(active_permit);
    }

    #[tokio::test]
    async fn cancelling_automatic_collection_releases_checker_ownership() {
        use std::{
            sync::{Arc, atomic::Ordering},
            time::Duration,
        };

        use sys_native::SysOpsExt;

        use super::BexEngine;

        let engine = Arc::new(
            BexEngine::new(
                baml_test_support::compile_source("function Main() -> int { 1 }"),
                Arc::new(sys_native::SysOps::native()),
                vec![],
            )
            .unwrap(),
        );
        let active = engine
            .heap_permit_manager
            .new_permit(())
            .await
            .acquire()
            .await;
        let mut tlab = bex_heap::Tlab::new_empty(engine.heap.clone());
        while !engine.heap.should_gc() {
            tlab.alloc_string("inline");
        }
        drop(tlab);
        let checking_engine = engine.clone();
        let task = tokio::spawn(async move {
            checking_engine.maybe_collect_garbage(0).await;
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !engine.checking_gc.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!task.is_finished());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!engine.checking_gc.load(Ordering::Acquire));
        assert!(engine.heap.should_gc());
        drop(active);
        tokio::time::timeout(Duration::from_secs(5), engine.maybe_collect_garbage(0))
            .await
            .unwrap();
        assert!(!engine.heap.should_gc());
        assert_eq!(engine.heap.gc_budget().full_collections, 1);
        engine.shutdown().await;
    }

    async fn engine_with_a_stuck_cleanup() -> (
        std::sync::Arc<super::BexEngine>,
        tokio::task::JoinHandle<bex_heap::GcStats>,
    ) {
        use std::{sync::Arc, time::Duration};

        use sys_native::SysOpsExt;

        use super::{BexEngine, FunctionCallContextBuilder};

        let engine = Arc::new(
            BexEngine::new(
                baml_test_support::compile_source(
                    r#"
class Resource {
  log string[]
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("cleanup");
      if (self.log.length() == 1) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(3600000));
      }
      baml.sys.collect_garbage();
    }
  }
}
function drop_two() -> int {
  let log: string[] = [];
  let _a = Resource { log: log };
  let _b = Resource { log: log };
  2
}
"#,
                ),
                Arc::new(sys_native::SysOps::native()),
                vec![],
            )
            .unwrap(),
        );
        engine
            .call_function(
                "drop_two",
                vec![],
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
            .unwrap();
        let collecting = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.collect_garbage().await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !engine.finalizers.lock().unwrap().in_flight.contains(&1) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the first cleanup starts");
        let mut tlab = bex_heap::Tlab::new_empty(engine.heap.clone());
        while !engine.heap.should_gc() {
            tlab.alloc_string("inline");
        }
        (engine, collecting)
    }

    #[tokio::test]
    async fn automatic_collection_leaves_another_collections_cleanups_alone() {
        let (engine, collecting) = engine_with_a_stuck_cleanup().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            engine.maybe_collect_garbage(0),
        )
        .await
        .expect("an automatic collection waited for a cleanup another task is running");
        assert!(!engine.heap.should_gc());
        assert_eq!(engine.finalizers.lock().unwrap().in_flight.len(), 2);
        assert!(!collecting.is_finished());
        collecting.abort();
    }

    #[tokio::test]
    async fn cleanup_left_by_a_cancelled_collection_runs_inside_a_later_cleanup() {
        let (engine, collecting) = engine_with_a_stuck_cleanup().await;
        collecting.abort();
        assert!(collecting.await.unwrap_err().is_cancelled());
        {
            let mut state = engine.finalizers.lock().unwrap();
            assert!(state.pending.keys().eq(&[2]));
            state.next_id = 3;
            state.in_flight.insert(3);
        }
        assert!(engine.heap.should_gc());
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            engine.drain_finalizers(3, 3, false),
        )
        .await
        .expect("the older cleanup waited for one that cannot go on");
        assert!(engine.finalizers.lock().unwrap().pending.is_empty());
        assert!(!engine.heap.should_gc());
    }

    #[tokio::test]
    async fn test_concurrent_calls_safe() {
        if !baml_env::has_var("BAML_TEST_CONCURRENT") {
            return;
        }

    }
}

#[cfg(test)]
mod type_identity_tests {
    use std::sync::Arc;

    use baml_test_support::compile_source;
    use bex_heap::{HeapPermit, TlabHolder};
    use bex_vm_types::Object;
    use sys_native::SysOpsExt;
    use tokio_util::sync::CancellationToken;

    use super::BexEngine;

    fn engine() -> Arc<BexEngine> {
        let program = compile_source("function main() -> null { null }");
        Arc::new(
            BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new())
                .expect("engine construction should succeed"),
        )
    }

    #[tokio::test]
    async fn a_runtime_declaration_round_trips_as_itself() {
        let engine = engine();
        let mut thread = engine.new_root_thread(CancellationToken::new()).await;
        let tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class = thread
            .tlab_mut()
            .alloc(Object::Class(Box::new(bex_vm_types::types::Class {
                is_panic: false,
                declared_crossing: baml_type::ClassCrossing::Fields,
                media: None,
                path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Foo")),
                body: bex_vm_types::ClassBody::Fields(Vec::new()),
                description: None,
                alias: None,
                docstring: None,
                other: indexmap::IndexMap::new(),
                stream_done: false,
                type_tag: tag,
                cleanup: None,
                methods: indexmap::IndexMap::new(),
                generic_param_count: 0,
                owner: bex_vm_types::types::Owner::anonymous(),
                telemetry_definition: bex_vm_types::DefinitionCell::default(),
                redact: false,
            })));
        let head = bex_vm_types::TypeHead::new(class, tag);
        let original = thread.vm.alloc_type(bex_vm_types::types::TypeValue::new(
            bex_vm_types::RealizedTy::Class(head, Box::new([])),
        ));

        let exported = engine
            .convert_vm_value_to_external_with_type(
                bex_vm_types::Value::object(original),
                &bex_vm_types::RealizedTy::Type,
                &thread.vm,
                thread.proof(),
            )
            .expect("a type value converts outward");
        let bex_external_types::BexExternalValue::Adt(
            bex_external_types::BexExternalAdt::WireType(ref stated),
        ) = exported
        else {
            panic!("a type value exports as a statement")
        };
        let bex_external_types::WireTy::Class(bex_external_types::WireHead::Live(handle), _) =
            stated
        else {
            panic!("a runtime declaration is referenced by handle, got {stated}")
        };
        assert_eq!(
            engine.resolve_handle(thread.proof(), handle),
            Some(class),
            "the handle is to the declaration object"
        );

        let landed = engine
            .hydrate_host_value_into(&mut thread, &exported, &bex_vm_types::RealizedTy::Type)
            .expect("the engine accepts its own reference");
        let Object::Type(landed) = thread.vm.get_object(landed.as_object_ptr().unwrap()) else {
            panic!("a statement lands as a type value")
        };
        let bex_vm_types::RealizedTy::Class(landed_head, _) = &landed.ty else {
            panic!("the landed type is the class")
        };
        assert_eq!(
            landed_head.ptr(),
            class,
            "the statement anchors to the same declaration"
        );

        let labelled = bex_external_types::BexExternalValue::Adt(
            bex_external_types::BexExternalAdt::WireType(bex_external_types::WireTy::Class(
                bex_external_types::WireHead::Anonymous(baml_type::Name::new("Foo")),
                Box::new([]),
            )),
        );
        let refused = engine
            .hydrate_host_value_into(&mut thread, &labelled, &bex_vm_types::RealizedTy::Type)
            .expect_err("a label states no declaration");
        assert!(refused.to_string().contains("by label only"), "{refused}");
    }

    #[tokio::test]
    async fn same_engine_type_round_trip_denotes_the_same_type() {
        let engine = engine();
        let mut thread = engine.new_root_thread(CancellationToken::new()).await;
        let original = thread.vm.alloc_type(bex_vm_types::types::TypeValue::new(
            baml_type::RealizedTy::int(),
        ));

        let exported = engine
            .convert_vm_value_to_external_with_type(
                bex_vm_types::Value::object(original),
                &bex_vm_types::RealizedTy::Type,
                &thread.vm,
                thread.proof(),
            )
            .expect("a type value converts outward");
        assert!(
            matches!(
                exported,
                bex_external_types::BexExternalValue::Adt(
                    bex_external_types::BexExternalAdt::WireType(bex_external_types::WireTy::Int)
                )
            ),
            "a type value exports as the type it denotes, got {exported:?}"
        );

        let landed = engine
            .hydrate_host_value_into(&mut thread, &exported, &bex_vm_types::RealizedTy::Type)
            .expect("the same engine accepts its own statement");
        let Object::Type(landed) = thread.vm.get_object(landed.as_object_ptr().unwrap()) else {
            panic!("a statement lands as a type value")
        };
        assert_eq!(landed.ty, baml_type::RealizedTy::int());
    }

    #[tokio::test]
    async fn a_cycle_through_a_tuple_fails_outbound_conversion() {
        use bex_vm_types::{
            RealizedTy, Value,
            types::{Array, Tuple},
        };

        let engine = engine();
        let mut thread = engine.new_root_thread(CancellationToken::new()).await;
        let list_ty = RealizedTy::List(Box::new(RealizedTy::Unknown));
        let tuple_ty = RealizedTy::Tuple(Box::new([list_ty.clone()]));
        let list = thread
            .tlab_mut()
            .alloc(Object::Array(Array::new(tuple_ty.clone(), Vec::new())));
        let tuple = thread.tlab_mut().alloc(Object::Tuple(
            Tuple::new(vec![list_ty], vec![Value::object(list)]).unwrap(),
        ));
        let shared = thread.tlab_mut().alloc(Object::Tuple(
            Tuple::new(
                vec![tuple_ty.clone(), tuple_ty.clone()],
                vec![Value::object(tuple), Value::object(tuple)],
            )
            .unwrap(),
        ));
        let Object::Array(array) = thread.vm.get_object(list) else {
            unreachable!("allocated as an array")
        };
        unsafe { array.data_unchecked_mut() }.push(Value::object(tuple));

        for (value, ty) in [(tuple, &tuple_ty), (shared, &RealizedTy::Unknown)] {
            let error = engine
                .convert_vm_value_to_external_with_type(
                    Value::object(value),
                    ty,
                    &thread.vm,
                    thread.proof(),
                )
                .expect_err("a cyclic value has no finite host form");
            assert!(
                matches!(&error, super::EngineError::CannotConvert { type_name } if type_name.starts_with("cyclic")),
                "{error}"
            );
        }

        unsafe { array.data_unchecked_mut() }.clear();
        let exported = engine
            .convert_vm_value_to_external_with_type(
                Value::object(shared),
                &RealizedTy::Unknown,
                &thread.vm,
                thread.proof(),
            )
            .expect("a shared, acyclic tuple converts");
        let bex_external_types::BexExternalValue::Tuple { items, .. } = exported else {
            panic!("a tuple exports as a tuple, got {exported:?}")
        };
        assert_eq!(items.len(), 2);
    }

    #[tokio::test]
    async fn foreign_engine_refuses_a_live_handle() {
        let source = engine();
        let mut source_thread = source.new_root_thread(CancellationToken::new()).await;
        let tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class =
            source_thread
                .tlab_mut()
                .alloc(Object::Class(Box::new(bex_vm_types::types::Class {
                    is_panic: false,
                    declared_crossing: baml_type::ClassCrossing::Fields,
                    media: None,
                    path: bex_vm_types::types::LocalName::new(
                        Vec::new(),
                        baml_type::Name::new("Foo"),
                    ),
                    body: bex_vm_types::ClassBody::Fields(Vec::new()),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::new(),
                    stream_done: false,
                    type_tag: tag,
                    cleanup: None,
                    methods: indexmap::IndexMap::new(),
                    generic_param_count: 0,
                    owner: bex_vm_types::types::Owner::anonymous(),
                    telemetry_definition: bex_vm_types::DefinitionCell::default(),
                    redact: false,
                })));
        let original = source_thread
            .vm
            .alloc_type(bex_vm_types::types::TypeValue::new(
                bex_vm_types::RealizedTy::Class(
                    bex_vm_types::TypeHead::new(class, tag),
                    Box::new([]),
                ),
            ));
        let exported = source
            .convert_vm_value_to_external_with_type(
                bex_vm_types::Value::object(original),
                &bex_vm_types::RealizedTy::Type,
                &source_thread.vm,
                source_thread.proof(),
            )
            .expect("a type value converts outward");

        let other = engine();
        let mut other_thread = other.new_root_thread(CancellationToken::new()).await;
        let decoy = other_thread
            .vm
            .alloc_type(bex_vm_types::types::TypeValue::new(
                baml_type::RealizedTy::string(),
            ));
        let _decoy_handle = other.heap.create_handle(decoy);

        let bex_external_types::BexExternalValue::Adt(
            bex_external_types::BexExternalAdt::WireType(bex_external_types::WireTy::Class(
                bex_external_types::WireHead::Live(ref handle),
                _,
            )),
        ) = exported
        else {
            panic!("expected a live reference from the source engine")
        };
        assert!(
            !other.heap.owns_handle(handle),
            "the receiving engine must not claim a foreign handle"
        );
        {
            use bex_external_types::WeakHeapRef;
            assert!(
                other.heap.resolve_handle_ptr(handle.slab_key()).is_some(),
                "precondition: the foreign slab key is occupied here, so only \
                 provenance — not liveness — can reject it"
            );
        }

        let refused = other
            .hydrate_host_value_into(
                &mut other_thread,
                &exported,
                &bex_vm_types::RealizedTy::Type,
            )
            .expect_err("a foreign live reference is refused");
        assert!(
            refused.to_string().contains("no longer resolves"),
            "{refused}"
        );
    }
}

#[cfg(test)]
mod completion_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod trace_control_tests {
    use std::{sync::Arc, time::Duration};

    use baml_test_support::compile_source;
    use bex_external_types::{
        BexExternalAdt, BexExternalValue, TaggedHeapHandleKind, TraceControl,
    };
    use bex_heap::HeapPermit as _;
    use sys_native::SysOpsExt as _;

    use super::{BexEngine, FunctionCallContextBuilder};

    #[tokio::test]
    async fn a_trace_control_reads_without_the_heap() {
        let program = compile_source(
            "function options() -> trace.Options { trace.span(output = false) }\n\
             function reserve() -> trace.ReservedSpan { trace.span(error = false).reserve() }",
        );
        let engine = Arc::new(
            BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new())
                .expect("engine construction should succeed"),
        );
        let other = Arc::new(
            BexEngine::new(
                compile_source(""),
                Arc::new(sys_native::SysOps::native()),
                Vec::new(),
            )
            .expect("engine construction should succeed"),
        );
        for name in ["options", "reserve"] {
            let value = engine
                .call_function(
                    name,
                    Vec::new(),
                    FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                    true,
                )
                .await
                .expect("the call succeeds");
            let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
                kind: TaggedHeapHandleKind::TraceControl(control),
                heap_handle,
                ..
            }) = &value
            else {
                panic!("`{name}` crosses as a reference carrying its control: {value:?}")
            };

            let parked = tokio::time::timeout(
                Duration::from_secs(5),
                engine.heap_permit_manager.request_park(),
            )
            .await
            .expect("no permit is outstanding between calls");
            assert!(
                tokio::time::timeout(Duration::from_millis(50), async {
                    engine
                        .heap_permit_manager
                        .new_permit(())
                        .await
                        .acquire()
                        .await
                })
                .await
                .is_err(),
                "reading the instance would wait for the collector"
            );
            assert!(engine.owns_handle(heap_handle));
            assert!(!other.owns_handle(heap_handle));
            match (name, control) {
                ("options", TraceControl::Options(options)) => {
                    assert_eq!(options.output, Some(false));
                }
                ("reserve", TraceControl::Reservation(reservation)) => {
                    assert_eq!(reservation.options.error, Some(false));
                }
                (name, control) => panic!("`{name}` carries {control:?}"),
            }
            drop(parked);

            let permit = engine
                .heap_permit_manager
                .new_permit(())
                .await
                .acquire()
                .await;
            let ptr = engine
                .resolve_handle(permit.proof(), heap_handle)
                .expect("the reference is live");
            let bex_vm_types::Object::RustInstance(instance) = (unsafe { ptr.get() }) else {
                panic!("a trace control is a `rust class` instance")
            };
            assert_eq!(
                TraceControl::of(&instance.payload).as_ref(),
                Some(control),
                "the reference carries the instance's payload, not a copy"
            );
        }
        engine.shutdown().await;
        other.shutdown().await;
    }
}
