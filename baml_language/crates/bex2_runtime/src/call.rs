//! One exported call, from its arguments to its printed result.
//!
//! Packed native executables (`cli_entry`) and wasm modules (`embed`) both run
//! this code. A call can run BAML code many times: `FromJson` hooks while its
//! arguments are decoded, the function itself, and `ToJson` or `ToString` hooks
//! while its result or error is rendered. The two targets run BAML code
//! differently: native blocks until the task ends, and wasm must return to the
//! host's event loop first. `Machine::run` is the only place that knows. On
//! native its future is ready at the first poll; on wasm it is ready once the
//! driver has finished the task.

#[cfg(stackless)]
use std::cell::Cell;
use std::sync::Arc;
#[cfg(not(stackless))]
use std::{cell::UnsafeCell, marker::PhantomData, ptr};

use baml_type::RealizedTy;
use bex2_abi::{
    ExportTable, ExportedFunc, ExportedParam, HOOK_STEP_DONE, HOOK_STEP_TAIL_CALL, HookStepOut,
    OSWorker, PackDispatch, TrampolineFn, WellKnownClass, array_storage_data_ptr,
    instance_slots_ptr, value_as_raw_ptr, value_layout, value_to_parts,
};
use bex2_heap_types::{ArrayObject, InstanceObject, ObjectLayout, TypeObject, Value};
#[cfg(stackless)]
use bex2_scheduler::{RootTaskId, RootTaskOutcome};
use bex2_scheduler::{Scheduler, snapshot_array_len_and_storage};

use crate::{
    cli_args::{
        CliScan, CliStep, CliTarget, exported_params, func_usage, json_step_type, param_name,
        plan_value, resolve_target, scan_args,
    },
    embed_json::{
        JsonVal, decode_value_lean, encode_value_json_lean, format_value_display_lean, parse_json,
    },
    ops::{
        HookKind, format_float, format_stack_trace_value, instance_class_ref, lookup_class_hook,
        read_inst_slot, read_str,
    },
};

// ============================================================================
// Outcomes
// ============================================================================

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

/// A failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Why the call failed.
    pub kind: FailureKind,
    /// The rendered exception or panic, or the usage error; empty for `Exit`.
    pub message: String,
    /// The rendered `baml.errors.Context` of the exception, if it adds
    /// anything to `message`.
    pub context: Option<String>,
    /// The exit code of the program: `1` for an exception, `2` for a usage
    /// error, the program's code for `Exit`.
    pub exit_code: i32,
}

impl Failure {
    /// A failure without a context.
    pub fn new(kind: FailureKind, message: String) -> Self {
        let exit_code = if kind == FailureKind::Arguments { 2 } else { 1 };
        Self {
            kind,
            message,
            context: None,
            exit_code,
        }
    }

    /// What the program prints on stderr.
    pub fn report(&self) -> String {
        let label = match self.kind {
            FailureKind::Exit => return String::new(),
            FailureKind::Uncaught => " (uncaught exception)",
            FailureKind::Init => " (initialization failed)",
            FailureKind::Arguments | FailureKind::Render => "",
        };
        let mut out = format!("error{label}: {}\n", self.message);
        if let Some(context) = &self.context {
            out.push_str(context);
            out.push('\n');
        }
        out
    }
}

/// Which renderings of a result a call must produce. A rendering that was not
/// asked for cannot fail the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultFormat {
    /// [`CallResult::json`].
    pub json: bool,
    /// [`CallResult::display`].
    pub display: bool,
}

/// A returned value, rendered as its [`ResultFormat`] asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallResult {
    /// The value as JSON text (`null` for no value).
    pub json: Option<String>,
    /// What the program prints, without the trailing newline: nothing for
    /// `null`, the plain text of a bool, int, float, or string, and the JSON
    /// text otherwise.
    pub display: Option<String>,
}

// ============================================================================
// Optional full codec
// ============================================================================

/// The resumable JSON and `ToString` operations, which can call BAML hooks.
#[derive(Clone, Copy)]
struct FullCodec {
    start_parse: unsafe fn(&mut OSWorker, &JsonVal, *const TypeObject, &mut HookStepOut) -> u8,
    start_stringify: unsafe fn(&mut OSWorker, Value, &mut HookStepOut) -> u8,
    start_to_string: unsafe fn(&mut OSWorker, Value, &mut HookStepOut) -> u8,
    resume: unsafe fn(&mut OSWorker, Value, Value, Value, &mut HookStepOut) -> u8,
}

const FULL_CODEC: FullCodec = {
    unsafe fn start_parse(
        w: &mut OSWorker,
        node: &JsonVal,
        ty: *const TypeObject,
        step: &mut HookStepOut,
    ) -> u8 {
        let opts = crate::json::JsonReadOpts::default();
        unsafe {
            crate::resumable::start_json_parse_from_node(w, node.to_serde_value(), ty, opts, step)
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

    unsafe fn resume(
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

    FullCodec {
        start_parse,
        start_stringify,
        start_to_string,
        resume,
    }
};

#[cfg(target_family = "wasm")]
static INSTALLED_CODEC: std::sync::Mutex<Option<FullCodec>> = std::sync::Mutex::new(None);

/// Links the full codec into a wasm module.
///
/// `baml_wasm` emits a call to this only when a program defines custom
/// JSON/`ToString` hooks or enables runtime compilation; otherwise `wasm-ld
/// --gc-sections` strips the codec (~480 KiB raw).
#[cfg(target_family = "wasm")]
pub fn install_full_codec() {
    *INSTALLED_CODEC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FULL_CODEC);
}

/// The full codec, or `None` in a wasm module whose program has no hooks.
#[inline]
#[cfg_attr(
    not(target_family = "wasm"),
    allow(clippy::unnecessary_wraps, reason = "only a wasm module can lack it")
)]
fn full_codec() -> Option<FullCodec> {
    #[cfg(target_family = "wasm")]
    return *INSTALLED_CODEC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    #[cfg(not(target_family = "wasm"))]
    Some(FULL_CODEC)
}

// ============================================================================
// Running BAML code
// ============================================================================

/// An uncaught exception and its `baml.errors.Context` (or null).
type Thrown = (Value, Value);

/// The worker and scheduler that calls run on.
pub(crate) struct Machine {
    scheduler: Arc<Scheduler>,
    worker: *mut OSWorker,
    /// Set when a root task was started since it was last cleared: the driver
    /// has work that its last status does not know about.
    #[cfg(stackless)]
    started: Cell<bool>,
}

/// Values kept alive, and updated when the collector moves them, until this is
/// dropped or taken.
#[cfg(stackless)]
struct Pinned<'m> {
    machine: &'m Machine,
    id: Option<u64>,
}

#[cfg(stackless)]
impl Pinned<'_> {
    fn get(&self, index: usize) -> Value {
        let id = self.id.expect("not taken");
        self.machine.scheduler.pinned_values(id)[index]
    }

    fn set(&mut self, index: usize, value: Value) {
        let id = self.id.expect("not taken");
        self.machine.scheduler.set_pinned_value(id, index, value);
    }

    fn take(mut self) -> Vec<Value> {
        let id = self.id.take().expect("not taken");
        self.machine.scheduler.unpin_values(id)
    }
}

#[cfg(stackless)]
impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.machine.scheduler.unpin_values(id);
        }
    }
}

/// Values kept alive, and updated when the collector moves them, until this is
/// dropped or taken. Native roots are a stack, so pins must be released in
/// reverse order.
#[cfg(not(stackless))]
struct Pinned<'m> {
    machine: &'m Machine,
    values: Box<[UnsafeCell<Value>]>,
    /// The heights of the root stack before and after pinning.
    mark: usize,
    end: usize,
    _not_send: PhantomData<*mut Value>,
}

#[cfg(not(stackless))]
impl Pinned<'_> {
    fn get(&self, index: usize) -> Value {
        // SAFETY: the collector writes the slot only while this thread is
        // inside the runtime.
        unsafe { *self.values[index].get() }
    }

    fn set(&mut self, index: usize, value: Value) {
        *self.values[index].get_mut() = value;
    }

    fn take(self) -> Vec<Value> {
        (0..self.values.len()).map(|i| self.get(i)).collect()
    }
}

#[cfg(not(stackless))]
impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        let worker = self.machine.worker();
        debug_assert_eq!(
            worker.external_root_mark(),
            self.end,
            "pins must be released in reverse order"
        );
        worker.pop_external_roots_to(self.mark);
    }
}

#[cfg(stackless)]
impl Machine {
    /// # Safety
    /// `worker` must stay valid and in place for the life of the machine, and
    /// be used by one thread only.
    pub(crate) unsafe fn new(scheduler: Arc<Scheduler>, worker: *mut OSWorker) -> Self {
        Self {
            scheduler,
            worker,
            started: Cell::new(false),
        }
    }

    /// Returns whether a root task was started since the last call.
    pub(crate) fn take_started(&self) -> bool {
        self.started.replace(false)
    }

    fn pin(&self, values: Vec<Value>) -> Pinned<'_> {
        Pinned {
            machine: self,
            id: Some(self.scheduler.pin_values(values)),
        }
    }

    /// Runs `trampoline` as a task.
    ///
    /// # Safety
    /// `trampoline` must be a trampoline of the registered program.
    async unsafe fn run(
        &self,
        trampoline: TrampolineFn,
        args: Vec<Value>,
        type_args: Vec<Value>,
    ) -> Result<Value, Thrown> {
        let id = unsafe { self.scheduler.spawn_root_task(trampoline, args, type_args) };
        self.started.set(true);
        self.wait(id).await
    }

    /// Waits for a root task, and cancels it if the wait is dropped.
    pub(crate) async fn wait(&self, id: RootTaskId) -> Result<Value, Thrown> {
        struct CancelOnDrop<'m>(&'m Machine, Option<RootTaskId>);
        impl Drop for CancelOnDrop<'_> {
            fn drop(&mut self) {
                if let Some(id) = self.1 {
                    self.0.scheduler.cancel_root_task(id);
                }
            }
        }
        let mut guard = CancelOnDrop(self, Some(id));
        let outcome = std::future::poll_fn(|_| match self.scheduler.take_root_outcome(id) {
            Some(outcome) => std::task::Poll::Ready(outcome),
            None => std::task::Poll::Pending,
        })
        .await;
        guard.1 = None;
        match outcome {
            RootTaskOutcome::Returned(value) => Ok(value),
            RootTaskOutcome::Threw { value, context } => Err((value, context)),
            RootTaskOutcome::Pending => unreachable!("only finished outcomes are taken"),
        }
    }
}

#[cfg(not(stackless))]
impl Machine {
    /// # Safety
    /// `worker` must stay valid and in place for the life of the machine, and
    /// be used by one thread only.
    pub(crate) unsafe fn new(scheduler: Arc<Scheduler>, worker: *mut OSWorker) -> Self {
        Self { scheduler, worker }
    }

    fn pin(&self, values: Vec<Value>) -> Pinned<'_> {
        let values: Box<[UnsafeCell<Value>]> = values.into_iter().map(UnsafeCell::new).collect();
        let worker = self.worker();
        let mark = worker.external_root_mark();
        for slot in &values {
            // SAFETY: the box does not move, and the slots are popped on drop.
            unsafe {
                if !(*slot.get()).is_omitted() {
                    worker.push_external_value_root(slot.get());
                }
            }
        }
        Pinned {
            machine: self,
            end: worker.external_root_mark(),
            values,
            mark,
            _not_send: PhantomData,
        }
    }

    /// Runs `trampoline` as a task, and returns once it has ended.
    ///
    /// # Safety
    /// `trampoline` must be a trampoline of the registered program.
    unsafe fn run(
        &self,
        trampoline: TrampolineFn,
        args: Vec<Value>,
        type_args: Vec<Value>,
    ) -> std::future::Ready<Result<Value, Thrown>> {
        let args = self.pin(args);
        let type_args = self.pin(type_args);
        let worker = self.worker();
        let slots = |pinned: &Pinned<'_>| -> (*const Value, usize) {
            match pinned.values.len() {
                0 => (ptr::null(), 0),
                len => (pinned.values.as_ptr().cast(), len),
            }
        };
        let (args_ptr, argc) = slots(&args);
        let (ta_ptr, ta_len) = slots(&type_args);
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        let value = unsafe {
            self.scheduler
                .run_root_task_with_type_args(worker, trampoline, args_ptr, argc, ta_ptr, ta_len)
        };
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        let value = {
            let prev_direct_tid = worker.replace_direct_task_id(0);
            let mut out = Value::NULL;
            let w = ptr::from_mut(worker).cast();
            unsafe { trampoline(w, args_ptr, argc, &raw mut out, ta_ptr, ta_len) };
            worker.replace_direct_task_id(prev_direct_tid);
            out
        };
        std::future::ready(match self.worker().take_exception() {
            Some(thrown) => Err(thrown),
            None => Ok(value),
        })
    }

    /// Runs a call to its end.
    pub(crate) fn block_on<T>(call: impl Future<Output = T>) -> T {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::pin!(call).poll(&mut cx) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => unreachable!("native tasks end before `run` returns"),
        }
    }
}

// ============================================================================
// The call
// ============================================================================

/// Where one argument's value comes from.
pub(crate) enum ArgInput {
    /// Not given: the parameter's default applies.
    Omitted,
    /// Not given, and the parameter has no default.
    Missing,
    /// A JSON value.
    Node(JsonVal),
    /// The text of a command-line flag.
    Flag(String),
}

/// What a command line or a host asks a program to do.
pub(crate) enum Request<'t> {
    /// Call the function with one input per parameter.
    Call(&'t ExportedFunc, Vec<ArgInput>),
    /// Print this help (no trailing newline).
    Help(String),
    /// Report this usage error.
    Refuse(String),
}

impl<'t> Request<'t> {
    /// What the command line `args` (without the program name) asks for.
    ///
    /// # Safety
    /// `dispatch` and `table` must be the static tables of one compiled program.
    pub(crate) unsafe fn packed(
        dispatch: &'t PackDispatch,
        table: &'t ExportTable,
        prog_name: &str,
        args: &[String],
    ) -> Self {
        match unsafe { resolve_target(dispatch, table, prog_name, args) } {
            CliTarget::Help(usage) => Self::Help(usage),
            CliTarget::Error(message) => Self::Refuse(message),
            CliTarget::Call {
                func,
                subcommand,
                args,
            } => match cli_inputs(unsafe { exported_params(func) }, args) {
                Ok(Some(inputs)) => Self::Call(func, inputs),
                Ok(None) => Self::Help(unsafe { func_usage(prog_name, subcommand, func) }),
                Err(message) => Self::Refuse(message),
            },
        }
    }
}

impl Machine {
    #[allow(clippy::mut_from_ref)]
    pub(crate) fn worker(&self) -> &mut OSWorker {
        // SAFETY: `new` requires a valid worker that one thread uses. No
        // reference is held while BAML code runs.
        unsafe { &mut *self.worker }
    }

    /// Does what `request` asks for. The program must be initialized, because
    /// `FromJson` hooks can read its globals.
    ///
    /// # Safety
    /// A function to call must belong to the registered program.
    pub(crate) async unsafe fn answer(
        &self,
        request: Request<'_>,
        format: ResultFormat,
    ) -> Result<CallResult, Failure> {
        match request {
            Request::Call(func, inputs) => unsafe { self.call(func, inputs, format) }.await,
            Request::Help(usage) => Ok(CallResult {
                json: None,
                display: Some(usage),
            }),
            Request::Refuse(message) => Err(Failure::new(FailureKind::Arguments, message)),
        }
    }

    /// Decodes `inputs` (one per parameter), runs `func`, and renders its
    /// result.
    ///
    /// # Safety
    /// `func` must point into the static export table of the registered program.
    async unsafe fn call(
        &self,
        func: &ExportedFunc,
        inputs: Vec<ArgInput>,
        format: ResultFormat,
    ) -> Result<CallResult, Failure> {
        let params = unsafe { exported_params(func) };
        // The collector refuses `OMITTED` in a root, so it is filled in last.
        let mut args = self.pin(vec![Value::NULL; params.len()]);
        let mut omitted = Vec::new();
        for (i, (param, input)) in params.iter().zip(inputs).enumerate() {
            if matches!(input, ArgInput::Omitted) {
                omitted.push(i);
                continue;
            }
            match self.decode_arg(param, input).await {
                Ok(value) => args.set(i, value),
                Err(message) => return Err(Failure::new(FailureKind::Arguments, message)),
            }
        }
        let mut args = args.take();
        for i in omitted {
            args[i] = Value::OMITTED;
        }
        match unsafe { self.run(func.trampoline.get(), args, Vec::new()) }.await {
            Ok(value) => self.render(value, format).await.map_err(|message| {
                Failure::new(
                    FailureKind::Render,
                    format!("failed to format return value: {message}"),
                )
            }),
            Err(thrown) => Err(self.failure(FailureKind::Uncaught, thrown).await),
        }
    }

    // ------------------------------------------------------------------
    // Arguments
    // ------------------------------------------------------------------

    async fn decode_arg(&self, param: &ExportedParam, input: ArgInput) -> Result<Value, String> {
        let name = param_name(param);
        let ty = param.ty.get();
        match input {
            ArgInput::Omitted => unreachable!("not decoded"),
            ArgInput::Missing => Err(format!("missing required parameter `--{name}`")),
            ArgInput::Node(node) => self
                .decode(&node, ty)
                .await
                .map_err(|e| format!("invalid value for parameter `{name}`: {e}")),
            ArgInput::Flag(raw) => self
                .decode_flag(&raw, ty)
                .await
                .map_err(|e| format!("invalid value for `--{name}`: {e}")),
        }
    }

    /// Reads a flag's text: the first step of its plan that succeeds wins.
    async fn decode_flag(&self, raw: &str, ty: *const TypeObject) -> Result<Value, String> {
        // SAFETY: export table types are static.
        let plan = unsafe { plan_value(raw, ty) };
        let mut last_error = String::new();
        for step in &plan.steps {
            let result = if let CliStep::Json(json_ty) = step {
                match parse_json(raw) {
                    Ok(node) => {
                        // SAFETY: the plan was made for `ty`.
                        let ty = unsafe { json_step_type(self.worker(), json_ty, ty) };
                        self.decode(&node, ty).await
                    }
                    Err(e) => Err(format!("invalid JSON: {e}")),
                }
            } else {
                step.value(self.worker(), raw)
                    .expect("only JSON steps need a decoder")
            };
            match result {
                Ok(value) => return Ok(value),
                Err(e) => last_error = e,
            }
        }
        Err(plan.error.unwrap_or(last_error))
    }

    /// Decodes a JSON value as `ty`, which is null or never freed.
    async fn decode(&self, node: &JsonVal, ty: *const TypeObject) -> Result<Value, String> {
        if let Some(scalar) = try_decode_scalar(self.worker(), node, ty) {
            return Ok(scalar);
        }
        if let Some(codec) = full_codec() {
            let mut step = HookStepOut::ZERO;
            let status = unsafe { (codec.start_parse)(self.worker(), node, ty, &mut step) };
            return match self.drive(codec, status, step).await {
                Ok(value) => Ok(value),
                Err((exc, _)) => Err(self.error_text(exc).await),
            };
        }
        let ty = if ty.is_null() {
            &RealizedTy::Unknown
        } else {
            // SAFETY: parameter types are static and planned types are interned.
            unsafe { &(*ty).ty }
        };
        decode_value_lean(self.worker(), node, ty, 0)
    }

    // ------------------------------------------------------------------
    // Results
    // ------------------------------------------------------------------

    async fn render(&self, value: Value, format: ResultFormat) -> Result<CallResult, String> {
        if value.is_null() {
            return Ok(CallResult {
                json: format.json.then(|| "null".to_owned()),
                display: None,
            });
        }
        let plain = plain_text(value);
        if !format.json && plain.is_some() {
            return Ok(CallResult {
                json: None,
                display: plain,
            });
        }
        let json = self.json_text(value).await?;
        let display = match (format.display, plain) {
            (false, _) => None,
            (true, Some(text)) => Some(text),
            (true, None) if format.json => Some(json.clone()),
            (true, None) => {
                return Ok(CallResult {
                    json: None,
                    display: Some(json),
                });
            }
        };
        Ok(CallResult {
            json: Some(json),
            display,
        })
    }

    async fn json_text(&self, value: Value) -> Result<String, String> {
        if let Some(codec) = full_codec() {
            let mut step = HookStepOut::ZERO;
            let status = unsafe { (codec.start_stringify)(self.worker(), value, &mut step) };
            return match self.drive(codec, status, step).await {
                Ok(text) => unsafe { read_str(text) }
                    .map(str::to_owned)
                    .ok_or_else(|| "JSON stringify returned non-string".to_owned()),
                Err((exc, _)) => Err(self.error_text(exc).await),
            };
        }
        let mut json = String::new();
        unsafe { encode_value_json_lean(self.worker(), value, &mut json) }?;
        Ok(json)
    }

    // ------------------------------------------------------------------
    // Errors
    // ------------------------------------------------------------------

    /// The failure for an uncaught exception.
    pub(crate) async fn failure(&self, kind: FailureKind, (exc, ctx): Thrown) -> Failure {
        if let Some(exit_code) = exit_code(self.worker(), exc) {
            return Failure {
                kind: FailureKind::Exit,
                message: String::new(),
                context: None,
                exit_code,
            };
        }
        let ctx = self.pin(vec![ctx]);
        let mut failure = Failure::new(kind, self.error_text(exc).await);
        if !ctx.get(0).is_null() {
            let text = self.context_text(&ctx, &failure.message).await;
            let text = text.trim();
            if !text.is_empty() && text != failure.message.trim() {
                failure.context = Some(text.to_owned());
            }
        }
        failure
    }

    /// The text of a `baml.errors.Context`. Without a usable `to_string` (as in
    /// a program built with `--no-stdlib`), its stack traces and causes are
    /// printed directly, so that chained errors are not lost.
    async fn context_text(&self, ctx: &Pinned<'_>, message: &str) -> String {
        // SAFETY: `ctx` is live.
        let bare = unsafe { instance_class_ref(ctx.get(0)) }.is_some()
            && to_string_hook(self.worker(), ctx.get(0)).is_none();
        if !bare && let Some(text) = self.text(ctx.get(0)).await {
            return text;
        }
        // The oldest cause comes first and the context itself last.
        let mut errors = Vec::new();
        let mut traces = Vec::new();
        let mut cur = ctx.get(0);
        while !cur.is_null() && errors.len() < 32 {
            let slot = |i| unsafe { read_inst_slot(cur, i) }.unwrap_or(Value::NULL);
            errors.push(slot(0));
            traces.push(unsafe { format_stack_trace_value(slot(1)) });
            cur = slot(2);
        }
        let errors = self.pin(errors);
        let mut out = String::new();
        for (i, trace) in traces.iter().enumerate().rev() {
            if !trace.is_empty() {
                out.push_str(trace);
                out.push('\n');
            }
            if i > 0 {
                out.push_str(&self.error_text(errors.get(i)).await);
                out.push_str("\n\nDuring handling of the above error, another error occurred:\n\n");
            } else if traces.len() > 1 {
                out.push_str(message);
            }
        }
        out
    }

    async fn error_text(&self, exc: Value) -> String {
        self.text(exc)
            .await
            .unwrap_or_else(|| "<unprintable exception>".to_owned())
    }

    /// The text of a value; `None` if one of its `ToString` hooks throws.
    async fn text(&self, value: Value) -> Option<String> {
        let text = if let Some(codec) = full_codec() {
            let mut step = HookStepOut::ZERO;
            let status = unsafe { (codec.start_to_string)(self.worker(), value, &mut step) };
            self.drive(codec, status, step).await
        } else if let Some((hook, type_args)) = to_string_hook(self.worker(), value) {
            unsafe { self.run(hook, vec![value], type_args) }.await
        } else {
            // SAFETY: `value` is live.
            return Some(unsafe { format_value_display_lean(self.worker(), value) });
        };
        unsafe { read_str(text.ok()?) }.map(str::to_owned)
    }

    // ------------------------------------------------------------------
    // Resumable operations
    // ------------------------------------------------------------------

    /// Finishes a resumable operation whose first step gave `status` and
    /// `step`, and runs each hook call it asks for as a task.
    async fn drive(
        &self,
        codec: FullCodec,
        mut status: u8,
        mut step: HookStepOut,
    ) -> Result<Value, Thrown> {
        while status != HOOK_STEP_DONE {
            #[allow(clippy::cast_possible_truncation)]
            let argc = (step.argc as usize).min(step.args.len());
            let args = step.args[..argc].to_vec();
            // SAFETY: the step wrote a live array of type objects.
            let type_args = unsafe { step_type_args(&step) };
            // SAFETY: the step's `fn_ptr` is a compiled `TrampolineFn`.
            let hook: TrampolineFn = unsafe { std::mem::transmute(step.fn_ptr.get()) };
            let saved = self.pin(vec![step.state_or_result, step.roots]);
            let result = unsafe { self.run(hook, args, type_args) }.await;
            if status == HOOK_STEP_TAIL_CALL {
                return result;
            }
            let returned = result.unwrap_or_else(|(exc, ctx)| {
                self.worker().rethrow_exception(exc, ctx);
                Value::NULL
            });
            let (state, roots) = (saved.get(0), saved.get(1));
            drop(saved);
            step = HookStepOut::ZERO;
            status = unsafe { (codec.resume)(self.worker(), state, roots, returned, &mut step) };
        }
        match self.worker().take_exception() {
            Some(thrown) => Err(thrown),
            None => Ok(step.state_or_result),
        }
    }
}

unsafe fn step_type_args(step: &HookStepOut) -> Vec<Value> {
    #[allow(clippy::cast_possible_truncation)]
    let count = step.type_arg_count as usize;
    if count == 0 {
        return Vec::new();
    }
    let array = value_as_raw_ptr(step.type_args_arr).cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(array) };
    let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
    (0..count.min(len))
        .map(|i| unsafe { (*data.add(i)).get_relaxed() })
        .collect()
}

/// The `ToString` hook of a class instance, and the type arguments to call it
/// with.
fn to_string_hook(worker: &OSWorker, value: Value) -> Option<(TrampolineFn, Vec<Value>)> {
    // SAFETY: `value` is live.
    let cls = unsafe { instance_class_ref(value) }?;
    let hook = lookup_class_hook(worker, cls, HookKind::ToString)?;
    let type_args = if unsafe { value_layout(value) } == Some(ObjectLayout::Instance) {
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(value)) };
        (0..usize::from(*cls.type_args()))
            .map(|i| unsafe { (*slots.add(i)).get_relaxed() })
            .collect()
    } else {
        Vec::new()
    };
    // SAFETY: class hook adapters are `TrampolineFn`s.
    Some((
        unsafe { std::mem::transmute::<*const u8, TrampolineFn>(hook) },
        type_args,
    ))
}

/// The text a program prints for a bool, int, float, or string result.
fn plain_text(value: Value) -> Option<String> {
    if let Some(b) = value.as_boolean() {
        Some(b.to_string())
    } else if let Some(n) = value.as_int() {
        Some(n.to_string())
    } else if let Some(f) = value.as_float() {
        Some(format_float(f))
    } else {
        // SAFETY: `value` is live.
        unsafe { read_str(value) }.map(str::to_owned)
    }
}

/// If `exc` is a `baml.panics.Exit`, its `code`.
fn exit_code(worker: &OSWorker, exc: Value) -> Option<i32> {
    let exit_cls = worker.runtime().well_known_class(WellKnownClass::Exit)?;
    // SAFETY: `exc` is a live value.
    if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
        return None;
    }
    // SAFETY: an instance value points at an `InstanceObject`.
    let inst = unsafe { exc.as_ptr()?.cast::<InstanceObject>().as_ref() };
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

/// Decodes a simple scalar parameter (`null`, `bool`, `int`, `float`,
/// `string`) without starting a resumable decode. `None` on a mismatch, so
/// that the decoder reports the error.
fn try_decode_scalar(
    worker: &mut OSWorker,
    node: &JsonVal,
    ty: *const TypeObject,
) -> Option<Value> {
    if ty.is_null() {
        return None;
    }
    // SAFETY: parameter types are static and planned types are interned.
    let ty = unsafe { &(*ty).ty };
    #[allow(clippy::cast_precision_loss)]
    match (ty, node) {
        (RealizedTy::Null, JsonVal::Null) => Some(Value::NULL),
        (RealizedTy::Bool, JsonVal::Bool(b)) => Some(Value::boolean(*b)),
        (RealizedTy::Int, JsonVal::Int(n)) => Some(Value::int(*n)),
        (RealizedTy::Float, JsonVal::Float(f)) => Some(Value::float(*f)),
        (RealizedTy::Float, JsonVal::Int(n)) => Some(Value::float(*n as f64)),
        (RealizedTy::String, JsonVal::String(s)) => Some(worker.alloc_string_val(s)),
        _ => None,
    }
}

/// One input per parameter, or `None` if `args` ask for help.
pub(crate) fn cli_inputs(
    params: &[ExportedParam],
    args: &[String],
) -> Result<Option<Vec<ArgInput>>, String> {
    let (flags, json_args) = match scan_args(params, args)? {
        CliScan::Help => return Ok(None),
        CliScan::Args { flags, json_args } => (flags, json_args),
    };
    let mut nodes = vec![None; params.len()];
    if let Some(raw) = json_args {
        let parsed = parse_json(&raw).map_err(|e| format!("invalid `--json-args` JSON: {e}"))?;
        let JsonVal::Object(entries) = parsed else {
            return Err("`--json-args` must be a JSON object".into());
        };
        for (key, node) in entries {
            let Some(idx) = params.iter().position(|p| param_name(p) == key) else {
                return Err(format!("unknown parameter `{key}` in `--json-args`"));
            };
            nodes[idx] = Some(node);
        }
    }
    let inputs = params.iter().zip(flags).zip(nodes);
    Ok(Some(
        inputs
            .map(|((param, flag), node)| match (flag, node) {
                (Some(raw), _) => ArgInput::Flag(raw),
                (None, Some(node)) => ArgInput::Node(node),
                (None, None) if param.has_default != 0 => ArgInput::Omitted,
                (None, None) => ArgInput::Missing,
            })
            .collect(),
    ))
}
