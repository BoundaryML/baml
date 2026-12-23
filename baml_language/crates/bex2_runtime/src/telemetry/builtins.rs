//! Native backing of the BAML trace controls and owned spans.

use std::{
    any::TypeId,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bex2_abi::{
    OSWorker,
    telemetry::{
        RuntimeTelemetry, TRACE_EMPTY, TRACE_HIDDEN, TRACE_RICH, TRACE_SPAN, TRACE_TIMING,
        TraceBuiltin, TraceContext, TraceContextPatch, TraceOutcome, TraceScalar, TraceSelection,
    },
};
use bex2_heap_types::{
    ClassObject, EnumVariantObject, LangPackage, MapObject, ObjectLayout, RustInstanceObject,
    ThinPtr, Value,
};

use crate::reflect::{program_of, throw_user_panic};

struct Reservation {
    runtime: usize,
    id: u64,
    selection: TraceSelection,
    claimed: AtomicBool,
}

// Scope identity prevents two runtime-local span numbers from comparing equal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpanId {
    pub(crate) runtime: usize,
    pub(crate) id: u64,
}

pub(crate) unsafe fn span_id(value: Value) -> Option<SpanId> {
    unsafe { payload::<SpanId>(value) }.copied()
}

struct Span {
    sink: Option<Arc<dyn RuntimeTelemetry>>,
    runtime: usize,
    id: u64,
    closed: AtomicBool,
}

impl Span {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
            || self.id != 0
                && self
                    .sink
                    .as_ref()
                    .is_some_and(|sink| sink.manual_closed(self.id))
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(sink) = &self.sink {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                sink.manual_finish(self.id, None, Value::NULL);
            }));
        }
    }
}

fn class(worker: &OSWorker, name: &str) -> Option<ThinPtr<ClassObject>> {
    let package = program_of(worker)?.lang_package(LangPackage::Trace)?;
    let package = unsafe { package.as_ref() };
    unsafe { package.classes.as_slice_unchecked() }
        .iter()
        .find(|entry| &*entry.key.name == name && entry.key.namespace.is_empty())
        .map(|entry| entry.value)
}

fn alloc<T: Send + Sync + 'static>(worker: &mut OSWorker, name: &str, payload: T) -> Value {
    class(worker, name).map_or(Value::NULL, |class| {
        worker.alloc_rust_handle(Some(class), payload)
    })
}

unsafe fn payload<T: 'static>(value: Value) -> Option<&'static T> {
    let ptr = value.as_ptr()?;
    if unsafe { ptr.as_ref().layout() } != ObjectLayout::RustInstance {
        return None;
    }
    let instance = unsafe { ptr.cast::<RustInstanceObject>().as_ref() };
    let data = instance.payload();
    if (data.vtable()?.type_id)() != TypeId::of::<T>() {
        return None;
    }
    unsafe { data.data().cast::<T>().as_ref() }
}

fn runtime_id(worker: &OSWorker) -> usize {
    Arc::as_ptr(worker.runtime()).addr()
}

fn span_error(worker: &mut OSWorker, message: &str) -> Value {
    if let Some(class) = class(worker, "SpanError") {
        let message = worker.alloc_string_val(message);
        let error = crate::reflect::alloc_instance_with_fields(worker, class, &[], &[message]);
        worker.raise_exception(error);
    } else {
        throw_user_panic(worker, message);
    }
    Value::NULL
}

unsafe fn mode(value: Value) -> Option<u8> {
    let ptr = value.as_ptr()?;
    if unsafe { ptr.as_ref().layout() } == ObjectLayout::EnumVariant {
        let name = unsafe { ptr.cast::<EnumVariantObject>().as_ref() }
            .name
            .clone();
        match &*name {
            "Hidden" => Some(TRACE_HIDDEN),
            "Timing" => Some(TRACE_TIMING),
            "Span" => Some(TRACE_SPAN),
            _ => None,
        }
    } else {
        None
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_trace_select(worker: *mut OSWorker, h: u64, p: u64) {
    let worker = unsafe { &mut *worker };
    let value = unsafe { Value::from_words([h, p]) };
    let selection = if let Some(reserved) = unsafe { payload::<Reservation>(value) } {
        if reserved.runtime != runtime_id(worker) || reserved.claimed.swap(true, Ordering::AcqRel) {
            throw_user_panic(
                worker,
                "trace reservation was already used or belongs to a different runtime",
            );
            return;
        }
        let mut selection = reserved.selection.clone();
        selection.reservation = (reserved.id != 0).then_some(reserved.id);
        selection.mode = Some(TRACE_SPAN);
        Some(selection)
    } else {
        unsafe { payload::<TraceSelection>(value) }.cloned()
    };
    worker
        .runtime()
        .observe_telemetry(|sink| sink.select(super::task(worker), selection));
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_trace_clear(worker: *mut OSWorker) {
    let worker = unsafe { &*worker };
    worker
        .runtime()
        .observe_telemetry(|sink| sink.select(super::task(worker), None));
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_trace_builtin_call(
    worker: *mut OSWorker,
    operation: u8,
    args: *const Value,
    argc: usize,
    output: *mut Value,
) {
    let worker = unsafe { &mut *worker };
    let args = if argc == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args, argc) }
    };
    let arg = |index| args.get(index).copied().unwrap_or(Value::NULL);
    let first = arg(0);
    let runtime = runtime_id(worker);
    let task = super::task(worker);
    let out = match operation {
        x if x == TraceBuiltin::RejectAttachment as u8 => {
            if worker
                .runtime()
                .observe_telemetry(|sink| sink.take_selection(task))
                == Some(true)
            {
                throw_user_panic(worker, "$trace cannot be attached to a native function");
            }
            Value::NULL
        }
        x if x == TraceBuiltin::ContextOptions as u8 || x == TraceBuiltin::SetContext as u8 => {
            let receiver = x == TraceBuiltin::SetContext as u8;
            let index = usize::from(receiver);
            let mut selection = if receiver {
                unsafe { payload::<TraceSelection>(first) }
                    .cloned()
                    .unwrap_or_default()
            } else {
                TraceSelection::default()
            };
            let patch = unsafe { context_patch(arg(index), arg(index + 1)) };
            selection.context.metadata.extend(patch.metadata);
            if patch.distinct_id.is_some() {
                selection.context.distinct_id = patch.distinct_id;
            }
            alloc(worker, "Options", selection)
        }
        x if x == TraceBuiltin::CurrentContext as u8 => {
            let context = worker
                .runtime()
                .observe_telemetry(|sink| sink.current_context(task))
                .or_else(|| worker.runtime().launch_trace_context.get().cloned())
                .unwrap_or_default();
            materialize_context(worker, context)
        }
        x if x == TraceBuiltin::Inspect as u8 => {
            let options = unsafe { payload::<TraceSelection>(first) }
                .cloned()
                .unwrap_or_default();
            materialize_settings(worker, options)
        }
        x if x == TraceBuiltin::InspectReserved as u8 => {
            let mut options = unsafe { payload::<Reservation>(first) }
                .map(|reservation| reservation.selection.clone())
                .unwrap_or_default();
            options.mode = Some(TRACE_SPAN);
            materialize_settings(worker, options)
        }
        x if x == TraceBuiltin::HookSettings as u8 || x == TraceBuiltin::HookEnabled as u8 => {
            match worker
                .runtime()
                .observe_telemetry(|sink| sink.settings(task))
                .flatten()
            {
                Some(options) if x == TraceBuiltin::HookSettings as u8 => {
                    materialize_settings(worker, options)
                }
                Some(_) => Value::boolean(true),
                None => Value::NULL,
            }
        }
        x if x == TraceBuiltin::ApplyHook as u8 => {
            if let Some(options) = unsafe { payload::<TraceSelection>(first) } {
                worker
                    .runtime()
                    .observe_telemetry(|sink| sink.apply_hook(task, options.clone()));
            }
            Value::NULL
        }
        x if x == TraceBuiltin::Options as u8 => alloc(
            worker,
            "Options",
            TraceSelection {
                mode: unsafe { mode(first) },
                ..Default::default()
            },
        ),
        x if x == TraceBuiltin::SpanOptions as u8 || x == TraceBuiltin::SetSpan as u8 => {
            let receiver = x == TraceBuiltin::SetSpan as u8;
            let mut selection = if receiver {
                unsafe { payload::<TraceSelection>(first) }
                    .cloned()
                    .unwrap_or_default()
            } else {
                TraceSelection::default()
            };
            let index = usize::from(receiver);
            let inputs = arg(index).as_boolean();
            let output = arg(index + 1).as_boolean();
            let error = arg(index + 2).as_boolean();
            selection.mode = Some(
                if inputs == Some(false) && output == Some(false) && error == Some(false) {
                    TRACE_EMPTY
                } else if inputs == Some(true) && output == Some(true) && error == Some(true) {
                    TRACE_RICH
                } else {
                    TRACE_SPAN
                },
            );
            selection.inputs = inputs;
            selection.output = output;
            selection.error = error;
            alloc(worker, "Options", selection)
        }
        x if x == TraceBuiltin::SetMode as u8 => {
            let mut selection = unsafe { payload::<TraceSelection>(first) }
                .cloned()
                .unwrap_or_default();
            selection.mode = unsafe { mode(arg(1)) };
            alloc(worker, "Options", selection)
        }
        x if x == TraceBuiltin::Reserve as u8 => {
            let selection = unsafe { payload::<TraceSelection>(first) }
                .cloned()
                .unwrap_or_default();
            let id = worker
                .runtime()
                .observe_telemetry(|sink| sink.reserve_id())
                .unwrap_or(0);
            alloc(
                worker,
                "ReservedSpan",
                Reservation {
                    runtime,
                    id,
                    selection,
                    claimed: AtomicBool::new(false),
                },
            )
        }
        x if x == TraceBuiltin::ReservedId as u8 => {
            let id =
                unsafe { payload::<Reservation>(first) }.map_or(0, |reservation| reservation.id);
            alloc(worker, "SpanId", SpanId { runtime, id })
        }
        x if x == TraceBuiltin::CurrentId as u8 => {
            if let Some(id) = worker
                .runtime()
                .observe_telemetry(|sink| sink.current_id(task))
                .flatten()
            {
                alloc(worker, "SpanId", SpanId { runtime, id })
            } else {
                Value::NULL
            }
        }
        x if x == TraceBuiltin::InvalidPassthrough as u8 => {
            throw_user_panic(
                worker,
                "trace._passthrough requires a pass-through invocation",
            );
            Value::NULL
        }
        x if x == TraceBuiltin::InvalidCreate as u8 => span_error(
            worker,
            "trace._create_span requires a pass-through invocation",
        ),
        x if x == TraceBuiltin::Passthrough as u8 => {
            let options = worker
                .runtime()
                .observe_telemetry(|sink| sink.settings(task))
                .flatten()
                .unwrap_or_default();
            alloc(worker, "Options", options)
        }
        x if x == TraceBuiltin::Start as u8 || x == TraceBuiltin::Create as u8 => {
            let configured = x == TraceBuiltin::Create as u8;
            let name = unsafe { bex2_heap::read_string_str(first) }
                .map(str::to_owned)
                .or_else(|| crate::reflect::callable::telemetry_callable_name(first));
            let parent = (!configured)
                .then(|| unsafe { payload::<Span>(arg(2)) })
                .flatten();
            match name {
                _ if parent.is_some_and(|span| span.runtime != runtime || span.is_closed()) => {
                    span_error(
                        worker,
                        "parent span is closed or belongs to another runtime",
                    )
                }
                Some(name) if !name.is_empty() => {
                    let options = if configured {
                        unsafe { payload::<TraceSelection>(arg(2)) }
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        TraceSelection {
                            context: unsafe { context_patch(arg(3), arg(4)) },
                            ..Default::default()
                        }
                    };
                    let sink = worker.runtime().telemetry.get().cloned();
                    let id = worker
                        .runtime()
                        .observe_telemetry(|sink| unsafe {
                            sink.manual_start(
                                task,
                                &name,
                                arg(1),
                                parent.map(|span| span.id),
                                &options,
                            )
                        })
                        .flatten()
                        .unwrap_or(0);
                    alloc(
                        worker,
                        "Span",
                        Span {
                            sink,
                            runtime,
                            id,
                            closed: AtomicBool::new(false),
                        },
                    )
                }
                Some(_) => span_error(worker, "span name must not be empty"),
                None => span_error(worker, "span target must be a name or a BAML function"),
            }
        }
        x if x == TraceBuiltin::Id as u8 => {
            let id = unsafe { payload::<Span>(first) }
                .filter(|span| {
                    span.sink
                        .as_ref()
                        .is_some_and(|sink| sink.manual_has_recorded_id())
                })
                .map_or(0, |span| span.id);
            if id == 0 {
                Value::NULL
            } else {
                alloc(worker, "SpanId", SpanId { runtime, id })
            }
        }
        x if x == TraceBuiltin::IsClosed as u8 => {
            let closed = unsafe { payload::<Span>(first) }.is_none_or(Span::is_closed);
            Value::boolean(closed)
        }
        x if x == TraceBuiltin::Activate as u8 => {
            if let Some(span) = unsafe { payload::<Span>(first) }
                && (span.runtime != runtime
                    || span.is_closed()
                    || span.id != 0
                        && !worker
                            .runtime()
                            .observe_telemetry(|sink| sink.manual_activate(task, span.id))
                            .unwrap_or(false))
            {
                span_error(worker, "trace.Span.run cannot activate a closed span");
            }
            Value::NULL
        }
        _ => {
            let outcome = match operation {
                x if x == TraceBuiltin::Finish as u8 => Some(TraceOutcome::Return),
                x if x == TraceBuiltin::Fail as u8 || x == TraceBuiltin::FailWithContext as u8 => {
                    Some(TraceOutcome::Error)
                }
                _ => None,
            };
            if let Some(span) = unsafe { payload::<Span>(first) }
                && !span.closed.swap(true, Ordering::AcqRel)
                && let Some(sink) = &span.sink
            {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                    sink.manual_finish(span.id, outcome, arg(1));
                }));
            }
            Value::NULL
        }
    };
    unsafe { *output = out };
}

unsafe fn context_patch(map: Value, distinct_id: Value) -> TraceContextPatch {
    let distinct_id = unsafe { bex2_heap::read_string_str(distinct_id) }.map(str::to_owned);
    let mut patch = TraceContextPatch {
        distinct_id,
        ..Default::default()
    };
    if unsafe { bex2_abi::value_layout(map) } == Some(ObjectLayout::Map) {
        let ptr = bex2_abi::value_as_raw_ptr(map).cast::<MapObject>();
        for (key, value, _) in unsafe { MapObject::entries(ptr) } {
            if let Some(key) = unsafe { bex2_heap::read_string_str(key) } {
                let value = if let Some(value) = value.as_boolean() {
                    Some(TraceScalar::Bool(value))
                } else if let Some(value) = value.as_int() {
                    Some(TraceScalar::Int(value))
                } else if let Some(value) = value.as_float() {
                    Some(TraceScalar::Float(value))
                } else {
                    unsafe { bex2_heap::read_string_str(value) }
                        .map(|value| TraceScalar::Text(value.into()))
                };
                patch.metadata.insert(key.into(), value);
            }
        }
    }
    patch
}

fn materialize_context(worker: &mut OSWorker, context: TraceContext) -> Value {
    let Some(class) = class(worker, "Context") else {
        return Value::NULL;
    };
    let mark = worker.root_mark();
    let map = allocate_metadata(
        worker,
        context
            .metadata
            .into_iter()
            .map(|(key, value)| (key, Some(value))),
    );

    let distinct_id = context
        .distinct_id
        .as_deref()
        .map_or(Value::NULL, |id| worker.alloc_string_val(id));
    let out = crate::reflect::alloc_instance_with_fields(
        worker,
        class,
        &[],
        &[distinct_id, worker.get_root(map)],
    );
    worker.pop_roots_to(mark);
    out
}

fn allocate_metadata(
    worker: &mut OSWorker,
    metadata: impl ExactSizeIterator<Item = (String, Option<TraceScalar>)>,
) -> usize {
    let key_type = worker.alloc_type(None, baml_type::RealizedTy::String);
    let value_type = worker.alloc_type(None, baml_type::RealizedTy::Unknown);
    let map_value = worker.alloc_map_val(metadata.len(), key_type, value_type);
    let map = worker.push_root(map_value);
    for (key, value) in metadata {
        let item_mark = worker.root_mark();
        let key = worker.alloc_string_val(&key);
        let key = worker.push_root(key);
        let value = match value {
            None => Value::NULL,
            Some(TraceScalar::Bool(value)) => Value::boolean(value),
            Some(TraceScalar::Int(value)) => Value::int(value),
            Some(TraceScalar::Float(value)) => Value::float(value),
            Some(TraceScalar::Text(value)) => worker.alloc_string_val(&value),
        };
        unsafe { crate::ops::map_set(worker, worker.get_root(map), worker.get_root(key), value) };
        worker.pop_roots_to(item_mark);
    }
    map
}

fn materialize_settings(worker: &mut OSWorker, options: TraceSelection) -> Value {
    let (Some(settings), Some(capture), Some(context)) = (
        class(worker, "Settings"),
        class(worker, "Capture"),
        class(worker, "ContextOptions"),
    ) else {
        return Value::NULL;
    };
    let mark = worker.root_mark();
    let mode = options
        .mode
        .map_or(Value::NULL, |mode| mode_value(worker, mode));
    let mode = worker.push_root(mode);
    let flag = |value: Option<bool>| value.map_or(Value::NULL, Value::boolean);
    let capture = crate::reflect::alloc_instance_with_fields(
        worker,
        capture,
        &[],
        &[
            flag(options.inputs),
            flag(options.output),
            flag(options.error),
        ],
    );
    let capture = worker.push_root(capture);
    let metadata = allocate_metadata(worker, options.context.metadata.into_iter());
    let distinct = options
        .context
        .distinct_id
        .as_deref()
        .map_or(Value::NULL, |id| worker.alloc_string_val(id));
    let context = crate::reflect::alloc_instance_with_fields(
        worker,
        context,
        &[],
        &[distinct, worker.get_root(metadata)],
    );
    let out = crate::reflect::alloc_instance_with_fields(
        worker,
        settings,
        &[],
        &[worker.get_root(mode), worker.get_root(capture), context],
    );
    worker.pop_roots_to(mark);
    out
}

fn mode_value(worker: &OSWorker, mode: u8) -> Value {
    let Some(package) =
        program_of(worker).and_then(|program| program.lang_package(LangPackage::Trace))
    else {
        return Value::NULL;
    };
    let package = unsafe { package.as_ref() };
    let Some(entry) = (unsafe { package.enums.as_slice_unchecked() })
        .iter()
        .find(|entry| &*entry.key.name == "Mode")
    else {
        return Value::NULL;
    };
    let enumeration = unsafe { entry.value.as_ref() };
    let name = match mode {
        TRACE_HIDDEN => "Hidden",
        TRACE_TIMING => "Timing",
        _ => "Span",
    };
    enumeration
        .variants()
        .iter()
        .copied()
        .find(|variant| &*unsafe { variant.as_ref() }.name == name)
        .map_or(Value::NULL, |variant| unsafe {
            bex2_abi::enum_variant_to_value(variant)
        })
}
