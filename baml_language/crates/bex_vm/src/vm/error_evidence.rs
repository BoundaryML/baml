use bex_vm_types::{
    Function, Object,
    bytecode::OpCode,
    errors::{StackFrame, ThrowKind, VmThrown},
};
use btel_records::{
    ErrorFrame, FutureErrorLink, FutureErrorLookup, InheritedFrame, MAX_ERROR_FRAMES,
    MAX_INHERITED_FRAMES, MAX_INHERITED_TEXT_BYTES, NO_PC, OriginEvidence, OriginVia, RaiseKind,
    RaiseOrigin, RaiseStack, SpanRecord, UnresolvedOrigin, UnwindResult,
};
use btel_types::{
    CallPathId, ClockInstant, FunctionId, TelemetryId, TelemetryPolicyId, allocate_telemetry_id,
};

use super::{BexVm, Frame};
use crate::telemetry::LandingMatch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RaiseEntry {
    Vm,
    Host,
}

#[derive(Clone, Copy)]
pub(super) struct UnwindEvidence {
    raise: TelemetryId,
    raised_at: ClockInstant,
    origin: OriginEvidence,
    raise_frame: Option<usize>,
    on_path: bool,
    may_promote: bool,
    unwound: u32,
    held: Option<HeldRaise>,
}

#[derive(Clone, Copy)]
struct HeldRaise {
    kind: RaiseKind,
    function: Option<FunctionId>,
    pc: Option<u32>,
    call_path: CallPathId,
    frame_count: u32,
}

impl UnwindEvidence {
    pub(super) fn raised_at(&self) -> ClockInstant {
        self.raised_at
    }

    pub(super) fn holds_raise(&self) -> bool {
        self.held.is_some()
    }
}

fn clip(text: &str) -> String {
    if text.len() <= MAX_INHERITED_TEXT_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_INHERITED_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn raised(
    raise_id: TelemetryId,
    raised_at: ClockInstant,
    held: HeldRaise,
    raise_call: Option<TelemetryId>,
    raise_frame_may_promote: bool,
) -> SpanRecord<btel_snapshot::Snapshot, btel_snapshot::Snapshot> {
    SpanRecord::ErrorRaised {
        raise_id,
        raised_at,
        kind: held.kind,
        function: held.function,
        pc: held.pc,
        raise_call,
        raise_frame_may_promote,
        call_path: held.call_path,
        frame_count: held.frame_count,
    }
}

fn origin_evidence(raise: TelemetryId, origin: RaiseOrigin) -> OriginEvidence {
    match origin {
        RaiseOrigin::Fresh => OriginEvidence::Known(raise),
        RaiseOrigin::Proven { origin, .. } => OriginEvidence::Known(origin),
        RaiseOrigin::Ambiguous { candidates, .. } => OriginEvidence::Ambiguous(candidates),
        RaiseOrigin::Unresolved { reason, .. } => OriginEvidence::Unresolved(reason),
    }
}

fn carried(evidence: OriginEvidence, previous: Option<TelemetryId>, via: OriginVia) -> RaiseOrigin {
    match evidence {
        OriginEvidence::Known(origin) => RaiseOrigin::Proven {
            origin,
            previous,
            via,
        },
        OriginEvidence::Ambiguous(candidates) => RaiseOrigin::Ambiguous { candidates, via },
        OriginEvidence::Unresolved(reason) => RaiseOrigin::Unresolved { reason, via },
    }
}

fn from_match(found: LandingMatch, via: OriginVia) -> RaiseOrigin {
    match found {
        LandingMatch::Origin(evidence, previous) => carried(evidence, previous, via),
        LandingMatch::Ambiguous(candidates) => RaiseOrigin::Ambiguous { candidates, via },
        LandingMatch::Unresolved(reason) => RaiseOrigin::Unresolved { reason, via },
    }
}

fn writes_local(code: &bex_vm_types::bytecode::CompactCode, local: usize) -> bool {
    let operand = |at: usize| -> Option<usize> {
        let bytes = code.code.get(at..at + 4)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let mut pc = 0;
    while pc < code.code.len() {
        let Some(op) = code
            .code
            .get(pc)
            .and_then(|byte| OpCode::try_from(*byte).ok())
        else {
            return true;
        };
        let stored = match op {
            OpCode::StoreVar | OpCode::StoreVarLoadVar | OpCode::AddLocalSmall => {
                vec![operand(pc + 1)]
            }
            OpCode::StoreVar2 => vec![operand(pc + 1), operand(pc + 5)],
            OpCode::NarrowBind => vec![operand(pc + 5)],
            _ => Vec::new(),
        };
        if stored
            .iter()
            .any(|slot| slot.is_none_or(|slot| slot == local))
        {
            return true;
        }
        pc += op.encoded_size();
    }
    false
}

impl BexVm {
    fn frame_telemetry_function(&self, frame: usize) -> Option<FunctionId> {
        let ptr = self.frame_identity(frame)?;
        match self.get_object(ptr) {
            Object::Function(function) => function.telemetry_function_id,
            _ => None,
        }
    }

    fn frame_registered_function(&mut self, frame: usize) -> Option<FunctionId> {
        let ptr = self.frame_identity(frame)?;
        unsafe { self.define_telemetry_function(ptr) }
    }

    fn raise_kind(
        entry: RaiseEntry,
        function: Option<&Function>,
        pc: Option<usize>,
        thrown: &VmThrown,
    ) -> RaiseKind {
        if entry == RaiseEntry::Host {
            return RaiseKind::HostBoundary;
        }
        let opcode = function
            .and_then(|function| function.bytecode.compact.as_ref()?.code.get(pc?))
            .and_then(|byte| OpCode::try_from(*byte).ok());
        match opcode {
            Some(OpCode::Throw) => RaiseKind::Throw,
            Some(OpCode::Rethrow) => RaiseKind::Rethrow,
            Some(OpCode::Await) if thrown.throw_kind == ThrowKind::Rethrow => RaiseKind::Await,
            Some(OpCode::Await) => RaiseKind::AwaitCancelled,
            Some(
                OpCode::Call
                | OpCode::CallHooked
                | OpCode::CallLocal
                | OpCode::CallExactArgs
                | OpCode::CallIndirect
                | OpCode::VirtualCall
                | OpCode::SysOp,
            ) => RaiseKind::NativeBoundary,
            _ => RaiseKind::Runtime,
        }
    }

    fn rethrow_origin(&self, carried: Option<bex_vm_types::Value>) -> RaiseOrigin {
        let unresolved = RaiseOrigin::Unresolved {
            reason: UnresolvedOrigin::NoLanding,
            via: OriginVia::Rethrow,
        };
        let Some(context) = carried else {
            return unresolved;
        };
        let Some(book) = self
            .telemetry
            .as_ref()
            .and_then(|telemetry| telemetry.error_book_ref())
        else {
            return unresolved;
        };
        let live: Vec<(usize, Option<FunctionId>)> = (0..self.frames.len())
            .filter(|&frame| self.frame_is_bytecode(frame))
            .map(|frame| (frame, self.frame_telemetry_function(frame)))
            .collect();
        let stack = &*self.stack;
        from_match(
            book.lookup(&live, |slot| slot < stack.len() && stack[slot] == context),
            OriginVia::Rethrow,
        )
    }

    fn await_origin(&self) -> RaiseOrigin {
        let unresolved = |reason| RaiseOrigin::Unresolved {
            reason,
            via: OriginVia::Await,
        };
        let future = self
            .stack
            .last()
            .and_then(bex_vm_types::Value::as_object_ptr)
            .and_then(|ptr| match self.get_object(ptr) {
                Object::Future(future) => Some(future.id()),
                _ => None,
            });
        let Some(future) = future else {
            return unresolved(UnresolvedOrigin::NoFuture);
        };
        let Some(telemetry) = &self.telemetry else {
            return unresolved(UnresolvedOrigin::FutureLinkMissing);
        };
        match telemetry.future_error(future.as_usize() as u64) {
            FutureErrorLookup::Found(link) => {
                carried(link.origin, Some(link.raise), OriginVia::Await)
            }
            FutureErrorLookup::Missing => unresolved(UnresolvedOrigin::FutureLinkMissing),
            FutureErrorLookup::PossiblyEvicted => unresolved(UnresolvedOrigin::FutureLinkEvicted),
        }
    }

    fn error_frames(&mut self, raise_frame: Option<usize>) -> Vec<ErrorFrame> {
        (0..self.frames.len())
            .rev()
            .filter(|&frame| {
                !self
                    .pending_trace_hooks
                    .iter()
                    .any(|hook| hook.frame == frame && hook.evaluating)
            })
            .take(MAX_ERROR_FRAMES)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|frame| match self.frames[frame] {
                Frame::Native(ref native) => {
                    let function = native.function;
                    ErrorFrame {
                        function: match self.get_object(function) {
                            Object::Function(_) => unsafe {
                                self.define_telemetry_function(function)
                            },
                            _ => None,
                        },
                        pc: None,
                        native: true,
                    }
                }
                Frame::Bytecode(_) => ErrorFrame {
                    function: self.frame_registered_function(frame),
                    pc: self
                        .frame_pc(frame, raise_frame)
                        .map(|pc| u32::try_from(pc).unwrap_or(u32::MAX)),
                    native: false,
                },
            })
            .collect()
    }

    fn stack_is_observed(&self) -> bool {
        (0..self.frames.len())
            .all(|frame| !self.frame_is_bytecode(frame) || self.frame_receipt(frame).is_some())
    }

    #[cold]
    #[inline(never)]
    pub(super) fn begin_error_evidence(
        &mut self,
        thrown: &VmThrown,
        entry: RaiseEntry,
        current: Option<(usize, &'static Function)>,
        carried_context: Option<bex_vm_types::Value>,
        converted: bool,
    ) -> Option<UnwindEvidence> {
        if !self
            .telemetry
            .as_ref()
            .is_some_and(crate::telemetry::TelemetryState::error_evidence)
        {
            return None;
        }
        let live = self.frames.len();
        if let Some(telemetry) = &mut self.telemetry {
            telemetry.error_book().begin_raise(live);
        }
        let raise_id = allocate_telemetry_id();
        let raise_frame = self.live_bytecode_frame();
        let raise_function = match (raise_frame, current) {
            (Some(frame), Some((idx, function))) if frame == idx => Some(function),
            (Some(frame), _) => unsafe { self.load_function(frame) }.ok(),
            (None, _) => None,
        };
        let pc = raise_frame.and_then(|frame| self.frame_pc(frame, raise_frame));
        let kind = Self::raise_kind(entry, raise_function, pc, thrown);
        let origin = match kind {
            RaiseKind::Rethrow | RaiseKind::PanicRethrow => self.rethrow_origin(carried_context),
            RaiseKind::Await => self.await_origin(),
            _ if converted => RaiseOrigin::Unresolved {
                reason: UnresolvedOrigin::SourceNotRecorded,
                via: OriginVia::Normalization,
            },
            _ if thrown.throw_kind == ThrowKind::Rethrow => RaiseOrigin::Unresolved {
                reason: UnresolvedOrigin::NoLanding,
                via: OriginVia::Rethrow,
            },
            _ => RaiseOrigin::Fresh,
        };
        let raise_telemetry = raise_frame.and_then(|frame| self.frame_receipt(frame));
        let on_path = raise_telemetry.is_some() && self.stack_is_observed();
        let (function, frames) = if on_path {
            (
                raise_function.and_then(|function| function.telemetry_function_id),
                Vec::new(),
            )
        } else {
            (
                raise_frame.and_then(|frame| self.frame_registered_function(frame)),
                self.error_frames(raise_frame),
            )
        };
        let inherited_trace: Option<Vec<StackFrame>> = match origin {
            RaiseOrigin::Fresh | RaiseOrigin::Proven { .. } => None,
            _ => carried_context.and_then(|context| self.context_trace(context).ok()),
        };
        let inherited: Vec<InheritedFrame> = inherited_trace
            .as_deref()
            .map(|trace| {
                trace
                    .iter()
                    .take(MAX_INHERITED_FRAMES)
                    .map(|frame| InheritedFrame {
                        function_name: clip(&frame.function_name),
                        file: clip(&frame.file_path),
                        line: u32::try_from(frame.error_line).unwrap_or(u32::MAX),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let inherited_count =
            inherited_trace.map_or(0, |trace| u32::try_from(trace.len()).unwrap_or(u32::MAX));
        let may_promote = raise_telemetry.is_some_and(|frame| !frame.is_span())
            && raise_function.is_some_and(|function| {
                function.telemetry_policy_id.load() != TelemetryPolicyId::NONE
            });
        let pc = pc.map(|pc| u32::try_from(pc).unwrap_or(u32::MAX));
        let frame_count = u32::try_from(self.frames.len()).unwrap_or(u32::MAX);
        let telemetry = self.telemetry.as_mut().expect("checked above");
        if origin != RaiseOrigin::Fresh {
            telemetry.write_error_record(SpanRecord::ErrorRaiseOrigin { raise_id, origin });
        }
        if !frames.is_empty() || !inherited.is_empty() {
            telemetry.write_error_record(SpanRecord::ErrorRaiseStack(Box::new(RaiseStack {
                raise_id,
                frames,
                inherited,
                inherited_count,
            })));
        }
        let raised_at = telemetry.clock().read();
        let raise_call = raise_telemetry
            .filter(|frame| frame.is_span())
            .map(|_| telemetry.active_id());
        let call_path = if on_path {
            telemetry.active_call_path()
        } else {
            CallPathId::ROOT
        };
        let held = HeldRaise {
            kind,
            function,
            pc,
            call_path,
            frame_count,
        };
        let held = if raise_call.is_some() || may_promote {
            telemetry.write_error_record(raised(
                raise_id,
                raised_at,
                held,
                raise_call,
                may_promote,
            ));
            None
        } else {
            Some(held)
        };
        Some(UnwindEvidence {
            raise: raise_id,
            raised_at,
            origin: origin_evidence(raise_id, origin),
            raise_frame,
            on_path,
            may_promote,
            unwound: 0,
            held,
        })
    }

    pub(super) fn exception_evidence(
        &mut self,
        thrown: &VmThrown,
        entry: RaiseEntry,
        current: Option<(usize, &'static Function)>,
    ) -> Result<(super::InFlightContext, Option<UnwindEvidence>), super::VmError> {
        let (context, converted) = self.in_flight_context(thrown.context, thrown.value)?;
        let carried = match &context {
            super::InFlightContext::Carried(context) => Some(*context),
            super::InFlightContext::Fresh { .. } => None,
        };
        let evidence = self.begin_error_evidence(thrown, entry, current, carried, converted);
        Ok((context, evidence))
    }

    #[cold]
    pub(super) fn release_held_raise(&mut self, evidence: &mut UnwindEvidence) {
        if let (Some(held), Some(telemetry)) = (evidence.held.take(), &mut self.telemetry) {
            telemetry.write_error_record(raised(
                evidence.raise,
                evidence.raised_at,
                held,
                None,
                false,
            ));
        }
    }

    fn write_unwind_end(
        &mut self,
        evidence: UnwindEvidence,
        result: UnwindResult,
        handler_function: Option<FunctionId>,
        handler_pc: Option<u32>,
    ) {
        let Some(telemetry) = &mut self.telemetry else {
            return;
        };
        let record = match evidence.held {
            Some(held) => SpanRecord::ErrorRaisedAndEnded {
                raise_id: evidence.raise,
                raised_at: evidence.raised_at,
                kind: held.kind,
                function: held.function,
                pc: held.pc.unwrap_or(NO_PC),
                call_path: held.call_path,
                frame_count: held.frame_count,
                result,
                handler_function,
                handler_pc: handler_pc.unwrap_or(NO_PC),
                unwound_frames: evidence.unwound,
            },
            None => SpanRecord::ErrorUnwindEnded {
                raise_id: evidence.raise,
                result,
                handler_function,
                handler_pc,
                unwound_frames: evidence.unwound,
            },
        };
        telemetry.write_error_record(record);
    }

    #[inline]
    pub(super) fn error_frame_unwound(&mut self, evidence: &mut UnwindEvidence, depth: usize) {
        evidence.unwound = evidence.unwound.saturating_add(1);
        if evidence.may_promote && evidence.raise_frame == Some(depth) {
            self.error_raise_frame_completed(evidence);
        }
    }

    #[cold]
    fn error_raise_frame_completed(&mut self, evidence: &mut UnwindEvidence) {
        evidence.may_promote = false;
        if let Some(telemetry) = &mut self.telemetry {
            telemetry.write_error_record(SpanRecord::ErrorRaiseFrameCompleted {
                raise_id: evidence.raise,
            });
        }
    }

    #[cold]
    pub(super) fn error_caught(
        &mut self,
        evidence: UnwindEvidence,
        depth: usize,
        function: &Function,
        context_local: usize,
        context_slot: usize,
        handler_pc: usize,
    ) {
        let trusted = function
            .bytecode
            .compact
            .as_ref()
            .is_some_and(|code| !writes_local(code, context_local));
        let handler_function = if evidence.on_path {
            self.frame_telemetry_function(depth)
        } else {
            self.frame_registered_function(depth)
        };
        let Some(telemetry) = &mut self.telemetry else {
            return;
        };
        telemetry.error_book().land(
            depth,
            handler_function,
            handler_pc,
            context_slot,
            trusted,
            evidence.raise,
            evidence.origin,
        );
        self.write_unwind_end(
            evidence,
            UnwindResult::Caught,
            handler_function,
            u32::try_from(handler_pc).ok(),
        );
    }

    #[cold]
    pub(super) fn error_hook_fallback(&mut self, evidence: UnwindEvidence) {
        self.write_unwind_end(evidence, UnwindResult::Caught, None, None);
    }

    #[cold]
    pub(super) fn error_not_caught(&mut self, evidence: UnwindEvidence, result: UnwindResult) {
        let Some(telemetry) = &mut self.telemetry else {
            return;
        };
        if matches!(
            result,
            UnwindResult::Unhandled | UnwindResult::EscapedToNative
        ) {
            telemetry.error_book().set_escaped(FutureErrorLink {
                raise: evidence.raise,
                origin: evidence.origin,
            });
        }
        self.write_unwind_end(evidence, result, None, None);
    }

    pub fn link_escaped_error_to_future(&mut self, future: bex_vm_types::types::FutureId) {
        let Some(telemetry) = &mut self.telemetry else {
            return;
        };
        if let Some(link) = telemetry.take_escaped_error() {
            telemetry.link_future_error(future.as_usize() as u64, link);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::{Arc, atomic::AtomicBool};

    use bex_vm_types::Object;
    use btel_records::{SpanRecord, TimingRecord, UnwindResult};
    use btel_settings::mode::AutoTelemetryLevel;
    use btel_types::CallPathId;

    use crate::{
        BexVm, VmExecState,
        telemetry::{
            FORCE_ERROR_EVIDENCE, TelemetryPolicies, TelemetryPolicy, TelemetryState, test_runtime,
        },
    };

    const SOURCE: &str = r#"
        class Failure { code int }
        function Thrower(n: int) -> int throws Failure { throw Failure { code: n } }
        function Main() -> int { Thrower(1) catch (e) { Failure => 0 } }
    "#;

    const THROUGH_SPAN: &str = r#"
        class Failure { code int }
        function Thrower(n: int) -> int throws Failure { throw Failure { code: n } }
        function Middle(n: int) -> int throws Failure { Thrower(n) + 1 }
        function Main() -> int { Middle(1) catch (e) { Failure => 0 } }
    "#;

    const PROMOTE_ERRORS: TelemetryPolicy = TelemetryPolicy {
        promote_errors: true,
        ..TelemetryPolicy::NONE
    };

    const SPAN: TelemetryPolicy = TelemetryPolicy {
        span_from_entry: true,
        ..TelemetryPolicy::NONE
    };

    fn run(evidence: bool, promote: bool, level: AutoTelemetryLevel) -> Vec<String> {
        let policies: &[(&str, TelemetryPolicy)] = if promote {
            &[("user.Thrower", PROMOTE_ERRORS)]
        } else {
            &[]
        };
        run_source(SOURCE, evidence, level, policies)
    }

    fn run_source(
        source: &str,
        evidence: bool,
        level: AutoTelemetryLevel,
        policies: &[(&str, TelemetryPolicy)],
    ) -> Vec<String> {
        FORCE_ERROR_EVIDENCE.with(|force| force.set(evidence));
        let program = baml_test_support::compile_source(source);
        let callables = program.rendered_callables();
        let entry = callables["user.Main"].object.raw();
        let targets: Vec<_> = policies
            .iter()
            .map(|(name, policy)| (callables[*name].object.raw(), *policy))
            .collect();
        let mut vm = BexVm::from_program(program, Arc::new(AtomicBool::new(false))).unwrap();
        vm.telemetry = Some(TelemetryState::new_root(
            Arc::new(TelemetryPolicies::with_auto_level(level)),
            btel_clock::ClockRuntime::new(btel_clock::ClockMode::Monotonic).start_run(),
            test_runtime(),
        ));
        for (index, policy) in targets {
            let Object::Function(function) = (unsafe { vm.heap.compile_time_ptr(index).get() })
            else {
                unreachable!()
            };
            vm.telemetry
                .as_ref()
                .unwrap()
                .set_policy(function, policy)
                .unwrap();
        }
        vm.set_entry_point(vm.heap.compile_time_ptr(entry), &[]);
        loop {
            match vm.exec().unwrap() {
                VmExecState::EarlyYield => {}
                VmExecState::Complete(_) => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        FORCE_ERROR_EVIDENCE.with(|force| force.set(false));
        let telemetry = vm.telemetry.as_ref().unwrap();
        assert!(telemetry.timing_records().iter().all(|record| matches!(
            record,
            TimingRecord::ThreadSelected { .. } | TimingRecord::FunctionTimingCompletion { .. }
        )));
        telemetry
            .span_records()
            .iter()
            .filter_map(|record| match record {
                SpanRecord::ErrorRaiseOrigin { .. } => Some("origin".into()),
                SpanRecord::ErrorRaiseStack(stack) => {
                    Some(format!("stack frames={}", stack.frames.len()))
                }
                SpanRecord::ErrorRaised {
                    raise_call,
                    raise_frame_may_promote,
                    call_path,
                    frame_count,
                    ..
                } => Some(format!(
                    "raise call={} promote={raise_frame_may_promote} path={} count={frame_count}",
                    raise_call.is_some(),
                    *call_path != CallPathId::ROOT,
                )),
                SpanRecord::ErrorRaisedAndEnded {
                    call_path,
                    frame_count,
                    result,
                    unwound_frames,
                    ..
                } => Some(format!(
                    "raise+end path={} count={frame_count} caught={} frames={unwound_frames}",
                    *call_path != CallPathId::ROOT,
                    *result == UnwindResult::Caught
                )),
                SpanRecord::FunctionSpanCompletionErrored { .. } => Some("failed".into()),
                SpanRecord::LateFunctionSpanCompletionErrored { .. } => Some("late".into()),
                SpanRecord::ErrorRaiseFrameCompleted { .. } => Some("marker".into()),
                SpanRecord::ErrorUnwindEnded {
                    result,
                    unwound_frames,
                    ..
                } => Some(format!(
                    "end caught={} frames={unwound_frames}",
                    *result == UnwindResult::Caught
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_promoted_raise_frame_completes_before_its_marker() {
        assert_eq!(
            run(true, true, AutoTelemetryLevel::Medium),
            [
                "raise call=false promote=true path=true count=2",
                "late",
                "marker",
                "end caught=true frames=1",
            ]
        );
    }

    #[test]
    fn an_observed_stack_is_named_by_its_call_path_alone() {
        assert_eq!(
            run(true, false, AutoTelemetryLevel::Medium),
            ["raise+end path=true count=2 caught=true frames=1"]
        );
    }

    #[test]
    fn a_retained_call_completes_after_its_raise() {
        assert_eq!(
            run_source(
                THROUGH_SPAN,
                true,
                AutoTelemetryLevel::Medium,
                &[("user.Middle", SPAN)]
            ),
            [
                "raise call=false promote=false path=true count=3",
                "failed",
                "end caught=true frames=2",
            ]
        );
    }

    #[test]
    fn unobserved_frames_are_listed_explicitly() {
        assert_eq!(
            run(true, false, AutoTelemetryLevel::Low),
            [
                "stack frames=2",
                "raise+end path=false count=2 caught=true frames=1",
            ]
        );
    }

    #[test]
    fn no_raise_evidence_is_built_without_a_recording() {
        assert_eq!(run(false, true, AutoTelemetryLevel::Medium), ["late"]);
    }
}
