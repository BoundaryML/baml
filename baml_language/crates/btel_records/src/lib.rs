use std::sync::Arc;

use btel_clock::ClockEpoch;
use btel_types::{
    AwaitDuration, CallPathEdge, CallPathId, ClockDuration, ClockInstant, FunctionId,
    InvocationOutcome, TelemetryId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextReference {
    Unavailable,
    Empty,
    Snapshot(btel_snapshot::CasId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Debug,
    Warn,
    Error,
}

impl LogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

impl<I, V> SpanRecord<I, V> {
    pub fn is_context_observation(&self) -> bool {
        matches!(
            self,
            Self::ManualSpanCompletion(_)
                | Self::ManualSpanAnnouncement(_)
                | Self::ThreadSpanAnnouncement { .. }
                | Self::ThreadSpanCompletion { .. }
                | Self::FunctionSpanAnnouncement { .. }
                | Self::NetworkSpanAnnouncement(_)
                | Self::Log { .. }
        ) || self.completion().is_some()
    }
}

#[derive(Debug)]
pub enum TimingRecord {
    ThreadSelected { thread_id: TelemetryId },
    FunctionTimingCompletion {
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        outcome: InvocationOutcome,
        reentry: bool,
    },
    SysOpTime {
        call_path: CallPathId,
        elapsed: ClockDuration,
    },
}

pub type ThreadName = Arc<Box<str>>;

#[derive(Debug)]
pub enum SpanRecord<InputCapture, ValueCapture> {
    ManualSpanCompletion(Box<ManualSpanCompletion<ValueCapture>>),
    ManualSpanAnnouncement(Box<ManualSpanAnnouncement<InputCapture>>),
    FunctionDefined(Box<btel_types::FunctionMetadata>),
    ThreadSelected {
        thread_id: TelemetryId,
    },
    ContextSelected {
        captured_context: Option<InputCapture>,
    },
    ContextReferenced {
        id: btel_snapshot::CasId,
    },
    ContextCleared,
    Log {
        parent_id: TelemetryId,
        function: FunctionId,
        pc: u32,
        at: ClockInstant,
        level: LogLevel,
        event_name: Option<Arc<str>>,
        captured_data: Option<ValueCapture>,
    },
    ThreadSpanAnnouncement {
        id: TelemetryId,
        parent_id: Option<TelemetryId>,
        spawn_call_path: CallPathId,
        started_at: ClockInstant,
        clock: Arc<ClockEpoch>,
        name: Option<ThreadName>,
    },
    ThreadSpanRunning {
        at: ClockInstant,
    },
    ThreadSpanCompletion {
        id: TelemetryId,
        parent_id: Option<TelemetryId>,
        spawn_call_path: CallPathId,
        started_at: ClockInstant,
        completed_at: ClockInstant,
        outcome: InvocationOutcome,
        clock: Arc<ClockEpoch>,
        name: Option<ThreadName>,
    },
    SpanUsage(Box<SpanUsage>),
    ThreadSpanError {
        captured_error: Option<ValueCapture>,
    },
    NetworkSpanAnnouncement(Box<NetworkAnnouncement<InputCapture>>),
    NetworkEvent(Box<NetworkEventRecord<ValueCapture>>),
    NetworkSpanCompletion(Box<NetworkCompletion<ValueCapture>>),
    FunctionSpanAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        captured_inputs: Option<InputCapture>,
        captured_type_args: Option<InputCapture>,
    },
    FunctionSpanCompletionOk {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionOkNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionOkReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionOkReentryNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionErrored {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionErroredNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionErroredReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionErroredReentryNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionCancelled {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    FunctionSpanCompletionPanicked {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionCancelledNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    FunctionSpanCompletionPanickedNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionCancelledReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    FunctionSpanCompletionPanickedReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    FunctionSpanCompletionCancelledReentryNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    FunctionSpanCompletionPanickedReentryNeedsAnnouncement {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionOk {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionOkReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionErrored {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionErroredReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionCancelled {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    LateFunctionSpanCompletionPanicked {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    LateFunctionSpanCompletionCancelledReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },

    LateFunctionSpanCompletionPanickedReentry {
        id: TelemetryId,
        parent_id: TelemetryId,
        call_path: CallPathId,
        entered_at: ClockInstant,
        exited_at: ClockInstant,
        await_time: AwaitDuration,
        captured_value: Option<ValueCapture>,
    },
    CallPathDefined {
        call_path: CallPathId,
        parent_call_path: CallPathId,
        visible_caller: Option<FunctionId>,
        caller_pc: u32,
        callee: FunctionId,
        edge: CallPathEdge,
    },
    ErrorRaiseOrigin {
        raise_id: TelemetryId,
        origin: RaiseOrigin,
    },
    ErrorRaiseStack(Box<RaiseStack>),
    ErrorRaised {
        raise_id: TelemetryId,
        raised_at: ClockInstant,
        kind: RaiseKind,
        function: Option<FunctionId>,
        pc: Option<u32>,
        raise_call: Option<TelemetryId>,
        raise_frame_may_promote: bool,
        call_path: CallPathId,
        frame_count: u32,
    },
    ErrorRaisedAndEnded {
        raise_id: TelemetryId,
        raised_at: ClockInstant,
        kind: RaiseKind,
        function: Option<FunctionId>,
        pc: u32,
        call_path: CallPathId,
        frame_count: u32,
        result: UnwindResult,
        handler_function: Option<FunctionId>,
        handler_pc: u32,
        unwound_frames: u32,
    },
    ErrorRaiseFrameCompleted {
        raise_id: TelemetryId,
    },
    ErrorUnwindEnded {
        raise_id: TelemetryId,
        result: UnwindResult,
        handler_function: Option<FunctionId>,
        handler_pc: Option<u32>,
        unwound_frames: u32,
    },
}

#[derive(Debug)]
pub struct ManualSpanAnnouncement<I> {
    pub id: TelemetryId,
    pub parent_id: TelemetryId,
    pub call_path: CallPathId,
    pub entered_at: ClockInstant,
    pub captured_inputs: Option<I>,
    pub captured_type_args: Option<I>,
}

#[derive(Debug)]
pub struct ManualSpanCompletion<V> {
    pub await_time: AwaitDuration,
    pub id: TelemetryId,
    pub parent_id: TelemetryId,
    pub call_path: CallPathId,
    pub entered_at: ClockInstant,
    pub exited_at: ClockInstant,
    pub outcome: Option<InvocationOutcome>,
    pub requires_announcement: bool,
    pub captured_value: Option<V>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanUsage {
    pub node: TelemetryId,
    pub entries: Vec<ModelUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUsage {
    pub provider: Box<str>,
    pub model: Option<Box<str>>,
    pub calls: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug)]
pub struct NetworkAnnouncement<InputCapture> {
    pub id: TelemetryId,
    pub parent_id: TelemetryId,
    pub call_path: CallPathId,
    pub started_at: ClockInstant,
    pub method: Box<str>,
    pub url: Box<str>,
    pub request: Option<InputCapture>,
}

#[derive(Debug)]
pub struct NetworkEventRecord<ValueCapture> {
    pub span: TelemetryId,
    pub name: NetworkEventName,
    pub at: ClockInstant,
    pub payload: Option<ValueCapture>,
}

#[derive(Debug)]
pub struct NetworkCompletion<ValueCapture> {
    pub span: TelemetryId,
    pub completed_at: ClockInstant,
    pub outcome: InvocationOutcome,
    pub error: Option<ValueCapture>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkEventName {
    Connection,
    Data,
    End,
    Await,
    Close,
    Drop,
    Other(Arc<str>),
}

impl NetworkEventName {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Connection => "connection",
            Self::Data => "data",
            Self::End => "end",
            Self::Await => "await",
            Self::Close => "close",
            Self::Drop => "drop",
            Self::Other(name) => name,
        }
    }
}

pub const NO_PC: u32 = u32::MAX;

#[derive(Debug)]
pub struct RaiseStack {
    pub raise_id: TelemetryId,
    pub frames: Vec<ErrorFrame>,
    pub inherited: Vec<InheritedFrame>,
    pub inherited_count: u32,
}

pub const MAX_ERROR_FRAMES: usize = 64;
pub const MAX_INHERITED_FRAMES: usize = 16;
pub const MAX_INHERITED_TEXT_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaiseKind {
    Throw,
    Rethrow,
    PanicRethrow,
    Await,
    AwaitCancelled,
    NativeBoundary,
    HostBoundary,
    Runtime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaiseOrigin {
    Fresh,
    Proven {
        origin: TelemetryId,
        previous: Option<TelemetryId>,
        via: OriginVia,
    },
    Ambiguous {
        candidates: u32,
        via: OriginVia,
    },
    Unresolved {
        reason: UnresolvedOrigin,
        via: OriginVia,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginVia {
    Rethrow,
    Await,
    Normalization,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnresolvedOrigin {
    NoLanding,
    LandingsEvicted,
    FutureLinkMissing,
    FutureLinkEvicted,
    NoFuture,
    SourceNotRecorded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginEvidence {
    Known(TelemetryId),
    Ambiguous(u32),
    Unresolved(UnresolvedOrigin),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FutureErrorLink {
    pub raise: TelemetryId,
    pub origin: OriginEvidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FutureErrorLookup {
    Found(FutureErrorLink),
    Missing,
    PossiblyEvicted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorFrame {
    pub function: Option<FunctionId>,
    pub pc: Option<u32>,
    pub native: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InheritedFrame {
    pub function_name: String,
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnwindResult {
    Caught,
    Unhandled,
    EscapedToNative,
    Aborted,
}

const _: () =
    assert!(std::mem::size_of::<TimingRecord>() <= btel_settings::layout::TIMING_RECORD_MAX_BYTES);
const _: () = assert!(
    std::mem::size_of::<SpanRecord<btel_snapshot::Snapshot, btel_snapshot::Snapshot>>()
        <= btel_settings::layout::SPAN_RECORD_MAX_BYTES
);

#[cfg(test)]
mod layout_tests {
    use std::mem::{align_of, size_of};

    use super::*;

    #[test]
    fn error_variants_keep_the_span_slot() {
        type Span = SpanRecord<btel_snapshot::Snapshot, btel_snapshot::Snapshot>;
        assert_eq!(size_of::<Span>(), 56);
        assert_eq!(align_of::<Span>(), 8);
        assert_eq!(size_of::<TimingRecord>(), 32);
        assert_eq!(size_of::<Box<RaiseStack>>(), 8);
        assert_eq!(size_of::<Option<ThreadName>>(), 8);
    }

    #[test]
    fn an_announcement_gives_up_its_inputs_then_its_type_args() {
        let id = btel_types::allocate_telemetry_id();
        let mut record = SpanRecord::<u8, u8>::FunctionSpanAnnouncement {
            id,
            parent_id: id,
            call_path: CallPathId::ROOT,
            entered_at: ClockInstant::from_ticks(1),
            captured_inputs: Some(1),
            captured_type_args: Some(2),
        };
        assert_eq!(record.take_capture(), Some(1));
        assert_eq!(record.take_capture(), Some(2));
        assert_eq!(record.take_capture(), None);
    }

    #[test]
    fn owned_announcement_transfers_inputs_and_types() {
        let id = btel_types::allocate_telemetry_id();
        let mut record =
            SpanRecord::<u8, u8>::ManualSpanAnnouncement(Box::new(ManualSpanAnnouncement {
                id,
                parent_id: id,
                call_path: CallPathId::ROOT,
                entered_at: ClockInstant::from_ticks(1),
                captured_inputs: Some(1),
                captured_type_args: Some(2),
            }));
        assert_eq!(record.captures().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(record.take_capture(), Some(1));
        assert_eq!(record.take_capture(), Some(2));
        assert_eq!(record.take_capture(), None);
        assert_eq!(record.captures().count(), 0);
    }
}

const _: fn() = || {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<TimingRecord>();
    send_sync::<SpanRecord<btel_snapshot::Snapshot, btel_snapshot::Snapshot>>();
};

#[derive(Debug)]
pub struct FunctionCompletionRef<'a, V> {
    pub id: TelemetryId,
    pub parent_id: TelemetryId,
    pub call_path: CallPathId,
    pub entered_at: ClockInstant,
    pub exited_at: ClockInstant,
    pub await_time: AwaitDuration,
    pub outcome: InvocationOutcome,
    pub reentry: bool,
    pub requires_announcement: bool,
    pub late: bool,
    pub captured_value: Option<&'a V>,
}
impl<I, V> SpanRecord<I, V> {
    pub fn completion(&self) -> Option<FunctionCompletionRef<'_, V>> {
        match self {
            Self::FunctionSpanCompletionOk {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: false,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionOkNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: false,
                requires_announcement: true,
                late: false,
            }),
            Self::FunctionSpanCompletionOkReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: true,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionOkReentryNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: true,
                requires_announcement: true,
                late: false,
            }),
            Self::FunctionSpanCompletionErrored {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: false,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionErroredNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: false,
                requires_announcement: true,
                late: false,
            }),
            Self::FunctionSpanCompletionErroredReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: true,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionErroredReentryNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: true,
                requires_announcement: true,
                late: false,
            }),
            Self::FunctionSpanCompletionCancelled {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: false,
                requires_announcement: false,
                late: false,
            }),

            Self::FunctionSpanCompletionPanicked {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: false,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionCancelledNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: false,
                requires_announcement: true,
                late: false,
            }),

            Self::FunctionSpanCompletionPanickedNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: false,
                requires_announcement: true,
                late: false,
            }),
            Self::FunctionSpanCompletionCancelledReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: true,
                requires_announcement: false,
                late: false,
            }),

            Self::FunctionSpanCompletionPanickedReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: true,
                requires_announcement: false,
                late: false,
            }),
            Self::FunctionSpanCompletionCancelledReentryNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: true,
                requires_announcement: true,
                late: false,
            }),

            Self::FunctionSpanCompletionPanickedReentryNeedsAnnouncement {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: true,
                requires_announcement: true,
                late: false,
            }),
            Self::LateFunctionSpanCompletionOk {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: false,
                requires_announcement: false,
                late: true,
            }),
            Self::LateFunctionSpanCompletionOkReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Ok,
                reentry: true,
                requires_announcement: false,
                late: true,
            }),
            Self::LateFunctionSpanCompletionErrored {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: false,
                requires_announcement: false,
                late: true,
            }),
            Self::LateFunctionSpanCompletionErroredReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Errored,
                reentry: true,
                requires_announcement: false,
                late: true,
            }),
            Self::LateFunctionSpanCompletionCancelled {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: false,
                requires_announcement: false,
                late: true,
            }),

            Self::LateFunctionSpanCompletionPanicked {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: false,
                requires_announcement: false,
                late: true,
            }),
            Self::LateFunctionSpanCompletionCancelledReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Cancelled,
                reentry: true,
                requires_announcement: false,
                late: true,
            }),

            Self::LateFunctionSpanCompletionPanickedReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            } => Some(FunctionCompletionRef {
                id: *id,
                parent_id: *parent_id,
                call_path: *call_path,
                entered_at: *entered_at,
                exited_at: *exited_at,
                await_time: *await_time,
                captured_value: captured_value.as_ref(),
                outcome: InvocationOutcome::Panicked,
                reentry: true,
                requires_announcement: false,
                late: true,
            }),
            _ => None,
        }
    }
}

macro_rules! capture_slots {
    ($record:expr, [$($borrow:tt)+], $input:expr, $value:expr) => {
        match $record {
            Self::ManualSpanAnnouncement(entry) => [Some($input($($borrow)+ entry.captured_inputs)), Some($input($($borrow)+ entry.captured_type_args))],
            Self::ManualSpanCompletion(done) => [Some($value($($borrow)+ done.captured_value)), None],
            Self::Log { captured_data, .. } => [Some($value(captured_data)), None],
            Self::ThreadSpanError { captured_error } => [Some($value(captured_error)), None],
            Self::ContextSelected { captured_context } => [Some($input(captured_context)), None],
            Self::FunctionSpanAnnouncement {
                captured_inputs,
                captured_type_args,
                ..
            } => [Some($input(captured_inputs)), Some($input(captured_type_args))],
            Self::NetworkSpanAnnouncement(announcement) => {
                [Some($input($($borrow)+ announcement.request)), None]
            }
            Self::NetworkEvent(event) => [Some($value($($borrow)+ event.payload)), None],
            Self::NetworkSpanCompletion(completion) => [Some($value($($borrow)+ completion.error)), None],
            Self::FunctionSpanCompletionOk { captured_value, .. }
            | Self::FunctionSpanCompletionOkNeedsAnnouncement { captured_value, .. }
            | Self::FunctionSpanCompletionOkReentry { captured_value, .. }
            | Self::FunctionSpanCompletionOkReentryNeedsAnnouncement { captured_value, .. }
            | Self::FunctionSpanCompletionErrored { captured_value, .. }
            | Self::FunctionSpanCompletionErroredNeedsAnnouncement { captured_value, .. }
            | Self::FunctionSpanCompletionErroredReentry { captured_value, .. }
            | Self::FunctionSpanCompletionErroredReentryNeedsAnnouncement {
                captured_value, ..
            }
            | Self::FunctionSpanCompletionCancelled { captured_value, .. }
            | Self::FunctionSpanCompletionCancelledNeedsAnnouncement { captured_value, .. }
            | Self::FunctionSpanCompletionCancelledReentry { captured_value, .. }
            | Self::FunctionSpanCompletionCancelledReentryNeedsAnnouncement {
                captured_value,
                ..
            }
            | Self::LateFunctionSpanCompletionOk { captured_value, .. }
            | Self::LateFunctionSpanCompletionOkReentry { captured_value, .. }
            | Self::LateFunctionSpanCompletionErrored { captured_value, .. }
            | Self::LateFunctionSpanCompletionErroredReentry { captured_value, .. }
            | Self::LateFunctionSpanCompletionCancelled { captured_value, .. }
            | Self::LateFunctionSpanCompletionCancelledReentry { captured_value, .. }
            | Self::FunctionSpanCompletionPanicked { captured_value, .. }
            | Self::FunctionSpanCompletionPanickedNeedsAnnouncement { captured_value, .. }
            | Self::FunctionSpanCompletionPanickedReentry { captured_value, .. }
            | Self::FunctionSpanCompletionPanickedReentryNeedsAnnouncement {
                captured_value, ..
            }
            | Self::LateFunctionSpanCompletionPanicked { captured_value, .. }
            | Self::LateFunctionSpanCompletionPanickedReentry { captured_value, .. } => {
                [Some($value(captured_value)), None]
            }
            Self::FunctionDefined(_)
            | Self::ThreadSelected { .. }
            | Self::ContextCleared
            | Self::ContextReferenced { .. }
            | Self::ThreadSpanAnnouncement { .. }
            | Self::ThreadSpanCompletion { .. }
            | Self::ThreadSpanRunning { .. }
            | Self::SpanUsage(_)
            | Self::CallPathDefined { .. }
            | Self::ErrorRaiseOrigin { .. }
            | Self::ErrorRaiseStack(_)
            | Self::ErrorRaised { .. }
            | Self::ErrorRaisedAndEnded { .. }
            | Self::ErrorRaiseFrameCompleted { .. }
            | Self::ErrorUnwindEnded { .. } => [None, None],
        }
    };
}

impl<C> SpanRecord<C, C> {
    pub fn captures(&self) -> impl Iterator<Item = &C> {
        capture_slots!(self, [&], Option::as_ref, Option::as_ref)
            .into_iter()
            .flatten()
            .flatten()
    }

    pub fn take_capture(&mut self) -> Option<C> {
        use std::convert::identity;
        capture_slots!(self, [&mut], identity, identity)
            .into_iter()
            .flatten()
            .find_map(Option::take)
    }
}

pub trait Capture {
    fn uncharge(&self);
}
impl Capture for btel_snapshot::Snapshot {
    fn uncharge(&self) {
        Self::uncharge(self);
    }
}
impl Capture for () {
    fn uncharge(&self) {}
}
impl<T: Capture + ?Sized> Capture for Box<T> {
    fn uncharge(&self) {
        (**self).uncharge();
    }
}
impl<T: Capture> Capture for [T] {
    fn uncharge(&self) {
        for capture in self {
            capture.uncharge();
        }
    }
}

impl<I: Capture, V: Capture> SpanRecord<I, V> {
    pub fn uncharge_captures(&self) {
        let _: [Option<()>; 2] = capture_slots!(
            self,
            [&],
            |slot: &Option<I>| {
                if let Some(capture) = slot {
                    capture.uncharge();
                }
            },
            |slot: &Option<V>| {
                if let Some(capture) = slot {
                    capture.uncharge();
                }
            }
        );
    }
}
