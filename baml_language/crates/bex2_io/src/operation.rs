//! Direct-poll [`AsyncOperation`] state machine unified onto the BEP-092 async ABI
//! (`baml_native_rt_async_start` / `baml_native_rt_async_poll` / `baml_native_rt_async_drop`).
//!
//! Protocol (zero Rust frames across parks!):
//! 1. Compiled BAML calls a BEP-092 `//rust:async` entrypoint (`__baml_rust_F_...` /
//!    `__baml_rust_M_...`), passing `(worker, argv)`.
//!    Inputs are copied/cloned into owned Rust values synchronously; zero GC
//!    pointers ever reside inside the boxed `Future`.
//!    The entrypoint hands a boxed [`AsyncOperation`] to `baml_native_rt_async_start`
//!    with [`poll_io_op`] and [`drop_io_op`].
//! 2. Compiled BAML enters the single BEP-092 compiled poll loop on `task.stack`:
//!    - Calls `baml_native_rt_async_poll(worker, op_ptr, &out_slot) -> status`:
//!      - `baml_native_rt_async_poll` clears `task.io_notified = false` BEFORE polling,
//!        constructs a `Waker`, and invokes [`poll_io_op`].
//!      - [`poll_io_op`] enters Tokio reactor TLS context (`reactor_handle().enter()`)
//!        and marks `OSWorker` as `IN_NATIVE` across `future.as_mut().poll(cx)` so
//!        Stop-The-World GC never blocks waiting on syscalls/TLS/crypto.
//!      - `ASYNC_POLL_DONE (0)`: drops the completed future inside the Tokio guard,
//!        converts payload to BAML `Value`, stores `*out_slot`; `baml_native_rt_async_poll`
//!        then drops the `NativeAsyncOp` via [`drop_io_op`].
//!      - `ASYNC_POLL_WAIT (1)`: returns cleanly with zero Rust frames so compiled
//!        code invokes naked `baml_rt_io_wait(op_ptr, shielded_flag)`.
//!      - `ASYNC_POLL_THREW (2)`: drops the future, sets BAML exception on `worker`;
//!        `baml_native_rt_async_poll` then drops the `NativeAsyncOp` via [`drop_io_op`].
//!    - If `baml_rt_io_wait` raises `baml.panics.Cancelled`, compiled code calls
//!      `baml_native_rt_async_drop(op_ptr)` before unwinding so in-flight sockets/futures
//!      are dropped promptly via [`drop_io_op`] with zero leaks.

use std::{
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr,
    sync::{Arc, atomic::Ordering},
    task::{Context, Poll},
};

use baml_heap2_types::{ArrayObject, ArrayStorageObject, ClassObject, ThinPtr, Value};
use bex2_heap::OSWorker;
use bex2_scheduler::{BexTask, Scheduler};

use crate::{
    http::HttpResponseBody,
    reactor::{is_reactor_started, reactor_handle},
    value_conv::{
        alloc_external_utf8, alloc_handle_instance, alloc_instance_fields, alloc_owned_string,
        alloc_string_map,
    },
    waker::{BexTaskWaker, WakeHandle},
};

/// `baml_native_rt_async_poll` return code: operation completed and wrote `*out_value`.
pub const ASYNC_POLL_DONE: u64 = 0;
/// `baml_native_rt_async_poll` return code: operation returned `Poll::Pending`; caller must park via `baml_rt_io_wait`.
pub const ASYNC_POLL_WAIT: u64 = 1;
/// `baml_native_rt_async_poll` return code: operation failed and set `worker.header.has_exception = 1`.
pub const ASYNC_POLL_THREW: u64 = 2;

type NativeAsyncPollFn = unsafe extern "C" fn(
    fut_ptr: *mut c_void,
    waker_cx: *mut c_void,
    worker: *mut OSWorker,
    out_val: *mut Value,
) -> u64;

type NativeAsyncDropFn = unsafe extern "C" fn(fut_ptr: *mut c_void);

#[allow(improper_ctypes)]
unsafe extern "C" {
    fn baml_native_rt_async_start(
        worker: *mut OSWorker,
        fut_ptr: *mut c_void,
        poll_fn: NativeAsyncPollFn,
        drop_fn: NativeAsyncDropFn,
    ) -> *mut c_void;
}

/// Static error [`ClassObject`] thin pointers supplied at operation start.
#[derive(Debug, Clone, Copy, Default)]
pub struct ErrorClasses {
    pub io: Option<ThinPtr<ClassObject>>,
    pub timeout: Option<ThinPtr<ClassObject>>,
    pub invalid_arg: Option<ThinPtr<ClassObject>>,
    pub parse_error: Option<ThinPtr<ClassObject>>,
}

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
    /// Owned UTF-8 string.
    String(String),
    /// Owned UTF-8 bytes materialized as a BAML string.
    ExternalUtf8(Arc<[u8]>),
    /// Owned byte buffer materialized as a `BytesObject` (`uint8array`).
    Bytes(Arc<[u8]>),
    /// Optional `BytesObject` (`null` on EOF).
    OptBytes(Option<Arc<[u8]>>),
    /// `RustInstanceObject` native handle (`File`, `TcpStream`, `TcpListener`).
    HandleInstance {
        class: Option<ThinPtr<ClassObject>>,
        owned_data: *mut c_void,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    },
    /// `baml.http.Response { status_code, headers, url, _body }`.
    HttpResponse {
        class: Option<ThinPtr<ClassObject>>,
        body_class: Option<ThinPtr<ClassObject>>,
        status_code: i64,
        headers: Vec<(String, String)>,
        url: String,
        body: Arc<HttpResponseBody>,
    },
    /// `baml.sys.ProcessOutput { stdout, stderr, exit_code, signal }`.
    ProcessOutput {
        class: Option<ThinPtr<ClassObject>>,
        stdout: Arc<[u8]>,
        stderr: Arc<[u8]>,
        exit_code: i64,
        signal: Option<i64>,
    },
    /// Optional UTF-8 string (`null` if `None`).
    OptString(Option<String>),
    /// `baml.fs.DirEntry[]` (`{ name, is_dir, is_file, is_symlink }`).
    DirEntries {
        entry_class: Option<ThinPtr<ClassObject>>,
        entries: Vec<(String, bool, bool, bool)>,
    },
    /// `baml.fs.Metadata { is_file, is_dir, is_executable, modified_ms }`.
    FsMetadata {
        class: Option<ThinPtr<ClassObject>>,
        is_file: bool,
        is_dir: bool,
        is_executable: bool,
        modified_ms: Option<i64>,
    },
    /// `baml.net.Datagram { data, addr }`.
    Datagram {
        class: Option<ThinPtr<ClassObject>>,
        data: Arc<[u8]>,
        addr: String,
    },
    /// `baml.sys.HostInfo { platform, architecture, cpu_count, stderr_is_terminal }`.
    HostInfo {
        class: Option<ThinPtr<ClassObject>>,
        platform: String,
        architecture: String,
        cpu_count: i64,
        stderr_is_terminal: bool,
    },
}

unsafe impl Send for IoPayload {}

/// Output type of every boxed `bex2_io` future.
pub type IoOutcome = Result<IoPayload, IoError>;

/// Heap-boxed in-flight direct-poll I/O operation owned by the compiled BAML stack frame.
pub struct AsyncOperation {
    pub future: Option<Pin<Box<dyn Future<Output = IoOutcome> + Send>>>,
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
        future: Some(Box::pin(future)),
        wake_handle,
        error_classes,
    });
    Box::into_raw(op).cast::<c_void>()
}

/// Wraps a raw boxed [`AsyncOperation`] pointer in a BEP-092 `NativeAsyncOp` via
/// `baml_native_rt_async_start`, driven by `baml_native_rt_async_poll` / `baml_native_rt_async_drop`.
///
/// If `op_ptr` is null (e.g. `fail_start` already set an exception on `worker`),
/// returns null immediately so Cranelift's immediate exception check unwinds.
pub unsafe fn wrap_operation_for_native_async(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
) -> *mut c_void {
    if worker.is_null() || op_ptr.is_null() {
        return ptr::null_mut();
    }
    unsafe { baml_native_rt_async_start(worker, op_ptr, poll_io_op, drop_io_op) }
}

/// Boxes an [`AsyncOperation`] future and hands it to `baml_native_rt_async_start`
/// under the unified BEP-092 async ABI.
pub unsafe fn start_native_async_operation<F>(
    worker: *mut OSWorker,
    error_classes: ErrorClasses,
    future: F,
) -> *mut c_void
where
    F: Future<Output = IoOutcome> + Send + 'static,
{
    if worker.is_null() {
        return ptr::null_mut();
    }
    let op_ptr = start_operation(unsafe { &*worker }, error_classes, future);
    unsafe { wrap_operation_for_native_async(worker, op_ptr) }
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
            let Some(timeout_cls) = classes.timeout else {
                worker.throw_message(&message);
                return;
            };
            let mark = worker.root_mark();
            let msg_val = worker.alloc_string(&message);
            let r_msg = worker.push_root(msg_val);
            let kind_val = worker.alloc_string(timeout_type);
            let cur_msg = worker.get_root(r_msg);
            let err_val =
                alloc_instance_fields(worker, timeout_cls, &[cur_msg, Value::NULL, kind_val]);
            worker.pop_roots_to(mark);
            worker.set_exception(err_val);
        }
    }
}

fn throw_single_message_class(worker: &mut OSWorker, cls: Option<ThinPtr<ClassObject>>, msg: &str) {
    let Some(cls) = cls else {
        worker.throw_message(msg);
        return;
    };
    let msg_val = worker.alloc_string(msg);
    let err_val = alloc_instance_fields(worker, cls, &[msg_val]);
    worker.set_exception(err_val);
}

/// Converts a completed [`IoPayload`] into a BAML [`Value`] on `worker`,
/// preserving GC root safety across every intermediate allocation.
pub fn convert_payload(worker: &mut OSWorker, payload: IoPayload) -> Value {
    match payload {
        IoPayload::Null => Value::NULL,
        IoPayload::Bool(b) => Value::bool(b),
        IoPayload::Int(n) => Value::int(n),
        IoPayload::String(s) => alloc_owned_string(worker, &s),
        IoPayload::ExternalUtf8(bytes) => alloc_external_utf8(worker, &bytes),
        IoPayload::Bytes(bytes) => worker.alloc_bytes(&bytes),
        IoPayload::OptBytes(None) => Value::NULL,
        IoPayload::OptBytes(Some(bytes)) => worker.alloc_bytes(&bytes),
        IoPayload::HandleInstance {
            class,
            owned_data,
            drop_fn,
        } => unsafe { alloc_handle_instance(worker, class, owned_data, drop_fn) },
        IoPayload::HttpResponse {
            class,
            body_class,
            status_code,
            headers,
            url,
            body,
        } => {
            let Some(cls) = class else {
                return Value::NULL;
            };
            let mark = worker.root_mark();
            let headers_val = alloc_string_map(worker, headers);
            let r_headers = worker.push_root(headers_val);
            let url_val = alloc_owned_string(worker, &url);
            let r_url = worker.push_root(url_val);
            let body_val = worker.alloc_rust_handle(body_class, body);
            let r_body = worker.push_root(body_val);

            let cur_headers = worker.get_root(r_headers);
            let cur_url = worker.get_root(r_url);
            let cur_body = worker.get_root(r_body);
            let inst_val = alloc_instance_fields(
                worker,
                cls,
                &[Value::int(status_code), cur_headers, cur_url, cur_body],
            );
            worker.pop_roots_to(mark);
            inst_val
        }
        IoPayload::ProcessOutput {
            class,
            stdout,
            stderr,
            exit_code,
            signal,
        } => {
            let Some(cls) = class else {
                return Value::NULL;
            };
            let mark = worker.root_mark();
            let stdout_val = worker.alloc_bytes(&stdout);
            let r_stdout = worker.push_root(stdout_val);
            let stderr_val = worker.alloc_bytes(&stderr);
            let cur_stdout = worker.get_root(r_stdout);
            let sig_val = signal.map_or(Value::NULL, Value::int);
            let inst_val = alloc_instance_fields(
                worker,
                cls,
                &[cur_stdout, stderr_val, Value::int(exit_code), sig_val],
            );
            worker.pop_roots_to(mark);
            inst_val
        }
        IoPayload::OptString(None) => Value::NULL,
        IoPayload::OptString(Some(s)) => alloc_owned_string(worker, &s),
        IoPayload::DirEntries {
            entry_class,
            entries,
        } => {
            let Some(cls) = entry_class else {
                return worker.alloc_array(0, None);
            };
            let mark = worker.root_mark();
            let mut item_roots = Vec::with_capacity(entries.len());
            for (name, is_dir, is_file, is_symlink) in entries {
                let name_val = alloc_owned_string(worker, &name);
                let inst_val = alloc_instance_fields(
                    worker,
                    cls,
                    &[
                        name_val,
                        Value::bool(is_dir),
                        Value::bool(is_file),
                        Value::bool(is_symlink),
                    ],
                );
                item_roots.push(worker.push_root(inst_val));
            }
            let len = item_roots.len();
            let arr_val = worker.alloc_array(len, None);
            if len > 0 {
                let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
                if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
                    let dst = unsafe {
                        ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>())
                    };
                    for (i, &r_idx) in item_roots.iter().enumerate() {
                        let v = worker.get_root(r_idx);
                        unsafe { (*dst.add(i)).store_pub(v) };
                    }
                    unsafe { (*arr_obj).len = len as u64 };
                }
            }
            worker.pop_roots_to(mark);
            arr_val
        }
        IoPayload::FsMetadata {
            class,
            is_file,
            is_dir,
            is_executable,
            modified_ms,
        } => {
            let Some(cls) = class else {
                return Value::NULL;
            };
            let mod_val = modified_ms.map_or(Value::NULL, Value::int);
            alloc_instance_fields(
                worker,
                cls,
                &[
                    Value::bool(is_file),
                    Value::bool(is_dir),
                    Value::bool(is_executable),
                    mod_val,
                ],
            )
        }
        IoPayload::Datagram { class, data, addr } => {
            let Some(cls) = class else {
                return Value::NULL;
            };
            let mark = worker.root_mark();
            let data_val = worker.alloc_bytes(&data);
            let r_data = worker.push_root(data_val);
            let addr_val = alloc_owned_string(worker, &addr);
            let cur_data = worker.get_root(r_data);
            let inst_val = alloc_instance_fields(worker, cls, &[cur_data, addr_val]);
            worker.pop_roots_to(mark);
            inst_val
        }
        IoPayload::HostInfo {
            class,
            platform,
            architecture,
            cpu_count,
            stderr_is_terminal,
        } => {
            let Some(cls) = class else {
                return Value::NULL;
            };
            let mark = worker.root_mark();
            let plat_val = alloc_owned_string(worker, &platform);
            let r_plat = worker.push_root(plat_val);
            let arch_val = alloc_owned_string(worker, &architecture);
            let cur_plat = worker.get_root(r_plat);
            let inst_val = alloc_instance_fields(
                worker,
                cls,
                &[
                    cur_plat,
                    arch_val,
                    Value::int(cpu_count),
                    Value::bool(stderr_is_terminal),
                ],
            );
            worker.pop_roots_to(mark);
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

impl AsyncOperation {
    /// Polls this operation once using the caller-provided [`Context`] in the lazy
    /// Tokio reactor context.
    ///
    /// Does NOT free `self`: on completion (`ASYNC_POLL_DONE` / `ASYNC_POLL_THREW`),
    /// drops the inner future promptly inside the Tokio guard before allocating on
    /// the BAML heap. The caller (`baml_native_rt_async_poll` via [`drop_io_op`] or
    /// [`poll_operation_for_test`]) frees the boxed [`AsyncOperation`].
    pub unsafe fn poll_with_context(
        &mut self,
        worker: &mut OSWorker,
        cx: &mut Context<'_>,
        out_value: *mut Value,
    ) -> u64 {
        let Some(fut) = self.future.as_mut() else {
            if !out_value.is_null() {
                unsafe { *out_value = Value::NULL };
            }
            return ASYNC_POLL_DONE;
        };

        let poll_result = {
            let _native_guard = NativePollGuard::enter(worker);
            let _tokio_guard = reactor_handle().enter();
            fut.as_mut().poll(cx)
        };

        match poll_result {
            Poll::Pending => ASYNC_POLL_WAIT,
            Poll::Ready(Ok(payload)) => {
                // Drop the completed future inside the Tokio reactor context before allocating.
                {
                    let _tokio_guard = reactor_handle().enter();
                    self.future = None;
                }
                let value = convert_payload(worker, payload);
                if !out_value.is_null() {
                    unsafe { *out_value = value };
                }
                ASYNC_POLL_DONE
            }
            Poll::Ready(Err(err)) => {
                {
                    let _tokio_guard = reactor_handle().enter();
                    self.future = None;
                }
                throw_io_error(worker, self.error_classes, err);
                if !out_value.is_null() {
                    unsafe { *out_value = Value::NULL };
                }
                ASYNC_POLL_THREW
            }
        }
    }
}

/// BEP-092 `NativeAsyncPollFn` callback passed to `baml_native_rt_async_start`.
pub unsafe extern "C" fn poll_io_op(
    op_ptr: *mut c_void,
    waker_cx: *mut c_void,
    worker_ptr: *mut OSWorker,
    out_value: *mut Value,
) -> u64 {
    if op_ptr.is_null() || worker_ptr.is_null() {
        if !out_value.is_null() {
            unsafe { *out_value = Value::NULL };
        }
        return ASYNC_POLL_DONE;
    }
    let op = unsafe { &mut *op_ptr.cast::<AsyncOperation>() };
    let worker = unsafe { &mut *worker_ptr };
    let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
    unsafe { op.poll_with_context(worker, cx, out_value) }
}

/// BEP-092 `NativeAsyncDropFn` callback passed to `baml_native_rt_async_start`.
///
/// Pure native drop: never allocates on the BAML GC heap and never modifies
/// `OSWorker` exception state.
pub unsafe extern "C" fn drop_io_op(op_ptr: *mut c_void) {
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

/// Internal Rust test helper driving a raw [`AsyncOperation`] directly without
/// linking `bex2_runtime`. Frees `op_ptr` on completion (`DONE` or `THREW`).
pub unsafe fn poll_operation_for_test(
    worker: &mut OSWorker,
    op_ptr: *mut c_void,
    out_value: *mut Value,
) -> u64 {
    if op_ptr.is_null() {
        if !out_value.is_null() {
            unsafe { *out_value = Value::NULL };
        }
        return ASYNC_POLL_DONE;
    }

    let task = worker.header.current_task.cast::<BexTask>();
    if !task.is_null() {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
    }

    let op = unsafe { &mut *op_ptr.cast::<AsyncOperation>() };
    let waker = BexTaskWaker::from_handle(&op.wake_handle);
    let mut cx = Context::from_waker(&waker);
    let status = unsafe { op.poll_with_context(worker, &mut cx, out_value) };
    if status != ASYNC_POLL_WAIT {
        unsafe { drop_io_op(op_ptr) };
    }
    status
}

/// Internal Rust test helper dropping a pending raw [`AsyncOperation`] on cancellation.
pub unsafe fn drop_operation_for_test(op_ptr: *mut c_void) {
    unsafe { drop_io_op(op_ptr) };
}

/// Helper returning a null `*mut c_void` after setting an immediate exception on `worker`.
#[inline]
pub fn fail_start(worker: &mut OSWorker, classes: ErrorClasses, err: IoError) -> *mut c_void {
    throw_io_error(worker, classes, err);
    ptr::null_mut()
}
