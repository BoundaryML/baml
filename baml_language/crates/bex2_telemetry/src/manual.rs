use bex2_abi::telemetry::{TRACE_HIDDEN, TRACE_TIMING, TraceOutcome, TraceSelection};
use bex2_heap_types::Value;
use btel_records::{ManualSpanAnnouncement, ManualSpanCompletion, SpanRecord};
use btel_types::{
    AwaitDuration, CallPathEdge, CallPathId, ClockInstant, FunctionMetadata, RuntimeFunctionKind,
    RuntimeFunctionOrigin, TelemetryId, allocate_telemetry_id,
};

use crate::{PathKey, Recording, invocation_outcome};

pub(super) struct Manual {
    thread: TelemetryId,
    parent: TelemetryId,
    path: CallPathId,
    started: ClockInstant,
    announced: bool,
    capture_output: bool,
    capture_error: bool,
    pub(super) context: btel_types::context::Context,
}

impl Recording {
    pub(super) unsafe fn start_manual(
        &self,
        task: usize,
        name: &str,
        inputs: Value,
        parent: Option<TelemetryId>,
        options: &TraceSelection,
    ) -> Option<TelemetryId> {
        if self.shared.is_disabled()
            || name.len() > btel_snapshot::host::MAX_BYTES
            || matches!(options.mode, Some(TRACE_HIDDEN | TRACE_TIMING))
        {
            return None;
        }
        self.observe(|state| {
            if !state.tasks.contains_key(&task) {
                self.create_task(state, task, None, CallPathId::ROOT, self.context.clone());
            }
            let task = &state.tasks[&task];
            let thread = task.id;
            let (parent, parent_path, inherited) = match parent {
                Some(parent) => {
                    let owner = state.manuals.get(&parent)?;
                    (parent, owner.path, &owner.context)
                }
                None => (task.parent_span(), task.path(), task.context()),
            };
            let context = crate::context::apply(inherited, &options.context);
            let caller = task
                .frames
                .iter()
                .rev()
                .find(|frame| !frame.scope)
                .map(|frame| frame.function);
            let function = if let Some(&function) = state.manual_functions.get(name) {
                function
            } else {
                let function_id = state.ids.allocate().ok()?;
                self.span(
                    thread,
                    SpanRecord::FunctionDefined(Box::new(FunctionMetadata {
                        function_id,
                        fqn: name.into(),
                        display_name: name.into(),
                        source_file: None,
                        source_span: None,
                        kind: RuntimeFunctionKind::Native,
                        origin: RuntimeFunctionOrigin::UserDefined,
                        owner_type: None,
                        parent_function: None,
                        lambda_path: None,
                        definition_key: None,
                        package_name: None,
                        compilation_unit_hash: None,
                        build_id: None,
                        namespace: Vec::new(),
                        argument_layout: None,
                        source_map: None,
                        model_invoke: false,
                    })),
                );
                state.manual_functions.insert(name.into(), function_id);
                function_id
            };
            let path = self.path(
                state,
                thread,
                PathKey {
                    parent: parent_path,
                    caller,
                    site: 0,
                    caller_pc: None,
                    function,
                    edge: CallPathEdge::Synchronous,
                },
            )?;
            let id = options
                .reservation
                .and_then(TelemetryId::from_raw)
                .unwrap_or_else(allocate_telemetry_id);
            let started = self.clock.read();
            let captured_inputs = (!inputs.is_null() && options.inputs != Some(false))
                .then(|| self.capture(inputs))
                .flatten();
            let announced = captured_inputs.is_some();
            self.span_in_context(
                thread,
                &context,
                SpanRecord::ManualSpanAnnouncement(Box::new(ManualSpanAnnouncement {
                    id,
                    parent_id: parent,
                    call_path: path,
                    entered_at: started,
                    captured_inputs,
                    captured_type_args: None,
                })),
            );
            state.manuals.insert(
                id,
                Manual {
                    thread,
                    parent,
                    path,
                    started,
                    announced,
                    capture_output: options.output != Some(false),
                    capture_error: options.error != Some(false),
                    context,
                },
            );
            Some(id)
        })
    }

    pub(super) fn end_manual(
        &self,
        span: TelemetryId,
        manual: &Manual,
        outcome: Option<TraceOutcome>,
        value: Value,
    ) {
        let capture = (manual.capture_output && matches!(outcome, Some(TraceOutcome::Return)))
            || manual.capture_error
                && self.capture_http_bodies
                && matches!(outcome, Some(TraceOutcome::Error | TraceOutcome::Panic));
        self.span_in_context(
            manual.thread,
            &manual.context,
            SpanRecord::ManualSpanCompletion(Box::new(ManualSpanCompletion {
                id: span,
                parent_id: manual.parent,
                call_path: manual.path,
                entered_at: manual.started,
                exited_at: self.clock.read(),
                await_time: AwaitDuration::ZERO,
                outcome: outcome.map(invocation_outcome),
                requires_announcement: manual.announced,
                captured_value: capture.then(|| self.capture(value)).flatten(),
            })),
        );
    }
}
