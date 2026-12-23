//! The compiled-code observation ABI. Calls are leaf operations: they do not
//! allocate on the BAML heap, suspend or call back into BAML.

use bex2_abi::{
    OSWorker,
    telemetry::{TraceOutcome, TraceRaise},
};
use bex2_heap_types::Value;

pub(crate) mod builtins;

#[inline]
fn task(worker: &OSWorker) -> usize {
    let task = worker.ext.current_task.get();
    if task.is_null() {
        std::ptr::from_ref(worker).addr()
    } else {
        task.addr()
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_enter(
    worker: *mut OSWorker,
    function: usize,
    caller_pc: usize,
    kind: u8,
) -> u64 {
    let worker = unsafe { &*worker };
    worker
        .runtime()
        .observe_telemetry(|sink| sink.enter(task(worker), function, caller_pc, kind))
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_tail(worker: *mut OSWorker, frame: u64) {
    if frame == 0 {
        return;
    }
    let worker = unsafe { &*worker };
    worker
        .runtime()
        .observe_telemetry(|sink| sink.tail(task(worker), frame));
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_exit(
    worker: *mut OSWorker,
    frame: u64,
    failed: u8,
    value_header: u64,
    value_payload: u64,
) {
    if frame == 0 {
        return;
    }
    let worker = unsafe { &*worker };
    worker.runtime().observe_telemetry(|sink| {
        let (outcome, value) = if failed == 0 {
            (TraceOutcome::Return, unsafe {
                Value::from_words([value_header, value_payload])
            })
        } else {
            let error = worker.ext.thrown_value;
            let scheduler = worker
                .runtime()
                .scheduler
                .load(std::sync::atomic::Ordering::Acquire);
            let outcome = if !scheduler.is_null()
                && unsafe { &*scheduler.cast::<bex2_scheduler::Scheduler>() }
                    .is_cancelled_exception(error)
            {
                TraceOutcome::Cancelled
            } else if error.is_panic() {
                TraceOutcome::Panic
            } else {
                TraceOutcome::Error
            };
            (outcome, error)
        };
        unsafe { sink.exit(task(worker), frame, outcome, value) };
    });
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_log(
    worker: *mut OSWorker,
    function: usize,
    level: u8,
    value_header: u64,
    value_payload: u64,
) {
    let worker = unsafe { &*worker };
    worker.runtime().observe_telemetry(|sink| {
        let value = unsafe { Value::from_words([value_header, value_payload]) };
        unsafe { sink.log(task(worker), function, level, value) };
    });
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_unwind(
    worker: *mut OSWorker,
    caught: u8,
    raise: u8,
) {
    let worker = unsafe { &*worker };
    worker.runtime().observe_telemetry(|sink| {
        let raise = match raise {
            x if x == TraceRaise::Throw as u8 => TraceRaise::Throw,
            x if x == TraceRaise::Rethrow as u8 => TraceRaise::Rethrow,
            x if x == TraceRaise::Await as u8 => {
                let scheduler = worker
                    .runtime()
                    .scheduler
                    .load(std::sync::atomic::Ordering::Acquire);
                if !scheduler.is_null()
                    && unsafe { &*scheduler.cast::<bex2_scheduler::Scheduler>() }
                        .is_cancelled_exception(worker.ext.thrown_value)
                {
                    TraceRaise::AwaitCancelled
                } else {
                    TraceRaise::Await
                }
            }
            _ => TraceRaise::Runtime,
        };
        sink.unwind(task(worker), caught != 0, raise);
    });
}

#[cfg(not(target_arch = "wasm32"))]
mod http {
    use std::{
        ffi::c_void,
        panic::{AssertUnwindSafe, catch_unwind},
        sync::Arc,
    };

    use bex2_abi::telemetry::RuntimeTelemetry;
    use bex2_heap_types::http_trace::{HttpEvent, HttpRequest};

    use super::{OSWorker, task};

    struct HttpHandle {
        sink: Arc<dyn RuntimeTelemetry>,
        span: u64,
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn baml_native_rt_http_trace_open(
        worker: *mut OSWorker,
        request: *const c_void,
    ) -> *mut c_void {
        let worker = unsafe { &*worker };
        let Some(sink) = worker.runtime().telemetry.get() else {
            return std::ptr::null_mut();
        };
        let request = unsafe { &*request.cast::<HttpRequest<'_>>() };
        worker
            .runtime()
            .observe_telemetry(|observer| {
                observer
                    .http_open(task(worker), request)
                    .map_or(std::ptr::null_mut(), |span| {
                        Box::into_raw(Box::new(HttpHandle {
                            sink: Arc::clone(sink),
                            span,
                        }))
                        .cast()
                    })
            })
            .unwrap_or(std::ptr::null_mut())
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn baml_native_rt_http_trace_event(
        trace: *mut HttpHandle,
        event: *const c_void,
    ) {
        let trace = unsafe { &*trace };
        let event = unsafe { &*event.cast::<HttpEvent<'_>>() };
        let _ = catch_unwind(AssertUnwindSafe(|| {
            trace.sink.http_event(trace.span, event);
        }));
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn baml_native_rt_http_trace_drop(trace: *mut HttpHandle) {
        let trace = unsafe { Box::from_raw(trace) };
        let _ = catch_unwind(AssertUnwindSafe(|| {
            trace.sink.http_event(trace.span, &HttpEvent::Drop);
        }));
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_wants_inputs(
    worker: *mut OSWorker,
    frame: u64,
) -> u8 {
    if frame == 0 {
        return 0;
    }
    let worker = unsafe { &*worker };
    worker
        .runtime()
        .observe_telemetry(|sink| u8::from(sink.wants_inputs(task(worker), frame)))
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_rt_telemetry_inputs(
    worker: *mut OSWorker,
    frame: u64,
    args: *const Value,
    argc: usize,
    type_argc: usize,
) {
    let worker = unsafe { &*worker };
    let (args, type_args) =
        unsafe { std::slice::from_raw_parts(args, argc + type_argc) }.split_at(argc);
    worker
        .runtime()
        .observe_telemetry(|sink| unsafe { sink.inputs(task(worker), frame, args, type_args) });
}
