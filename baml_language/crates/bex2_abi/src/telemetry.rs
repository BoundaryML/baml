//! Optional native observations. Values are borrowed from a running mutator
//! and must be consumed synchronously without entering BAML or triggering GC.

use bex2_heap_types::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceOutcome {
    Return,
    Error,
    Panic,
    Cancelled,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum TraceRaise {
    Runtime,
    Throw,
    Rethrow,
    Await,
    AwaitCancelled,
}

/// Wire values passed by compiled code when beginning an invocation.
pub const TRACE_AUTO: u8 = 0;
pub const TRACE_MODEL: u8 = 1;
pub const TRACE_HIDDEN: u8 = 2;
pub const TRACE_TIMING: u8 = 3;
pub const TRACE_SPAN: u8 = 4;
pub const TRACE_RICH: u8 = 5;
pub const TRACE_EMPTY: u8 = 6;
pub const TRACE_MODEL_INVOKE: u8 = 7;

pub trait RuntimeTelemetry: Send + Sync {
    fn enter(&self, task: usize, function: usize, caller_pc: usize, kind: u8) -> u64;
    fn tail(&self, task: usize, frame: u64);
    /// The value is valid only during this call on its owning mutator.
    unsafe fn exit(&self, task: usize, frame: u64, outcome: TraceOutcome, value: Value);
    /// The value is valid only during this call on its owning mutator.
    unsafe fn log(&self, _task: usize, _function: usize, _level: u8, _value: Value) {}
    fn wants_inputs(&self, _task: usize, _frame: u64) -> bool {
        false
    }
    /// Argument slots belong to the invoking mutator.
    unsafe fn inputs(&self, _task: usize, _frame: u64, _args: &[Value], _type_args: &[Value]) {}
    fn unwind(&self, task: usize, caught: bool, raise: TraceRaise);
    fn select(&self, task: usize, selection: Option<TraceSelection>);
    fn take_selection(&self, task: usize) -> bool;
    fn reserve_id(&self) -> u64;
    fn current_id(&self, task: usize) -> Option<u64>;
    fn current_context(&self, task: usize) -> TraceContext;
    fn settings(&self, task: usize) -> Option<TraceSelection>;
    fn begin_hook(&self, _task: usize) -> Option<TraceSelection> {
        None
    }
    fn apply_hook(&self, _task: usize, _selection: Option<TraceSelection>) {}
    fn manual_has_recorded_id(&self) -> bool {
        true
    }
    fn manual_closed(&self, span: u64) -> bool;
    fn manual_activate(&self, task: usize, span: u64) -> bool;
    /// Inputs are rooted on the caller and may only be read synchronously.
    unsafe fn manual_start(
        &self,
        task: usize,
        name: &str,
        inputs: Value,
        parent: Option<u64>,
        options: &TraceSelection,
    ) -> Option<u64>;
    /// The captured value is readable only during the call.
    unsafe fn manual_finish(&self, span: u64, outcome: Option<TraceOutcome>, value: Value);
    fn spawn(&self, parent: usize, child: usize);
    fn park(&self, _task: usize) {}
    fn resume(&self, _task: usize) {}
    /// The winning settlement is about to publish its terminal state.
    fn future_failed(&self, _task: usize, _settlement: u64) {}
    /// The scheduler is delivering an exception from a settled future.
    fn await_failed(&self, _task: usize, _settlement: u64) {}
    fn complete(&self, task: usize, outcome: TraceOutcome);
    fn http_open(
        &self,
        _task: usize,
        _request: &bex2_heap_types::http_trace::HttpRequest<'_>,
    ) -> Option<u64> {
        None
    }
    fn http_event(&self, _span: u64, _event: &bex2_heap_types::http_trace::HttpEvent<'_>) {}
    fn gc(&self, _start_ns: u64, _end_ns: u64, _stats: bex2_heap::GcStats) {}
    fn finish(&self, _outcome: Option<TraceOutcome>) -> Option<String> {
        None
    }
}

/// Portable subset of invocation controls. Attached options own Rust values,
/// so pending state may survive a scheduler switch without keeping GC roots.
#[derive(Clone, Default)]
pub struct TraceSelection {
    pub mode: Option<u8>,
    pub inputs: Option<bool>,
    pub context: TraceContextPatch,
    pub output: Option<bool>,
    pub error: Option<bool>,
    pub reservation: Option<u64>,
}

pub const TRACE_SCOPE: u8 = 8;
pub const TRACE_DECLARATION_HOOK: u8 = 9;
pub const TRACE_PASSTHROUGH: u8 = 10;
/// Modifier for functions whose declaration evaluates a BAML trace hook.
pub const TRACE_DYNAMIC_HOOK: u8 = 1 << 7;

/// Runtime operations behind the BAML trace package. Numeric codes are part of
/// the native runtime ABI.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum TraceBuiltin {
    Options = 1,
    ContextOptions,
    SetContext,
    CurrentContext,
    Inspect,
    InspectReserved,
    HookSettings,
    HookEnabled,
    ApplyHook,
    SpanOptions,
    SetMode,
    SetSpan,
    Reserve,
    ReservedId,
    CurrentId,
    Start,
    Id,
    IsClosed,
    Activate,
    Finish,
    Fail,
    FailWithContext,
    Close,
    Passthrough,
    Create,
    InvalidPassthrough,
    InvalidCreate,
    RejectAttachment,
}

impl TraceBuiltin {
    pub fn lookup(class: &str, name: &str) -> Option<Self> {
        Some(match (class, name) {
            ("", "_options") => Self::Options,
            ("", "_context") => Self::ContextOptions,
            ("Options", "_context") => Self::SetContext,
            ("", "current_context") => Self::CurrentContext,
            ("", "_span") => Self::SpanOptions,
            ("Options", "inspect") => Self::Inspect,
            ("ReservedSpan", "inspect") => Self::InspectReserved,
            ("Options", "mode") => Self::SetMode,
            ("Options", "_span") => Self::SetSpan,
            ("Options", "reserve") => Self::Reserve,
            ("ReservedSpan", "id") => Self::ReservedId,
            ("", "current_span_id") => Self::CurrentId,
            ("", "_start_span") => Self::Start,
            ("", "_passthrough") => Self::Passthrough,
            ("", "_create_span") => Self::Create,
            ("Span", "id") => Self::Id,
            ("Span", "is_closed") => Self::IsClosed,
            ("Span", "_activate") => Self::Activate,
            ("Span", "finish") => Self::Finish,
            ("Span", "fail") => Self::Fail,
            ("Span", "fail_with_context") => Self::FailWithContext,
            ("Span", "close") => Self::Close,
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub enum TraceScalar {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

#[derive(Clone, Default)]
pub struct TraceContextPatch {
    pub metadata: std::collections::BTreeMap<String, Option<TraceScalar>>,
    pub distinct_id: Option<String>,
}

#[derive(Clone, Default)]
pub struct TraceContext {
    pub metadata: std::collections::BTreeMap<String, TraceScalar>,
    pub distinct_id: Option<String>,
}
