//! Native task and frame observations backed by the shared BTEL recording pipeline.

#![allow(unsafe_code)]

use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use bex2_abi::telemetry::{
    RuntimeTelemetry, TRACE_AUTO, TRACE_DECLARATION_HOOK, TRACE_DYNAMIC_HOOK, TRACE_EMPTY,
    TRACE_HIDDEN, TRACE_MODEL, TRACE_MODEL_INVOKE, TRACE_PASSTHROUGH, TRACE_RICH, TRACE_SCOPE,
    TRACE_SPAN, TraceOutcome, TraceRaise, TraceSelection,
};
use bex2_heap_types::Value;
use btel_clock::{ClockEpoch, ClockRuntime};
use btel_file::{LocalDelivery, LocalPublisher};
use btel_processor::TelemetryRuntime;
use btel_recorder::{ProcessRecording, RecordingBuilder, RecordingConfig, RecordingId};
use btel_records::{
    FutureErrorLink, FutureErrorLookup, LogLevel, OriginEvidence, OriginVia, RaiseOrigin,
    SpanRecord, TimingRecord, UnresolvedOrigin,
};
use btel_settings::{
    artifact::{ArtifactTelemetry, InitialFailureAction},
    mode::AutoTelemetryLevel,
};
use btel_snapshot::Snapshot;
use btel_types::{
    AwaitDuration, CallPathEdge, CallPathId, ClockInstant, DefinitionKey, FunctionId,
    FunctionIdAllocator, FunctionMetadata, InvocationOutcome, NativeLaunchTelemetry, ProcessExit,
    ProcessExitSlot, ProcessInfo, ProcessStatus, RuntimeFunctionKind, RuntimeFunctionOrigin,
    TelemetryId, allocate_telemetry_id,
    context::{Context, ContextPatch, ContextValue},
};

mod context;
pub use context::{export as export_context, launch_context};
mod definitions;
mod http;
mod manual;
mod silent;
pub use silent::context_only;
mod usage;
mod value;

type Span = SpanRecord<Snapshot, Snapshot>;

static PROCESS: OnceLock<([u8; 16], i64)> = OnceLock::new();

#[allow(clippy::struct_excessive_bools)]
struct Frame {
    token: TelemetryId,
    function: FunctionId,
    machine_entry: usize,
    machine_size: u32,
    path: CallPathId,
    parent: TelemetryId,
    started: ClockInstant,
    waited: AwaitDuration,
    span: bool,
    reentry: bool,
    capture_inputs: bool,
    capture_output: bool,
    capture_error: bool,
    decline_error: bool,
    model_invoke: bool,
    scope: bool,
    tail: bool,
    activation: Option<TelemetryId>,
    context: Context,
    attached: Option<TraceSelection>,
    hook: Option<DeclarationHook>,
}

struct DeclarationHook {
    path: PathKey,
    kind: u8,
    evaluating: bool,
}

struct Task {
    id: TelemetryId,
    parent: Option<TelemetryId>,
    inherited_path: CallPathId,
    started: ClockInstant,
    parked: Option<ClockInstant>,
    running: bool,
    frames: Vec<Frame>,
    captured_error: bool,
    raise: Option<ActiveRaise>,
    awaited_settlement: Option<u64>,
    inherited_hook_suppression: bool,
    usage: HashMap<TelemetryId, Vec<btel_records::ModelUsage>>,
    selection: Option<TraceSelection>,
    context: Context,
}

struct ActiveRaise {
    link: FutureErrorLink,
    unwound_frames: u32,
}

impl Task {
    fn suppresses_hooks(&self) -> bool {
        self.inherited_hook_suppression
            || self
                .frames
                .iter()
                .any(|frame| frame.hook.as_ref().is_some_and(|hook| hook.evaluating))
    }

    fn context(&self) -> &Context {
        self.frames
            .last()
            .map_or(&self.context, |frame| &frame.context)
    }

    fn parent_span(&self) -> TelemetryId {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| {
                frame
                    .activation
                    .or_else(|| frame.span.then_some(frame.token))
            })
            .unwrap_or(self.id)
    }
    fn path(&self) -> CallPathId {
        self.frames
            .last()
            .map_or(self.inherited_path, |frame| frame.path)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PathKey {
    parent: CallPathId,
    caller: Option<FunctionId>,
    site: usize,
    caller_pc: Option<u32>,
    function: FunctionId,
    edge: CallPathEdge,
}

#[derive(Clone, Copy)]
struct ObservedFunction {
    id: FunctionId,
    code_size: u32,
}

#[derive(Default)]
struct State {
    tasks: HashMap<usize, Task>,
    functions: HashMap<usize, ObservedFunction>,
    type_parameters: HashMap<usize, Vec<String>>,
    gc_function: Option<FunctionId>,
    paths: HashMap<PathKey, CallPathId>,
    ids: FunctionIdAllocator,
    network: HashMap<TelemetryId, TelemetryId>,
    manuals: HashMap<TelemetryId, manual::Manual>,
    manual_functions: HashMap<String, FunctionId>,
}

enum Delivery {
    Local(Arc<LocalDelivery>),
    #[cfg(feature = "cloud")]
    Cloud(btel_bcs::delivery::BcsDelivery),
}

pub struct Recording {
    state: Mutex<State>,
    shared: Arc<TelemetryRuntime>,
    clock_runtime: ClockRuntime,
    clock: Arc<ClockEpoch>,
    exit: Arc<ProcessExitSlot>,
    delivery: Delivery,
    level: AutoTelemetryLevel,
    context: Context,
    capture_http_bodies: bool,
    #[cfg(feature = "cloud")]
    initial_failure: btel_settings::artifact::InitialFailurePolicy,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            i64::try_from(value.as_nanos()).unwrap_or(i64::MAX)
        })
}

pub struct StartFailure {
    pub abort: bool,
    pub warning: Option<String>,
}

impl Recording {
    pub fn start(
        root: Option<&Path>,
        payload: Option<&[u8]>,
        context: Context,
    ) -> Result<Option<Arc<Self>>, StartFailure> {
        let payload = payload
            .map(NativeLaunchTelemetry::decode)
            .transpose()
            .map_err(|error| StartFailure {
                abort: true,
                warning: Some(error.to_string()),
            })?;
        let policy: Option<ArtifactTelemetry> = payload
            .as_ref()
            .map(|payload| serde_json::from_str(&payload.policy_json))
            .transpose()
            .map_err(|error| StartFailure {
                abort: true,
                warning: Some(error.to_string()),
            })?;
        Self::start_with_policy(root, policy.as_ref(), payload, context).map_err(|error| {
            let failure = policy
                .as_ref()
                .map(|policy| &policy.initial_failure)
                .cloned()
                .unwrap_or_default();
            StartFailure {
                abort: failure.action == InitialFailureAction::Abort,
                warning: (failure.action != InitialFailureAction::Ignore)
                    .then(|| failure.warning_message.unwrap_or_else(|| error.to_string())),
            }
        })
    }

    fn start_with_policy(
        root: Option<&Path>,
        policy: Option<&ArtifactTelemetry>,
        payload: Option<NativeLaunchTelemetry>,
        context: Context,
    ) -> io::Result<Option<Arc<Self>>> {
        let level = if let Some(policy) = &policy {
            policy.resolve_level()
        } else {
            btel_settings::mode::from_env().map_err(io::Error::other)?
        };
        let Some(level) = level else {
            return Ok(None);
        };
        let &(process_id, started_at_unix_ns) =
            PROCESS.get_or_init(|| (*btel_types::new_recording_id().as_bytes(), now()));
        let exit = Arc::new(ProcessExitSlot::default());
        let id = btel_types::new_recording_id();
        let pool = btel_snapshot::SnapshotPool::new(
            btel_snapshot::host::MAX_BYTES,
            btel_snapshot::Limits::default(),
        );
        let process = ProcessRecording {
            info: ProcessInfo {
                process_id,
                baml_version: baml_version::CANONICAL_VERSION.into(),
                host: "native".into(),
                started_at_unix_ns,
                os: std::env::consts::OS.into(),
                arch: std::env::consts::ARCH.into(),
                ..ProcessInfo::default()
            },
            sources: None,
            context: btel_snapshot::context::capture(&context, &pool),
            exit: Arc::clone(&exit),
            program_id: payload.as_ref().and_then(|payload| payload.program_id),
            build: payload.and_then(|payload| payload.build),
        };
        let capture_http_bodies = policy
            .as_ref()
            .is_none_or(|policy| !policy.omit_http_bodies);
        #[cfg(feature = "cloud")]
        let initial_failure = policy
            .map(|policy| &policy.initial_failure)
            .cloned()
            .unwrap_or_default();
        let (shared, delivery) = start_delivery(root, id, process, policy)?;
        #[cfg(feature = "cloud")]
        if initial_failure.action == InitialFailureAction::Abort
            && let Delivery::Cloud(delivery) = &delivery
        {
            cloud::wait_for_initial_authorization(delivery)?;
        }
        let clock_runtime = ClockRuntime::new(btel_clock::ClockMode::Monotonic);
        let clock = clock_runtime.start_run();
        Ok(Some(Arc::new(Self {
            state: Mutex::default(),
            shared,
            clock_runtime,
            clock,
            exit,
            delivery,
            level,
            context,
            capture_http_bodies,
            #[cfg(feature = "cloud")]
            initial_failure,
        })))
    }

    fn observe<R>(&self, observe: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _producer = self.shared.enter();
        observe(&mut state)
    }

    fn span(&self, thread: TelemetryId, record: Span) {
        self.span_in_context(thread, &self.context, record);
    }

    fn span_in_context(&self, thread: TelemetryId, context: &Context, record: Span) {
        if record.is_context_observation() {
            let snapshot = self.shared.acquire_snapshot().and_then(|builder| {
                btel_snapshot::context::capture_with_builder(
                    context,
                    builder,
                    &mut btel_snapshot::Shaper::default(),
                )
            });
            let context = snapshot
                .as_ref()
                .map_or(btel_records::ContextReference::Unavailable, |value| {
                    btel_records::ContextReference::Snapshot(value.root_id())
                });
            self.shared
                .write_span_with_context(thread, context, snapshot, record);
        } else {
            self.shared.write_span(thread, record);
        }
    }

    fn capture(&self, value: Value) -> Option<Snapshot> {
        let builder = self.shared.acquire_snapshot()?;
        // Native callers hold the mutator in its running state for this leaf call.
        Some(unsafe { value::capture(builder, value) })
    }

    fn create_task(
        &self,
        state: &mut State,
        key: usize,
        parent: Option<TelemetryId>,
        inherited_path: CallPathId,
        context: Context,
    ) {
        let id = allocate_telemetry_id();
        let started = self.clock.read();
        self.clock.attach_thread();
        self.span(
            id,
            SpanRecord::ThreadSpanAnnouncement {
                id,
                parent_id: parent,
                spawn_call_path: inherited_path,
                started_at: started,
                clock: Arc::clone(&self.clock),
                name: None,
            },
        );
        state.tasks.insert(
            key,
            Task {
                id,
                parent,
                inherited_path,
                started,
                parked: None,
                running: parent.is_none(),
                frames: Vec::new(),
                captured_error: false,
                raise: None,
                awaited_settlement: None,
                inherited_hook_suppression: false,
                usage: HashMap::new(),
                selection: None,
                context,
            },
        );
    }

    fn function(
        &self,
        state: &mut State,
        thread: TelemetryId,
        address: usize,
        model_invoke: bool,
    ) -> Option<ObservedFunction> {
        if let Some(function) = state.functions.get(&address) {
            return Some(*function);
        }
        let pc = address.saturating_add(1);
        let (source, name) = bex2_abi::resolve_native_return_pcs(&[pc], true)
            .into_iter()
            .next()
            .map(|(file, _, name)| (file, name))
            .or_else(|| {
                bex2_abi::resolve_native_pc_function_name(pc).map(|name| (String::new(), name))
            })?;
        // The debug table gives stable names independent of native relocation.
        // An unmapped machine address does not belong in the recording.
        if name.starts_with("0x") {
            return None;
        }
        let id = state.ids.allocate().ok()?;
        let debug = bex2_abi::native_trace_info(address);
        let code_size = debug.as_ref().map_or(0, |(size, _)| *size);
        if let Some((_, info)) = &debug
            && !info.type_parameters.is_empty()
        {
            state
                .type_parameters
                .insert(address, info.type_parameters.clone());
        }
        let source_span = debug
            .as_ref()
            .and_then(|(_, info)| info.trace_source)
            .map(|span| btel_types::SourceSpan {
                file_id: span.file_id,
                start: span.start,
                end: span.end,
            });
        let source_map = debug
            .as_ref()
            .filter(|(_, info)| !info.trace_sites.is_empty())
            .map(|(_, info)| btel_types::SourceMap {
                code_bytes: code_size,
                entries: info
                    .trace_sites
                    .iter()
                    .map(|&(pc, span)| btel_types::SourceMapEntry {
                        pc,
                        file_id: span.file_id,
                        start: span.start,
                        end: span.end,
                        line: span.line,
                    })
                    .collect(),
            });
        let package = name.split_once('.').map(|(pkg, _)| pkg.to_owned());
        self.span(
            thread,
            SpanRecord::FunctionDefined(Box::new(FunctionMetadata {
                function_id: id,
                fqn: name.clone(),
                display_name: name.clone(),
                source_file: (!source.is_empty()).then_some(source),
                source_span,
                kind: RuntimeFunctionKind::Native,
                origin: RuntimeFunctionOrigin::UserDefined,
                owner_type: None,
                parent_function: None,
                lambda_path: None,
                definition_key: Some(DefinitionKey(format!("function:{name}"))),
                package_name: package,
                compilation_unit_hash: None,
                build_id: None,
                namespace: Vec::new(),
                argument_layout: debug.and_then(|(_, info)| info.parameters).map(|params| {
                    btel_types::ArgumentLayout {
                        slots: params
                            .into_iter()
                            .map(|name| btel_types::ArgumentSlot {
                                receiver: name == "self",
                                name: Some(name),
                            })
                            .collect(),
                    }
                }),
                source_map,
                model_invoke,
            })),
        );
        let function = ObservedFunction { id, code_size };
        state.functions.insert(address, function);
        Some(function)
    }

    fn path(&self, state: &mut State, thread: TelemetryId, key: PathKey) -> Option<CallPathId> {
        if let Some(path) = state.paths.get(&key) {
            return Some(*path);
        }
        let next = u32::try_from(state.paths.len()).ok()?.checked_add(1)?;
        let path = CallPathId::new_non_root(next)?;
        self.span(
            thread,
            SpanRecord::CallPathDefined {
                call_path: path,
                parent_call_path: key.parent,
                visible_caller: key.caller,
                caller_pc: key.caller_pc.unwrap_or(btel_records::NO_PC),
                callee: key.function,
                edge: key.edge,
            },
        );
        state.paths.insert(key, path);
        Some(path)
    }

    fn end_frame(
        &self,
        thread: TelemetryId,
        frame: &Frame,
        outcome: TraceOutcome,
        value: Value,
        capture_error: bool,
    ) {
        if frame.scope {
            return;
        }
        let entered_at = frame.started;
        let exited_at = self.clock.read();
        let await_time = frame.waited;
        let call_path = frame.path;
        let id = frame.token;
        let parent_id = frame.parent;
        if !frame.span {
            self.shared.write_timing(
                thread,
                TimingRecord::FunctionTimingCompletion {
                    call_path,
                    entered_at,
                    exited_at,
                    await_time,
                    outcome: invocation_outcome(outcome),
                    reentry: frame.reentry,
                },
            );
            return;
        }
        let captured_value = ((frame.capture_output && outcome == TraceOutcome::Return)
            || (self.capture_http_bodies
                && capture_error
                && matches!(outcome, TraceOutcome::Error | TraceOutcome::Panic)))
        .then(|| self.capture(value))
        .flatten();
        // Completion records carry identity even if an earlier chunk was lost.
        let event = match (outcome, frame.reentry) {
            (TraceOutcome::Return, false) => SpanRecord::LateFunctionSpanCompletionOk {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Return, true) => SpanRecord::LateFunctionSpanCompletionOkReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Error, false) => SpanRecord::LateFunctionSpanCompletionErrored {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Error, true) => SpanRecord::LateFunctionSpanCompletionErroredReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Panic, false) => SpanRecord::LateFunctionSpanCompletionPanicked {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Panic, true) => SpanRecord::LateFunctionSpanCompletionPanickedReentry {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value,
            },
            (TraceOutcome::Cancelled, false) => SpanRecord::LateFunctionSpanCompletionCancelled {
                id,
                parent_id,
                call_path,
                entered_at,
                exited_at,
                await_time,
                captured_value: None,
            },
            (TraceOutcome::Cancelled, true) => {
                SpanRecord::LateFunctionSpanCompletionCancelledReentry {
                    id,
                    parent_id,
                    call_path,
                    entered_at,
                    exited_at,
                    await_time,
                    captured_value: None,
                }
            }
        };
        self.span_in_context(thread, &frame.context, event);
    }

    fn emit_usage(&self, task: &mut Task, node: TelemetryId) {
        if let Some(entries) = task.usage.remove(&node) {
            self.span(
                task.id,
                SpanRecord::SpanUsage(Box::new(btel_records::SpanUsage { node, entries })),
            );
        }
    }

    fn await_origin(&self, settlement: Option<u64>) -> RaiseOrigin {
        let unresolved = |reason| RaiseOrigin::Unresolved {
            reason,
            via: OriginVia::Await,
        };
        let Some(settlement) = settlement.filter(|&sequence| sequence != 0) else {
            return unresolved(UnresolvedOrigin::NoFuture);
        };
        match self.shared.future_error(settlement) {
            FutureErrorLookup::Found(link) => match link.origin {
                OriginEvidence::Known(origin) => RaiseOrigin::Proven {
                    origin,
                    previous: Some(link.raise),
                    via: OriginVia::Await,
                },
                OriginEvidence::Unresolved(reason) => unresolved(reason),
                OriginEvidence::Ambiguous(candidates) => RaiseOrigin::Ambiguous {
                    candidates,
                    via: OriginVia::Await,
                },
            },
            FutureErrorLookup::Missing => unresolved(UnresolvedOrigin::FutureLinkMissing),
            FutureErrorLookup::PossiblyEvicted => unresolved(UnresolvedOrigin::FutureLinkEvicted),
        }
    }

    fn end_task(&self, mut task: Task, outcome: TraceOutcome) {
        if let Some(raise) = task.raise.take() {
            self.span(
                task.id,
                SpanRecord::ErrorUnwindEnded {
                    raise_id: raise.link.raise,
                    result: btel_records::UnwindResult::Unhandled,
                    handler_function: None,
                    handler_pc: None,
                    unwound_frames: raise.unwound_frames,
                },
            );
        }
        while let Some(frame) = task.frames.pop() {
            self.emit_usage(&mut task, frame.token);
            self.end_frame(task.id, &frame, outcome, Value::NULL, false);
        }
        let id = task.id;
        self.emit_usage(&mut task, id);
        self.span(
            task.id,
            SpanRecord::ThreadSpanCompletion {
                id: task.id,
                parent_id: task.parent,
                spawn_call_path: task.inherited_path,
                started_at: task.started,
                completed_at: self.clock.read(),
                outcome: invocation_outcome(outcome),
                clock: Arc::clone(&self.clock),
                name: None,
            },
        );
        self.clock.finish_thread();
    }
}

impl RuntimeTelemetry for Recording {
    fn enter(&self, task: usize, address: usize, site: usize, kind: u8) -> u64 {
        if self.shared.is_disabled() {
            return 0;
        }
        let dynamic = kind & TRACE_DYNAMIC_HOOK != 0;
        let kind = kind & !TRACE_DYNAMIC_HOOK;
        self.observe(|state| {
            if !state.tasks.contains_key(&task) {
                self.create_task(state, task, None, CallPathId::ROOT, self.context.clone());
            }
            let mut scope = matches!(kind, TRACE_SCOPE | TRACE_PASSTHROUGH);
            let selection = if kind == TRACE_SCOPE {
                None
            } else {
                state
                    .tasks
                    .get_mut(&task)
                    .and_then(|task| task.selection.take())
            };
            let mode = selection
                .as_ref()
                .and_then(|selection| selection.mode)
                .unwrap_or(kind);
            if kind == TRACE_DECLARATION_HOOK
                && self.level == AutoTelemetryLevel::Low
                && mode == TRACE_DECLARATION_HOOK
            {
                scope = true;
            }
            if mode == TRACE_HIDDEN
                || (matches!(mode, TRACE_AUTO | TRACE_MODEL | TRACE_MODEL_INVOKE)
                    && self.level == AutoTelemetryLevel::Low)
            {
                scope = true;
            }
            let thread = state.tasks[&task].id;
            let Some(function) = self.function(state, thread, address, kind == TRACE_MODEL_INVOKE)
            else {
                return 0;
            };
            let active = &state.tasks[&task];
            let parent = active.parent_span();
            let context = selection.as_ref().map_or_else(
                || active.context().clone(),
                |selection| context::apply(active.context(), &selection.context),
            );
            let caller = active.frames.iter().rev().find(|frame| !frame.scope);
            let reentry = caller.is_some_and(|frame| frame.function == function.id);
            let key = PathKey {
                parent: active.path(),
                caller: caller.map(|frame| frame.function),
                site,
                caller_pc: caller.and_then(|frame| {
                    let pc = site.checked_sub(1)?.checked_sub(frame.machine_entry)?;
                    let pc = u32::try_from(pc).ok()?;
                    (pc < frame.machine_size).then_some(pc)
                }),
                function: function.id,
                edge: if active.frames.is_empty() && active.parent.is_some() {
                    CallPathEdge::Spawn
                } else {
                    CallPathEdge::Synchronous
                },
            };
            let path = if scope || reentry {
                active.path()
            } else {
                let Some(path) = self.path(state, thread, key) else {
                    return 0;
                };
                path
            };
            let token = selection
                .as_ref()
                .and_then(|selection| selection.reservation)
                .and_then(TelemetryId::from_raw)
                .unwrap_or_else(allocate_telemetry_id);
            let frame = Frame {
                token,
                function: function.id,
                machine_entry: address,
                machine_size: function.code_size,
                path,
                parent,
                reentry,
                started: self.clock.read(),
                waited: AwaitDuration::ZERO,
                span: !scope
                    && (matches!(mode, TRACE_MODEL | TRACE_SPAN | TRACE_RICH | TRACE_EMPTY)
                        || (matches!(
                            mode,
                            TRACE_AUTO | TRACE_MODEL_INVOKE | TRACE_DECLARATION_HOOK
                        ) && self.level == AutoTelemetryLevel::High)),
                capture_inputs: matches!(kind, TRACE_MODEL | TRACE_RICH)
                    || selection.as_ref().and_then(|selection| selection.inputs) == Some(true),
                capture_output: matches!(kind, TRACE_MODEL | TRACE_RICH)
                    || selection.as_ref().and_then(|selection| selection.output) == Some(true),
                capture_error: matches!(kind, TRACE_MODEL | TRACE_RICH)
                    || selection.as_ref().and_then(|selection| selection.error) == Some(true),
                decline_error: mode == TRACE_EMPTY
                    || selection.as_ref().and_then(|selection| selection.error) == Some(false),
                model_invoke: kind == TRACE_MODEL_INVOKE,
                scope,
                tail: false,
                activation: None,
                context,
                attached: selection,
                hook: dynamic.then_some(DeclarationHook {
                    path: key,
                    kind,
                    evaluating: false,
                }),
            };
            state.tasks.get_mut(&task).unwrap().frames.push(frame);
            token.get()
        })
    }

    fn tail(&self, task: usize, token: u64) {
        self.observe(|state| {
            if let Some(frame) = state
                .tasks
                .get_mut(&task)
                .and_then(|task| task.frames.last_mut())
                && frame.token.get() == token
            {
                frame.tail = true;
            }
        });
    }

    unsafe fn exit(&self, task: usize, token: u64, outcome: TraceOutcome, value: Value) {
        self.observe(|state| {
            let Some(task) = state.tasks.get_mut(&task) else {
                return;
            };
            if task
                .frames
                .last()
                .is_none_or(|frame| frame.token.get() != token)
            {
                return;
            }
            loop {
                let frame = task.frames.pop().unwrap();
                let capture_error = frame.span
                    && (frame.capture_error || (!frame.decline_error && !task.captured_error));
                if capture_error && matches!(outcome, TraceOutcome::Error | TraceOutcome::Panic) {
                    task.captured_error = true;
                }
                if frame.model_invoke && outcome == TraceOutcome::Return {
                    let target = if frame.span {
                        frame.token
                    } else {
                        frame.parent
                    };
                    let entries = unsafe { usage::read(value) };
                    if !entries.is_empty() {
                        usage::add(task.usage.entry(target).or_default(), entries);
                    }
                }
                if frame.span {
                    self.emit_usage(task, frame.token);
                }
                self.end_frame(task.id, &frame, outcome, value, capture_error);
                if task.frames.last().is_none_or(|frame| !frame.tail) {
                    break;
                }
            }
        });
    }

    unsafe fn log(&self, task: usize, address: usize, level: u8, value: Value) {
        if self.shared.is_disabled() {
            return;
        }
        self.observe(|state| {
            if !state.tasks.contains_key(&task) {
                self.create_task(state, task, None, CallPathId::ROOT, self.context.clone());
            }
            let thread = state.tasks[&task].id;
            let parent_id = state.tasks[&task].parent_span();
            let Some(function) = self.function(state, thread, address, false) else {
                return;
            };
            self.span_in_context(
                thread,
                state.tasks[&task].context(),
                SpanRecord::Log {
                    parent_id,
                    function: function.id,
                    pc: btel_records::NO_PC,
                    at: self.clock.read(),
                    level: match level {
                        0 => LogLevel::Debug,
                        2 => LogLevel::Warn,
                        3 => LogLevel::Error,
                        _ => LogLevel::Info,
                    },
                    event_name: None,
                    captured_data: self.capture(value),
                },
            );
        });
    }

    fn wants_inputs(&self, task: usize, token: u64) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .tasks
            .get(&task)
            .and_then(|task| task.frames.last())
            .is_some_and(|frame| frame.token.get() == token && frame.span && frame.capture_inputs)
    }

    unsafe fn inputs(&self, task: usize, token: u64, args: &[Value], type_args: &[Value]) {
        self.observe(|state| {
            let Some(task) = state.tasks.get(&task) else {
                return;
            };
            let Some(frame) = task
                .frames
                .last()
                .filter(|frame| frame.token.get() == token)
            else {
                return;
            };
            let captured_inputs = self
                .shared
                .acquire_snapshot()
                .map(|builder| unsafe { value::capture_arguments(builder, args) });
            let captured_type_args = state
                .type_parameters
                .get(&frame.machine_entry)
                .filter(|names| !names.is_empty() && !type_args.is_empty())
                .and_then(|names| {
                    self.shared.acquire_snapshot().map(|builder| unsafe {
                        value::capture_type_arguments(builder, names, type_args)
                    })
                });
            if captured_inputs.is_some() || captured_type_args.is_some() {
                self.span_in_context(
                    task.id,
                    &frame.context,
                    SpanRecord::FunctionSpanAnnouncement {
                        id: frame.token,
                        parent_id: frame.parent,
                        call_path: frame.path,
                        entered_at: frame.started,
                        captured_inputs,
                        captured_type_args,
                    },
                );
            }
        });
    }

    fn unwind(&self, task: usize, caught: bool, raise: TraceRaise) {
        self.observe(|state| {
            let Some(task) = state.tasks.get_mut(&task) else {
                return;
            };
            let awaited_settlement = task.awaited_settlement.take();
            if self.shared.wants_error_evidence() {
                if task.raise.is_none() {
                    let raise_id = allocate_telemetry_id();
                    let frame = task.frames.iter().rev().find(|frame| !frame.scope);
                    let frame_count = u32::try_from(task.frames.len()).unwrap_or(u32::MAX);
                    let origin = match raise {
                        TraceRaise::Await | TraceRaise::AwaitCancelled => {
                            self.await_origin(awaited_settlement)
                        }
                        _ => RaiseOrigin::Fresh,
                    };
                    if origin != RaiseOrigin::Fresh {
                        self.span(task.id, SpanRecord::ErrorRaiseOrigin { raise_id, origin });
                    }
                    self.span(
                        task.id,
                        SpanRecord::ErrorRaised {
                            raise_id,
                            raised_at: self.clock.read(),
                            kind: match raise {
                                TraceRaise::Runtime => btel_records::RaiseKind::Runtime,
                                TraceRaise::Throw => btel_records::RaiseKind::Throw,
                                TraceRaise::Rethrow => btel_records::RaiseKind::Rethrow,
                                TraceRaise::Await => btel_records::RaiseKind::Await,
                                TraceRaise::AwaitCancelled => {
                                    btel_records::RaiseKind::AwaitCancelled
                                }
                            },
                            function: frame.map(|frame| frame.function),
                            pc: None,
                            raise_call: frame.filter(|frame| frame.span).map(|frame| frame.token),
                            raise_frame_may_promote: false,
                            call_path: task.path(),
                            frame_count,
                        },
                    );
                    let evidence = match origin {
                        RaiseOrigin::Fresh => OriginEvidence::Known(raise_id),
                        RaiseOrigin::Proven { origin, .. } => OriginEvidence::Known(origin),
                        RaiseOrigin::Ambiguous { candidates, .. } => {
                            OriginEvidence::Ambiguous(candidates)
                        }
                        RaiseOrigin::Unresolved { reason, .. } => {
                            OriginEvidence::Unresolved(reason)
                        }
                    };
                    task.raise = Some(ActiveRaise {
                        link: FutureErrorLink {
                            raise: raise_id,
                            origin: evidence,
                        },
                        unwound_frames: 0,
                    });
                }
                if caught {
                    if let Some(raise) = task.raise.take() {
                        self.span(
                            task.id,
                            SpanRecord::ErrorUnwindEnded {
                                raise_id: raise.link.raise,
                                result: btel_records::UnwindResult::Caught,
                                handler_function: task.frames.last().map(|frame| frame.function),
                                handler_pc: None,
                                unwound_frames: raise.unwound_frames,
                            },
                        );
                    }
                } else if let Some(raise) = task.raise.as_mut() {
                    raise.unwound_frames = raise.unwound_frames.saturating_add(1);
                }
            }
            if caught {
                task.captured_error = false;
            }
            task.selection = None;
        });
    }

    fn future_failed(&self, task: usize, settlement: u64) {
        if settlement != 0 && self.shared.wants_error_evidence() {
            self.observe(|state| {
                if let Some(raise) = state.tasks.get(&task).and_then(|task| task.raise.as_ref()) {
                    self.shared.link_future_error(settlement, raise.link);
                }
            });
        }
    }

    fn await_failed(&self, task: usize, settlement: u64) {
        if self.shared.wants_error_evidence() {
            self.observe(|state| {
                if let Some(task) = state.tasks.get_mut(&task) {
                    task.awaited_settlement = Some(settlement);
                }
            });
        }
    }

    fn select(&self, key: usize, selection: Option<TraceSelection>) {
        self.observe(|state| {
            if selection.is_some() && !state.tasks.contains_key(&key) {
                self.create_task(state, key, None, CallPathId::ROOT, self.context.clone());
            }
            if let Some(task) = state.tasks.get_mut(&key) {
                task.selection = selection;
            }
        });
    }

    fn take_selection(&self, key: usize) -> bool {
        self.observe(|state| {
            state
                .tasks
                .get_mut(&key)
                .and_then(|task| task.selection.take())
                .is_some()
        })
    }

    fn reserve_id(&self) -> u64 {
        allocate_telemetry_id().get()
    }

    fn current_id(&self, key: usize) -> Option<u64> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frame = state.tasks.get(&key)?.frames.last()?;
        frame
            .activation
            .or_else(|| frame.span.then_some(frame.token))
            .map(TelemetryId::get)
    }

    fn current_context(&self, task: usize) -> bex2_abi::telemetry::TraceContext {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let context = state.tasks.get(&task).map_or(&self.context, Task::context);
        context::export(context)
    }

    fn settings(&self, task: usize) -> Option<TraceSelection> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let frame = state.tasks.get(&task)?.frames.last()?;
        Some(frame.attached.clone().unwrap_or_default())
    }

    fn begin_hook(&self, task: usize) -> Option<TraceSelection> {
        self.observe(|state| {
            let task = state.tasks.get_mut(&task)?;
            if task.suppresses_hooks() {
                return None;
            }
            let frame = task.frames.last_mut()?;
            let hook = frame.hook.as_mut()?;
            hook.evaluating = true;
            let mut options = frame.attached.clone().unwrap_or_default();
            let model = hook.kind == TRACE_MODEL;
            if options.reservation.is_some() {
                options.mode = Some(TRACE_SPAN);
            } else if options.mode.is_none() {
                options.mode = Some(match self.level {
                    AutoTelemetryLevel::Low => TRACE_HIDDEN,
                    AutoTelemetryLevel::Medium if !model => bex2_abi::telemetry::TRACE_TIMING,
                    AutoTelemetryLevel::Medium | AutoTelemetryLevel::High => TRACE_SPAN,
                });
            }
            options
                .inputs
                .get_or_insert(model && btel_settings::policy::AI_CAPTURE_INPUTS);
            options
                .output
                .get_or_insert(model && btel_settings::policy::AI_CAPTURE_OUTPUT);
            options
                .error
                .get_or_insert(model && btel_settings::policy::AI_CAPTURE_ERROR);
            Some(options)
        })
    }

    fn apply_hook(&self, task: usize, selection: Option<TraceSelection>) {
        self.observe(|state| {
            let Some(active) = state.tasks.get_mut(&task) else {
                return;
            };
            let Some((frame, callers)) = active.frames.split_last_mut() else {
                return;
            };
            let Some(hook) = frame.hook.as_mut() else {
                return;
            };
            hook.evaluating = false;
            let key = hook.path;
            let kind = hook.kind;
            let Some(mut selection) = selection else {
                return;
            };
            let inherited = callers
                .last()
                .map_or(&active.context, |caller| &caller.context);
            let mut effective_context = context::apply(inherited, &selection.context);
            if let Some(attached) = &frame.attached {
                if attached.reservation.is_some() {
                    selection.mode = attached.mode;
                    let requested =
                        |first, second| Some(first == Some(true) || second == Some(true));
                    selection.inputs = requested(selection.inputs, attached.inputs);
                    selection.output = requested(selection.output, attached.output);
                    selection.error = requested(selection.error, attached.error);
                    effective_context = context::apply(&effective_context, &attached.context);
                } else {
                    effective_context = context::apply(&frame.context, &selection.context);
                }
            }
            let mode = selection.mode.unwrap_or(kind);
            let auto = matches!(
                mode,
                TRACE_MODEL | TRACE_MODEL_INVOKE | TRACE_DECLARATION_HOOK
            );
            let scope = mode == TRACE_HIDDEN || (auto && self.level == AutoTelemetryLevel::Low);
            let span = !scope
                && (matches!(mode, TRACE_MODEL | TRACE_SPAN | TRACE_RICH | TRACE_EMPTY)
                    || (auto && self.level == AutoTelemetryLevel::High));
            let thread = active.id;
            let path = if scope || frame.reentry {
                key.parent
            } else {
                let Some(path) = self.path(state, thread, key) else {
                    return;
                };
                path
            };
            let frame = state
                .tasks
                .get_mut(&task)
                .unwrap()
                .frames
                .last_mut()
                .unwrap();
            frame.path = path;
            frame.scope = scope;
            frame.span = span;
            let model = kind == TRACE_MODEL;
            frame.capture_inputs = selection
                .inputs
                .unwrap_or(model && btel_settings::policy::AI_CAPTURE_INPUTS);
            frame.capture_output = selection
                .output
                .unwrap_or(model && btel_settings::policy::AI_CAPTURE_OUTPUT);
            frame.capture_error = selection
                .error
                .unwrap_or(model && btel_settings::policy::AI_CAPTURE_ERROR);
            frame.decline_error = mode == TRACE_EMPTY || selection.error == Some(false);
            frame.context = effective_context;
        });
    }

    fn manual_closed(&self, span: u64) -> bool {
        TelemetryId::from_raw(span).is_none_or(|span| {
            !self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .manuals
                .contains_key(&span)
        })
    }

    fn manual_activate(&self, key: usize, span: u64) -> bool {
        let Some(span) = TelemetryId::from_raw(span) else {
            return false;
        };
        self.observe(|state| {
            let Some(manual) = state.manuals.get(&span) else {
                return false;
            };
            if let Some(frame) = state
                .tasks
                .get_mut(&key)
                .and_then(|task| task.frames.last_mut())
            {
                frame.activation = Some(span);
                frame.context = manual.context.clone();
                return true;
            }
            false
        })
    }

    unsafe fn manual_start(
        &self,
        task: usize,
        name: &str,
        inputs: Value,
        parent: Option<u64>,
        options: &TraceSelection,
    ) -> Option<u64> {
        unsafe {
            self.start_manual(
                task,
                name,
                inputs,
                parent.and_then(TelemetryId::from_raw),
                options,
            )
        }
        .map(TelemetryId::get)
    }

    unsafe fn manual_finish(&self, span: u64, outcome: Option<TraceOutcome>, value: Value) {
        if let Some(span) = TelemetryId::from_raw(span) {
            self.observe(|state| {
                if let Some(manual) = state.manuals.remove(&span) {
                    self.end_manual(span, &manual, outcome, value);
                }
            });
        }
    }

    fn spawn(&self, parent: usize, child: usize) {
        self.observe(|state| {
            let (parent, path, context, suppress_hooks) = state.tasks.get(&parent).map_or_else(
                || (None, CallPathId::ROOT, self.context.clone(), false),
                |task| {
                    (
                        Some(task.parent_span()),
                        task.path(),
                        task.context().clone(),
                        task.suppresses_hooks(),
                    )
                },
            );
            self.create_task(state, child, parent, path, context);
            state
                .tasks
                .get_mut(&child)
                .unwrap()
                .inherited_hook_suppression = suppress_hooks;
        });
    }

    fn park(&self, task: usize) {
        self.observe(|state| {
            if let Some(task) = state.tasks.get_mut(&task)
                && task.parked.is_none()
            {
                task.parked = Some(self.clock.read());
            }
        });
    }

    fn resume(&self, task: usize) {
        self.observe(|state| {
            let Some(task) = state.tasks.get_mut(&task) else {
                return;
            };
            let now = self.clock.read();
            if !task.running {
                task.running = true;
                self.span(task.id, SpanRecord::ThreadSpanRunning { at: now });
            }
            if let Some(started) = task.parked.take()
                && let Some(frame) = task.frames.iter_mut().rev().find(|frame| !frame.scope)
            {
                frame.waited = frame.waited.saturating_add(started.elapsed_until(now));
            }
        });
    }

    fn complete(&self, task: usize, outcome: TraceOutcome) {
        self.observe(|state| {
            if let Some(task) = state.tasks.remove(&task) {
                self.end_task(task, outcome);
            }
        });
    }

    fn http_open(
        &self,
        task: usize,
        request: &bex2_heap_types::http_trace::HttpRequest<'_>,
    ) -> Option<u64> {
        self.network_open(task, request)
    }

    fn http_event(&self, span: u64, event: &bex2_heap_types::http_trace::HttpEvent<'_>) {
        if let Some(span) = TelemetryId::from_raw(span) {
            self.network_event(span, event);
        }
    }

    fn gc(&self, start_ns: u64, end_ns: u64, stats: bex2_heap::GcStats) {
        if self.shared.is_disabled() {
            return;
        }
        // Both clocks run in nanoseconds, from different monotonic origins.
        // Translate using a paired read and retain the collection's own duration.
        let now = self.clock.read().get();
        let native_now = bex2_heap::monotonic_ns();
        let completed = now.saturating_sub(native_now.saturating_sub(end_ns));
        let started = completed.saturating_sub(end_ns.saturating_sub(start_ns));
        self.observe(|state| {
            const GC_TASK: usize = 0;
            if !state.tasks.contains_key(&GC_TASK) {
                self.create_task(state, GC_TASK, None, CallPathId::ROOT, self.context.clone());
            }
            let task = &state.tasks[&GC_TASK];
            let id = task.id;
            let parent_id = task.parent_span();
            let function = if let Some(function) = state.gc_function {
                function
            } else {
                let Ok(function_id) = state.ids.allocate() else {
                    return;
                };
                self.span(
                    id,
                    SpanRecord::FunctionDefined(Box::new(FunctionMetadata {
                        function_id,
                        fqn: "baml.gc".into(),
                        display_name: "baml.gc".into(),
                        source_file: None,
                        source_span: None,
                        kind: RuntimeFunctionKind::Native,
                        origin: RuntimeFunctionOrigin::Builtin,
                        owner_type: None,
                        parent_function: None,
                        lambda_path: None,
                        definition_key: None,
                        package_name: Some("baml".into()),
                        compilation_unit_hash: None,
                        build_id: None,
                        namespace: Vec::new(),
                        argument_layout: None,
                        source_map: None,
                        model_invoke: false,
                    })),
                );
                state.gc_function = Some(function_id);
                function_id
            };
            let Some(call_path) = self.path(
                state,
                id,
                PathKey {
                    parent: CallPathId::ROOT,
                    caller: None,
                    site: 0,
                    caller_pc: None,
                    function,
                    edge: CallPathEdge::Synchronous,
                },
            ) else {
                return;
            };
            let mut patch = ContextPatch::default();
            patch.metadata.insert(
                "collection_level".into(),
                Some(ContextValue::String(
                    if stats.is_major { "major" } else { "minor" }.into(),
                )),
            );
            for (key, count) in [
                ("live_bytes", stats.live_bytes),
                ("heap_size", stats.heap_size),
                ("promoted_bytes", stats.promoted_bytes),
                ("old_live_bytes", stats.old_live_bytes),
                ("old_committed_bytes", stats.old_committed_bytes),
            ] {
                if let Ok(count) = i64::try_from(count) {
                    patch
                        .metadata
                        .insert(key.into(), Some(ContextValue::Int(count)));
                }
            }
            let context = self.context.with_patch(&patch);
            let snapshot = self.shared.acquire_snapshot().and_then(|builder| {
                btel_snapshot::context::capture_with_builder(
                    &context,
                    builder,
                    &mut btel_snapshot::Shaper::default(),
                )
            });
            let reference = snapshot
                .as_ref()
                .map_or(btel_records::ContextReference::Unavailable, |snapshot| {
                    btel_records::ContextReference::Snapshot(snapshot.root_id())
                });
            self.shared.write_span_with_context(
                id,
                reference,
                snapshot,
                SpanRecord::LateFunctionSpanCompletionOk {
                    id: allocate_telemetry_id(),
                    parent_id,
                    call_path,
                    entered_at: ClockInstant::from_ticks(started),
                    exited_at: ClockInstant::from_ticks(completed),
                    await_time: AwaitDuration::ZERO,
                    captured_value: None,
                },
            );
        });
    }

    fn finish(&self, outcome: Option<TraceOutcome>) -> Option<String> {
        self.observe(|state| {
            for (span, manual) in state.manuals.drain() {
                self.end_manual(span, &manual, None, Value::NULL);
            }
            for (span, thread) in state.network.drain() {
                self.network_closed(thread, span, &bex2_heap_types::http_trace::HttpEvent::Drop);
            }
            for (_, task) in state.tasks.drain() {
                self.end_task(task, outcome.unwrap_or(TraceOutcome::Cancelled));
            }
        });
        self.clock_runtime.validate(&self.clock, true);
        self.exit.set(ProcessExit {
            status: match outcome {
                Some(TraceOutcome::Return) => ProcessStatus::Success,
                Some(TraceOutcome::Panic) => ProcessStatus::Panicked,
                Some(TraceOutcome::Error | TraceOutcome::Cancelled) => ProcessStatus::Error,
                None => ProcessStatus::Unknown,
            },
            at_unix_ns: now(),
        });
        #[cfg(feature = "cloud")]
        if let Delivery::Cloud(delivery) = &self.delivery {
            delivery.start_draining();
        }
        let processing = self.shared.finish();
        let delivery = match &self.delivery {
            Delivery::Local(delivery) => delivery.finish().map_err(io::Error::other),
            #[cfg(feature = "cloud")]
            Delivery::Cloud(delivery) => {
                let result = delivery.finish();
                if matches!(
                    result,
                    Err(btel_bcs::delivery::DeliveryError::InitialAuthorization(_)
                        | btel_bcs::delivery::DeliveryError::InitialConnection(_))
                ) {
                    if self.initial_failure.action != InitialFailureAction::Ignore {
                        let message = self
                            .initial_failure
                            .warning_message
                            .as_deref()
                            .map_or_else(|| result.unwrap_err().to_string(), str::to_owned);
                        return Some(message);
                    }
                    return None;
                }
                result.map_err(io::Error::other)
            }
        };
        processing
            .map_err(io::Error::other)
            .and(delivery)
            .err()
            .map(|error| error.to_string())
    }
}

fn invocation_outcome(outcome: TraceOutcome) -> InvocationOutcome {
    match outcome {
        TraceOutcome::Return => InvocationOutcome::Ok,
        TraceOutcome::Error => InvocationOutcome::Errored,
        TraceOutcome::Panic => InvocationOutcome::Panicked,
        TraceOutcome::Cancelled => InvocationOutcome::Cancelled,
    }
}

fn start_delivery(
    root: Option<&Path>,
    id: RecordingId,
    process: ProcessRecording,
    policy: Option<&ArtifactTelemetry>,
) -> io::Result<(Arc<TelemetryRuntime>, Delivery)> {
    #[cfg(not(feature = "cloud"))]
    if policy.is_some_and(|policy| policy.embedded.is_some())
        || std::env::var("BOUNDARY_API_KEY")
            .ok()
            .is_some_and(|key| !key.is_empty() && key != "local")
    {
        return Err(io::Error::other(
            "this native runtime was linked without a BCS publisher",
        ));
    }
    #[cfg(feature = "cloud")]
    let process = match cloud::destination(id, policy)? {
        Some(config) => return cloud::start(id, *config, process),
        None => process,
    };
    let mut delivery = None;
    let shared = TelemetryRuntime::with_publisher_factory(
        btel_settings::transport::ChunkConfig::default(),
        |control| {
            let builder = RecordingBuilder::new(id, RecordingConfig::default())
                .map_err(io::Error::other)?
                .with_process(process);
            let (recordings, cas) = if let Some(root) = root {
                (
                    root.join(btel_settings::local_files::RECORDINGS_DIRECTORY),
                    root.join(btel_settings::local_files::CAS_DIRECTORY),
                )
            } else {
                let root =
                    baml_env::baml_home_from(std::env::var_os("BAML_HOME"), std::env::home_dir())
                        .join("btel");
                (root.join("recordings"), root.join("cas"))
            };
            let local = LocalDelivery::create_with_cas(
                &recordings,
                &cas,
                id,
                btel_file::LocalDeliveryConfig::default(),
                move |error| control.fail_export(btel_processor::RuntimeError(error.to_string())),
            )?;
            let publisher = LocalPublisher::new(builder, local);
            delivery = publisher.delivery().cloned();
            Ok(publisher)
        },
    )?;
    Ok((
        shared,
        Delivery::Local(delivery.expect("publisher factory ran")),
    ))
}

#[cfg(feature = "cloud")]
mod cloud;
