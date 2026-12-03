//! Direct-poll [`AsyncOperation`] state machine and C-ABI poll/drop entrypoints.
//!
//! Protocol (zero Rust frames across parks!):
//! 1. Compiled BAML calls `baml_io_<op>_start(worker, ...) -> *mut c_void`.
//!    Inputs are copied/cloned into owned Rust values synchronously; zero GC
//!    pointers ever reside inside the boxed `Future`.
//! 2. Compiled BAML enters a compiled poll loop on `task.stack`:
//!    - Calls `baml_rt_async_poll(worker, op_ptr, &out_slot) -> status`:
//!      - Clears `task.io_notified = false` BEFORE polling (prevents lost wakeups).
//!      - Enters Tokio reactor TLS context (`reactor_handle().enter()`).
//!      - Marks `OSWorker` as `IN_NATIVE` across `future.as_mut().poll(&mut cx)`
//!        so Stop-The-World GC never blocks waiting on syscalls/TLS/crypto.
//!      - `ASYNC_POLL_DONE (0)`: drops `op_ptr`, converts payload to BAML `Value`
//!        (zero-copy `ExternalStringObject`/`BytesObject`), stores `*out_slot`.
//!      - `ASYNC_POLL_WAIT (1)`: returns cleanly with zero Rust frames so compiled
//!        code invokes naked `baml_rt_io_wait(op_ptr, shielded_flag)`.
//!      - `ASYNC_POLL_THREW (2)`: drops `op_ptr`, sets BAML exception on `worker`.
//!    - If `baml_rt_io_wait` raises `baml.panics.Cancelled`, compiled code calls
//!      `baml_rt_async_drop(op_ptr)` before unwinding so in-flight sockets/futures
//!      are dropped promptly with zero leaks.

use std::{
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr,
    sync::{Arc, atomic::Ordering},
    task::{Context, Poll},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{ClassObject, InstanceObject, OSWorkerHeader},
    value::{Value, atomic_store_value_pub},
};
use bex2_scheduler::{BexTask, Scheduler};

use crate::{
    http::HttpResponseBody,
    reactor::{is_reactor_started, reactor_handle},
    value_conv::{
        alloc_external_utf8, alloc_owned_arc, alloc_owned_string, alloc_string_map,
        alloc_wrapper_instance,
    },
    waker::{BexTaskWaker, WakeHandle},
};

/// `baml_rt_async_poll` return code: operation completed and wrote `*out_value`.
pub const ASYNC_POLL_DONE: u64 = 0;
/// `baml_rt_async_poll` return code: operation returned `Poll::Pending`; caller must park via `baml_rt_io_wait`.
pub const ASYNC_POLL_WAIT: u64 = 1;
/// `baml_rt_async_poll` return code: operation failed and set `worker.header.has_exception = 1`.
pub const ASYNC_POLL_THREW: u64 = 2;

/// Static `.rodata` error [`ClassObject`] descriptors supplied at operation start.
#[derive(Debug, Clone, Copy, Default)]
pub struct ErrorClasses {
    pub io: *const ClassObject,
    pub timeout: *const ClassObject,
    pub invalid_arg: *const ClassObject,
    pub parse_error: *const ClassObject,
}

unsafe impl Send for ErrorClasses {}
unsafe impl Sync for ErrorClasses {}

/// Typed error produced by an [`AsyncOperation`] future (zero GC pointers).
#[derive(Debug, Clone)]
pub enum IoError {
    Io(String),
    Timeout {
        message: String,
        timeout_type: &'static str,
    },
    InvalidArgument(String),
    ParseError(String),
}

/// Owned, GC-free payload produced by a completed [`AsyncOperation`] future.
pub enum IoPayload {
    Null,
    Bool(bool),
    Int(i64),
    /// Owned UTF-8 string (uses non-moving `ExternalStringObject` when `>= 4 KiB`).
    String(String),
    /// Non-moving zero-copy UTF-8 `ExternalStringObject` backed directly by `Arc<[u8]>`.
    ExternalUtf8(Arc<[u8]>),
    /// Non-moving zero-copy `BytesObject` (`uint8array`) backed directly by `Arc<[u8]>`.
    Bytes(Arc<[u8]>),
    /// Optional zero-copy `BytesObject` (`null` on EOF).
    OptBytes(Option<Arc<[u8]>>),
    /// Wrapper `InstanceObject` storing an `OwnedObject` handle in slot 0.
    HandleInstance {
        class: *const ClassObject,
        owned_data: *mut c_void,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    },
    /// `baml.http.Response { status_code, headers, url, _body }`.
    HttpResponse {
        class: *const ClassObject,
        status_code: i64,
        headers: Vec<(String, String)>,
        url: String,
        body: Arc<HttpResponseBody>,
    },
    /// `baml.sys.ProcessOutput { stdout, stderr, exit_code, signal }`.
    ProcessOutput {
        class: *const ClassObject,
        stdout: Arc<[u8]>,
        stderr: Arc<[u8]>,
        exit_code: i64,
        signal: Option<i64>,
    },
}

unsafe impl Send for IoPayload {}

/// Output type of every boxed `bex2_io` future.
pub type IoOutcome = Result<IoPayload, IoError>;

/// Heap-boxed in-flight direct-poll I/O operation owned by the compiled BAML stack frame.
pub struct AsyncOperation {
    pub future: Pin<Box<dyn Future<Output = IoOutcome> + Send>>,
    pub wake_handle: Arc<WakeHandle>,
    pub error_classes: ErrorClasses,
}

/// Boxes an [`AsyncOperation`] attached to the caller's active [`BexTask`].
pub fn start_operation<F>(worker: &OSWorker, error_classes: ErrorClasses, future: F) -> *mut c_void
where
    F: Future<Output = IoOutcome> + Send + 'static,
{
    let wake_gate = Scheduler::from_worker(worker).map(Scheduler::wake_gate);
    let task = worker.header.current_task.cast::<BexTask>();
    let expected_gen = if !task.is_null() {
        unsafe { (*task).generation(Ordering::Acquire) }
    } else {
        0
    };
    let wake_handle = WakeHandle::new(wake_gate, task, expected_gen);
    let op = Box::new(AsyncOperation {
        future: Box::pin(future),
        wake_handle,
        error_classes,
    });
    Box::into_raw(op).cast::<c_void>()
}

/// Allocates the matching BAML error instance (or string fallback) and sets it as
/// the pending exception on `worker`.
pub fn throw_io_error(worker: &mut OSWorker, classes: ErrorClasses, err: IoError) {
    match err {
        IoError::Io(msg) => throw_single_message_class(worker, classes.io, &msg),
        IoError::InvalidArgument(msg) => {
            throw_single_message_class(worker, classes.invalid_arg, &msg);
        }
        IoError::ParseError(msg) => {
            throw_single_message_class(worker, classes.parse_error, &msg);
        }
        IoError::Timeout {
            message,
            timeout_type,
        } => {
            if classes.timeout.is_null() {
                worker.throw_message(&message);
                return;
            }
            let mark = worker.root_mark();
            let inst_val = unsafe { worker.alloc_instance(classes.timeout) };
            let r_inst = worker.push_root(inst_val);
            let msg_val = worker.alloc_string(&message);
            let r_msg = worker.push_root(msg_val);
            let kind_val = worker.alloc_string(timeout_type);
            let cur_inst = worker.get_root(r_inst);
            let cur_msg = worker.get_root(r_msg);
            worker.pop_roots_to(mark);

            let inst = cur_inst.as_ptr_unchecked().cast::<InstanceObject>();
            let slots = unsafe { InstanceObject::slots_ptr(inst) };
            unsafe {
                let n = (*(*inst).class).slot_count();
                if n >= 1 {
                    atomic_store_value_pub(slots.add(0), cur_msg);
                }
                if n >= 2 {
                    atomic_store_value_pub(slots.add(1), Value::NULL);
                }
                if n >= 3 {
                    atomic_store_value_pub(slots.add(2), kind_val);
                }
            }
            worker.set_exception(cur_inst);
        }
    }
}

fn throw_single_message_class(worker: &mut OSWorker, cls: *const ClassObject, msg: &str) {
    if cls.is_null() {
        worker.throw_message(msg);
        return;
    }
    let mark = worker.root_mark();
    let inst_val = unsafe { worker.alloc_instance(cls) };
    let r_inst = worker.push_root(inst_val);
    let msg_val = worker.alloc_string(msg);
    let cur_inst = worker.get_root(r_inst);
    worker.pop_roots_to(mark);

    let inst = cur_inst.as_ptr_unchecked().cast::<InstanceObject>();
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    unsafe {
        if (*(*inst).class).slot_count() >= 1 {
            atomic_store_value_pub(slots.add(0), msg_val);
        }
    }
    worker.set_exception(cur_inst);
}

/// Converts a completed [`IoPayload`] into a BAML [`Value`] on `worker`,
/// preserving GC root safety across every intermediate allocation.
pub fn convert_payload(worker: &mut OSWorker, payload: IoPayload) -> Value {
    match payload {
        IoPayload::Null => Value::NULL,
        IoPayload::Bool(b) => Value::bool(b),
        IoPayload::Int(n) => Value::int(n),
        IoPayload::String(s) => alloc_owned_string(worker, s),
        IoPayload::ExternalUtf8(bytes) => alloc_external_utf8(worker, bytes),
        IoPayload::Bytes(bytes) => worker.alloc_bytes_from_arc(bytes),
        IoPayload::OptBytes(None) => Value::NULL,
        IoPayload::OptBytes(Some(bytes)) => worker.alloc_bytes_from_arc(bytes),
        IoPayload::HandleInstance {
            class,
            owned_data,
            drop_fn,
        } => {
            let owned = worker.alloc_owned(owned_data, Some(drop_fn));
            unsafe { alloc_wrapper_instance(worker, class, owned) }
        }
        IoPayload::HttpResponse {
            class,
            status_code,
            headers,
            url,
            body,
        } => {
            let mark = worker.root_mark();
            let headers_val = alloc_string_map(worker, headers);
            let r_headers = worker.push_root(headers_val);
            let url_val = alloc_owned_string(worker, url);
            let r_url = worker.push_root(url_val);
            let body_owned = alloc_owned_arc(worker, body);
            let r_body = worker.push_root(body_owned);

            let inst_val = if class.is_null() {
                Value::NULL
            } else {
                unsafe { worker.alloc_instance(class) }
            };
            let cur_headers = worker.get_root(r_headers);
            let cur_url = worker.get_root(r_url);
            let cur_body = worker.get_root(r_body);
            worker.pop_roots_to(mark);

            if !class.is_null() && !inst_val.is_null() {
                let inst = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
                let slots = unsafe { InstanceObject::slots_ptr(inst) };
                unsafe {
                    let n = (*(*inst).class).slot_count();
                    if n >= 1 {
                        atomic_store_value_pub(slots.add(0), Value::int(status_code));
                    }
                    if n >= 2 {
                        atomic_store_value_pub(slots.add(1), cur_headers);
                    }
                    if n >= 3 {
                        atomic_store_value_pub(slots.add(2), cur_url);
                    }
                    if n >= 4 {
                        atomic_store_value_pub(slots.add(3), cur_body);
                    }
                }
            }
            inst_val
        }
        IoPayload::ProcessOutput {
            class,
            stdout,
            stderr,
            exit_code,
            signal,
        } => {
            let mark = worker.root_mark();
            let stdout_val = worker.alloc_bytes_from_arc(stdout);
            let r_stdout = worker.push_root(stdout_val);
            let stderr_val = worker.alloc_bytes_from_arc(stderr);
            let r_stderr = worker.push_root(stderr_val);
            let inst_val = if class.is_null() {
                Value::NULL
            } else {
                unsafe { worker.alloc_instance(class) }
            };
            let cur_stdout = worker.get_root(r_stdout);
            let cur_stderr = worker.get_root(r_stderr);
            worker.pop_roots_to(mark);

            if !class.is_null() && !inst_val.is_null() {
                let inst = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
                let slots = unsafe { InstanceObject::slots_ptr(inst) };
                unsafe {
                    let n = (*(*inst).class).slot_count();
                    if n >= 1 {
                        atomic_store_value_pub(slots.add(0), cur_stdout);
                    }
                    if n >= 2 {
                        atomic_store_value_pub(slots.add(1), cur_stderr);
                    }
                    if n >= 3 {
                        atomic_store_value_pub(slots.add(2), Value::int(exit_code));
                    }
                    if n >= 4 {
                        let sig_val = signal.map_or(Value::NULL, Value::int);
                        atomic_store_value_pub(slots.add(3), sig_val);
                    }
                }
            }
            inst_val
        }
    }
}

/// RAII guard keeping `OSWorker` in `SAFEPOINT_IN_NATIVE` during `Future::poll`
/// and unconditionally transitioning back via `exit_native()`.
struct NativePollGuard<'a> {
    worker: &'a mut OSWorker,
}

impl<'a> NativePollGuard<'a> {
    #[inline]
    fn enter(worker: &'a mut OSWorker) -> Self {
        worker.enter_native();
        Self { worker }
    }
}

impl Drop for NativePollGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.worker.exit_native();
    }
}

/// Polls an in-flight [`AsyncOperation`] once in the lazy Tokio reactor context.
///
/// Returns:
/// - [`ASYNC_POLL_DONE`] (`0`): freed `op_ptr`, wrote BAML [`Value`] into `*out_value`.
/// - [`ASYNC_POLL_WAIT`] (`1`): still pending; caller must invoke naked `baml_rt_io_wait`.
/// - [`ASYNC_POLL_THREW`] (`2`): freed `op_ptr`, set pending exception on `worker`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_async_poll(
    worker_header: *mut OSWorkerHeader,
    op_ptr: *mut c_void,
    out_value: *mut Value,
) -> u64 {
    if worker_header.is_null() || op_ptr.is_null() {
        if !out_value.is_null() {
            unsafe { *out_value = Value::NULL };
        }
        return ASYNC_POLL_DONE;
    }

    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };

    // Clear `task.io_notified` BEFORE polling so any concurrent wakeup during
    // `Future::poll` sets it back to `true` and prevents a lost wakeup in `baml_rt_io_wait`.
    let task = worker.header.current_task.cast::<BexTask>();
    if !task.is_null() {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
    }

    let op = unsafe { &mut *op_ptr.cast::<AsyncOperation>() };
    let waker = BexTaskWaker::from_handle(&op.wake_handle);
    let mut cx = Context::from_waker(&waker);

    let poll_result = {
        let _native_guard = NativePollGuard::enter(worker);
        let _tokio_guard = reactor_handle().enter();
        op.future.as_mut().poll(&mut cx)
    };

    match poll_result {
        Poll::Pending => ASYNC_POLL_WAIT,
        Poll::Ready(Ok(payload)) => {
            // Drop the completed operation and its future promptly before allocating on heap.
            let completed = unsafe { Box::from_raw(op_ptr.cast::<AsyncOperation>()) };
            drop(completed);
            let value = convert_payload(worker, payload);
            if !out_value.is_null() {
                unsafe { *out_value = value };
            }
            ASYNC_POLL_DONE
        }
        Poll::Ready(Err(err)) => {
            let completed = unsafe { Box::from_raw(op_ptr.cast::<AsyncOperation>()) };
            let error_classes = completed.error_classes;
            drop(completed);
            throw_io_error(worker, error_classes, err);
            if !out_value.is_null() {
                unsafe { *out_value = Value::NULL };
            }
            ASYNC_POLL_THREW
        }
    }
}

/// Drops an in-flight [`AsyncOperation`] when `baml_rt_io_wait` unwinds due to
/// cancellation (`baml.panics.Cancelled`), preventing socket/future/timer leaks.
///
/// Pure native drop: never allocates on the BAML GC heap and never modifies
/// `OSWorker` exception state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_async_drop(op_ptr: *mut c_void) {
    if op_ptr.is_null() {
        return;
    }
    let _tokio_guard = if is_reactor_started() {
        Some(reactor_handle().enter())
    } else {
        None
    };
    unsafe {
        drop(Box::from_raw(op_ptr.cast::<AsyncOperation>()));
    }
}

/// Helper returning a null `*mut c_void` after setting an immediate exception on `worker`.
#[inline]
pub fn fail_start(worker: &mut OSWorker, classes: ErrorClasses, err: IoError) -> *mut c_void {
    throw_io_error(worker, classes, err);
    ptr::null_mut()
}
