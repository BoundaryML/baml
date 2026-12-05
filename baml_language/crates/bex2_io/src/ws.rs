//! Async WebSocket client builtins (`baml.ws._connect`, `baml.ws.WebSocket.{send, next, close}`)
//! exported via the BEP-092 `//rust:async` C ABI and driven directly on `bex2_io`'s lazy
//! single-threaded Tokio reactor (`reactor_handle()`).

use std::{
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use baml_heap2_types::{ClassObject, ThinPtr, Value, tag};
use bex2_heap::OSWorker;
use bex2_scheduler::{extract_delay_nanos, extract_rust_handle_arc};
use futures::{SinkExt as _, StreamExt as _};
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::{
    Error as WsError, Message as WsMessage,
    client::IntoClientRequest as _,
    http::{HeaderName, HeaderValue},
    protocol::{CloseFrame, frame::coding::CloseCode},
};

use crate::{
    reactor::{is_reactor_started, reactor_handle},
    value_conv::{
        alloc_instance_fields, alloc_owned_string, extract_bytes_arc, extract_string,
        extract_string_map,
    },
};

const NATIVE_ASYNC_DONE: u64 = 0;
const NATIVE_ASYNC_WAIT: u64 = 1;
const NATIVE_ASYNC_THREW: u64 = 2;

type NativeAsyncPollFn = unsafe extern "C" fn(
    fut_ptr: *mut c_void,
    waker_cx: *mut c_void,
    worker: *mut OSWorker,
    out_val: *mut Value,
) -> u64;

type NativeAsyncDropFn = unsafe extern "C" fn(fut_ptr: *mut c_void);

#[allow(improper_ctypes)]
unsafe extern "C" {
    fn baml_native_rt_lookup_class(
        pkg_ptr: *const u8,
        pkg_len: usize,
        name_ptr: *const u8,
        name_len: usize,
    ) -> Option<ThinPtr<ClassObject>>;

    fn baml_native_rt_async_start(
        worker: *mut OSWorker,
        fut_ptr: *mut c_void,
        poll_fn: NativeAsyncPollFn,
        drop_fn: NativeAsyncDropFn,
    ) -> *mut c_void;
}

fn lookup_baml_class(dotted_name: &str) -> Option<ThinPtr<ClassObject>> {
    const PKG: &str = "baml";
    unsafe {
        baml_native_rt_lookup_class(
            PKG.as_ptr(),
            PKG.len(),
            dotted_name.as_ptr(),
            dotted_name.len(),
        )
    }
}

fn ensure_rustls_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[inline]
unsafe fn arg(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

#[inline]
unsafe fn write_out(out: *mut Value, val: Value) {
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// WebSocket Handle (type-erased sink/source halves + published CloseEvent)
// ============================================================================

type WsSink = Box<dyn futures::Sink<WsMessage, Error = WsError> + Send + Unpin>;
type WsSource = Box<dyn futures::Stream<Item = Result<WsMessage, WsError>> + Send + Unpin>;

#[derive(Clone)]
struct CloseEventData {
    code: i64,
    reason: String,
}

fn close_event(code: u16, reason: String) -> CloseEventData {
    CloseEventData {
        code: i64::from(code),
        reason,
    }
}

/// Native handle stored directly in `baml.ws.WebSocket` (`RustInstanceObject`).
pub struct WebSocketHandle {
    sink: TokioMutex<Option<WsSink>>,
    source: TokioMutex<Option<WsSource>>,
    close: OnceLock<CloseEventData>,
}

impl WebSocketHandle {
    fn new(sink: WsSink, source: WsSource) -> Arc<Self> {
        Arc::new(Self {
            sink: TokioMutex::new(Some(sink)),
            source: TokioMutex::new(Some(source)),
            close: OnceLock::new(),
        })
    }

    async fn finish(
        &self,
        source: &mut Option<WsSource>,
        close: CloseEventData,
    ) -> &CloseEventData {
        if let Some(mut sink) = self.sink.lock().await.take() {
            // Best effort — the peer may already be gone.
            let _ = sink.close().await;
        }
        *source = None;
        self.close.get_or_init(|| close)
    }
}

fn extract_ws_handle(val: Value) -> Option<Arc<WebSocketHandle>> {
    extract_rust_handle_arc::<WebSocketHandle>(val)
}

// ============================================================================
// Direct-Poll Async Bridge (`baml_native_rt_async_start` + Tokio Reactor)
// ============================================================================

enum WsPayload {
    Null,
    WebSocket(Arc<WebSocketHandle>),
    Text(String),
    Binary(Arc<[u8]>),
    CloseEvent(CloseEventData),
}

enum WsOpError {
    Io(String),
    InvalidArgument(String),
    Timeout {
        message: String,
        duration: Option<Duration>,
        timeout_type: &'static str,
    },
}

type WsOutcome = Result<WsPayload, WsOpError>;

enum WsState {
    Immediate(Option<WsOutcome>),
    Future(Pin<Box<dyn Future<Output = WsOutcome> + Send>>),
    Done,
}

struct WsAsyncState {
    inner: WsState,
}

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

fn throw_single_message_error(worker: &mut OSWorker, dotted_name: &str, message: &str) {
    let Some(cls) = lookup_baml_class(dotted_name) else {
        worker.throw_message(message);
        return;
    };
    let msg_val = worker.alloc_string(message);
    let err_val = alloc_instance_fields(worker, cls, &[msg_val]);
    worker.set_exception(err_val);
}

fn throw_timeout_error(
    worker: &mut OSWorker,
    message: &str,
    duration: Option<Duration>,
    timeout_type: &str,
) {
    let Some(cls) = lookup_baml_class("errors.Timeout") else {
        worker.throw_message(message);
        return;
    };
    let mark = worker.root_mark();
    let dur_val = if let Some(dur) = duration {
        if let Some(dur_cls) = lookup_baml_class("time.Duration") {
            let ns_val = worker.alloc_bigint_i128(dur.as_nanos() as i128);
            alloc_instance_fields(worker, dur_cls, &[ns_val])
        } else {
            Value::NULL
        }
    } else {
        Value::NULL
    };
    let r_dur = worker.push_root(dur_val);
    let msg_val = worker.alloc_string(message);
    let r_msg = worker.push_root(msg_val);
    let kind_val = worker.alloc_string(timeout_type);
    let r_kind = worker.push_root(kind_val);

    let cur_msg = worker.get_root(r_msg);
    let cur_dur = worker.get_root(r_dur);
    let cur_kind = worker.get_root(r_kind);
    let err_val = alloc_instance_fields(worker, cls, &[cur_msg, cur_dur, cur_kind]);
    worker.pop_roots_to(mark);
    worker.set_exception(err_val);
}

fn throw_ws_error(worker: &mut OSWorker, err: WsOpError) {
    match err {
        WsOpError::Io(msg) => throw_single_message_error(worker, "errors.Io", &msg),
        WsOpError::InvalidArgument(msg) => {
            throw_single_message_error(worker, "errors.InvalidArgument", &msg);
        }
        WsOpError::Timeout {
            message,
            duration,
            timeout_type,
        } => throw_timeout_error(worker, &message, duration, timeout_type),
    }
}

fn materialize_payload(worker: &mut OSWorker, payload: WsPayload) -> Value {
    match payload {
        WsPayload::Null => Value::NULL,
        WsPayload::WebSocket(handle) => {
            let cls = lookup_baml_class("ws.WebSocket");
            worker.alloc_rust_handle(cls, handle)
        }
        WsPayload::Text(text) => alloc_owned_string(worker, &text),
        WsPayload::Binary(bytes) => worker.alloc_bytes(&bytes),
        WsPayload::CloseEvent(ev) => {
            let Some(cls) = lookup_baml_class("ws.CloseEvent") else {
                return Value::NULL;
            };
            let reason_val = alloc_owned_string(worker, &ev.reason);
            alloc_instance_fields(worker, cls, &[Value::int(ev.code), reason_val])
        }
    }
}

unsafe extern "C" fn poll_ws_state(
    state_ptr: *mut c_void,
    waker_cx: *mut c_void,
    worker_ptr: *mut OSWorker,
    out_val: *mut Value,
) -> u64 {
    if state_ptr.is_null() || worker_ptr.is_null() {
        unsafe { write_out(out_val, Value::NULL) };
        return NATIVE_ASYNC_DONE;
    }

    let state = unsafe { &mut *state_ptr.cast::<WsAsyncState>() };
    let worker = unsafe { &mut *worker_ptr };

    let outcome = match &mut state.inner {
        WsState::Immediate(slot) => match slot.take() {
            Some(outcome) => {
                state.inner = WsState::Done;
                outcome
            }
            None => {
                unsafe { write_out(out_val, Value::NULL) };
                return NATIVE_ASYNC_DONE;
            }
        },
        WsState::Future(fut) => {
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            let poll_result = {
                let _native_guard = NativePollGuard::enter(worker);
                let _tokio_guard = reactor_handle().enter();
                fut.as_mut().poll(cx)
            };
            match poll_result {
                Poll::Pending => return NATIVE_ASYNC_WAIT,
                Poll::Ready(outcome) => {
                    let _tokio_guard = reactor_handle().enter();
                    state.inner = WsState::Done;
                    outcome
                }
            }
        }
        WsState::Done => {
            unsafe { write_out(out_val, Value::NULL) };
            return NATIVE_ASYNC_DONE;
        }
    };

    match outcome {
        Ok(payload) => {
            let val = materialize_payload(worker, payload);
            unsafe { write_out(out_val, val) };
            NATIVE_ASYNC_DONE
        }
        Err(err) => {
            throw_ws_error(worker, err);
            unsafe { write_out(out_val, Value::NULL) };
            NATIVE_ASYNC_THREW
        }
    }
}

unsafe extern "C" fn drop_ws_state(state_ptr: *mut c_void) {
    if state_ptr.is_null() {
        return;
    }
    let _tokio_guard = if is_reactor_started() {
        Some(reactor_handle().enter())
    } else {
        None
    };
    unsafe {
        drop(Box::from_raw(state_ptr.cast::<WsAsyncState>()));
    }
}

unsafe fn start_ws_future<F>(worker: *mut OSWorker, future: F) -> *mut c_void
where
    F: Future<Output = WsOutcome> + Send + 'static,
{
    if worker.is_null() {
        return ptr::null_mut();
    }
    let state = Box::new(WsAsyncState {
        inner: WsState::Future(Box::pin(future)),
    });
    unsafe {
        baml_native_rt_async_start(
            worker,
            Box::into_raw(state).cast::<c_void>(),
            poll_ws_state,
            drop_ws_state,
        )
    }
}

unsafe fn start_ws_immediate(worker: *mut OSWorker, outcome: WsOutcome) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let state = Box::new(WsAsyncState {
        inner: WsState::Immediate(Some(outcome)),
    });
    unsafe {
        baml_native_rt_async_start(
            worker,
            Box::into_raw(state).cast::<c_void>(),
            poll_ws_state,
            drop_ws_state,
        )
    }
}

// ============================================================================
// Exported BEP-092 C-ABI Entrypoints (`baml.ws.*`)
// ============================================================================

/// `baml.ws._connect(url: string, headers: map<string, string>, timeout_nanos: bigint) -> WebSocket`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_ws_9__uconnect")]
pub unsafe extern "C" fn baml_ws_connect(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(url) = extract_string(unsafe { arg(argv, 0) }) else {
        return unsafe {
            start_ws_immediate(
                worker,
                Err(WsOpError::Io(
                    "invalid WebSocket URL: expected string".to_string(),
                )),
            )
        };
    };
    let headers = extract_string_map(unsafe { arg(argv, 1) });
    let timeout_ns = extract_delay_nanos(unsafe { arg(argv, 2) });
    let timeout = (timeout_ns > 0).then(|| Duration::from_nanos(timeout_ns));

    unsafe {
        start_ws_future(worker, async move {
            ensure_rustls_crypto_provider();

            let mut request = url.as_str().into_client_request().map_err(|error| {
                WsOpError::Io(format!("invalid WebSocket URL '{url}': {error}"))
            })?;
            for (name, value) in &headers {
                let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                    WsOpError::Io(format!("invalid WebSocket header name '{name}': {error}"))
                })?;
                let value = HeaderValue::from_str(value).map_err(|error| {
                    WsOpError::Io(format!(
                        "invalid WebSocket header value for '{name}': {error}"
                    ))
                })?;
                request.headers_mut().insert(name, value);
            }

            let connect = tokio_tungstenite::connect_async(request);
            let connected = match timeout {
                Some(duration) => match tokio::time::timeout(duration, connect).await {
                    Ok(result) => result,
                    Err(_) => {
                        return Err(WsOpError::Timeout {
                            message: format!("Connecting WebSocket to '{url}' timed out"),
                            duration: Some(duration),
                            timeout_type: "timeout",
                        });
                    }
                },
                None => connect.await,
            };
            let (transport, _) = connected
                .map_err(|error| WsOpError::Io(format!("WebSocket connect failed: {error}")))?;
            let (sink, source) = transport.split();
            Ok(WsPayload::WebSocket(WebSocketHandle::new(
                Box::new(sink),
                Box::new(source),
            )))
        })
    }
}

/// `baml.ws.WebSocket.send(self, data: string | uint8array) -> void`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_ws_9_WebSocket_4_send")]
pub unsafe extern "C" fn baml_ws_send(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(handle) = extract_ws_handle(unsafe { arg(argv, 0) }) else {
        return unsafe {
            start_ws_immediate(
                worker,
                Err(WsOpError::Io(
                    "WebSocket send failed: invalid WebSocket handle".to_string(),
                )),
            )
        };
    };

    let data_val = unsafe { arg(argv, 1) };
    let frame = match data_val.type_id() {
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE => {
            let text = extract_string(data_val).unwrap_or_default();
            WsMessage::text(text)
        }
        tag::BYTES => {
            let bytes = extract_bytes_arc(data_val)
                .map(|arc| arc.to_vec())
                .unwrap_or_default();
            WsMessage::binary(bytes)
        }
        _ => {
            return unsafe {
                start_ws_immediate(
                    worker,
                    Err(WsOpError::Io(
                        "WebSocket send failed: data must be string or uint8array".to_string(),
                    )),
                )
            };
        }
    };

    unsafe {
        start_ws_future(worker, async move {
            let mut sink = handle.sink.lock().await;
            let sink = sink.as_mut().ok_or_else(|| {
                WsOpError::Io("WebSocket send failed: the connection is closed".to_string())
            })?;
            sink.send(frame)
                .await
                .map_err(|error| WsOpError::Io(format!("WebSocket send failed: {error}")))?;
            Ok(WsPayload::Null)
        })
    }
}

/// `baml.ws.WebSocket.next(self) -> string | uint8array | CloseEvent`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_ws_9_WebSocket_4_next")]
pub unsafe extern "C" fn baml_ws_next(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(handle) = extract_ws_handle(unsafe { arg(argv, 0) }) else {
        return unsafe {
            start_ws_immediate(
                worker,
                Err(WsOpError::Io(
                    "WebSocket receive failed: invalid WebSocket handle".to_string(),
                )),
            )
        };
    };

    unsafe {
        start_ws_future(worker, async move {
            if let Some(close) = handle.close.get() {
                return Ok(WsPayload::CloseEvent(close.clone()));
            }
            let mut source = handle.source.lock().await;
            loop {
                let Some(stream) = source.as_mut() else {
                    let close = handle.close.get().unwrap_or_else(|| {
                        unreachable!("WebSocket transport released without a close event")
                    });
                    break Ok(WsPayload::CloseEvent(close.clone()));
                };
                let frame = match stream.next().await {
                    Some(Ok(frame)) => frame,
                    // End of stream with no closing handshake -> synthetic 1006.
                    None => {
                        let close = handle
                            .finish(&mut source, close_event(1006, String::new()))
                            .await;
                        break Ok(WsPayload::CloseEvent(close.clone()));
                    }
                    // tokio-tungstenite fuses the stream on read error; finish eagerly
                    // so subsequent calls observe 1006, then report this error.
                    Some(Err(error)) => {
                        handle
                            .finish(&mut source, close_event(1006, String::new()))
                            .await;
                        return Err(WsOpError::Io(format!("WebSocket receive failed: {error}")));
                    }
                };
                match frame {
                    WsMessage::Text(text) => {
                        break Ok(WsPayload::Text(text.as_str().to_string()));
                    }
                    WsMessage::Binary(bytes) => {
                        break Ok(WsPayload::Binary(Arc::from(bytes.as_ref())));
                    }
                    WsMessage::Close(frame) => {
                        let close = frame.map_or_else(
                            || close_event(1005, String::new()),
                            |frame| {
                                close_event(
                                    u16::from(frame.code),
                                    frame.reason.as_str().to_string(),
                                )
                            },
                        );
                        let close = handle.finish(&mut source, close).await;
                        break Ok(WsPayload::CloseEvent(close.clone()));
                    }
                    // Tungstenite answers pings itself while reading; neither
                    // control frame is part of the BAML surface.
                    WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                }
            }
        })
    }
}

/// `baml.ws.WebSocket.close(self, code: int, reason: string) -> void`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_ws_9_WebSocket_5_close")]
pub unsafe extern "C" fn baml_ws_close(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(handle) = extract_ws_handle(unsafe { arg(argv, 0) }) else {
        return unsafe { start_ws_immediate(worker, Ok(WsPayload::Null)) };
    };
    let code = unsafe { arg(argv, 1) }.as_int().unwrap_or(0);
    let reason = extract_string(unsafe { arg(argv, 2) }).unwrap_or_default();

    // RFC 6455 §7.4: only codes an endpoint may send are valid.
    let close_code = match u16::try_from(code).map(CloseCode::from) {
        Ok(close_code) if close_code.is_allowed() => close_code,
        Ok(_) | Err(_) => {
            return unsafe {
                start_ws_immediate(
                    worker,
                    Err(WsOpError::InvalidArgument(format!(
                        "{code} is not a valid WebSocket close code"
                    ))),
                )
            };
        }
    };

    // RFC 6455 §5.5: close frame payload max 125 bytes (2 for status code, 123 for reason).
    if reason.len() > 123 {
        return unsafe {
            start_ws_immediate(
                worker,
                Err(WsOpError::InvalidArgument(format!(
                    "WebSocket close reason is {} bytes; a close frame carries at most 123",
                    reason.len()
                ))),
            )
        };
    }

    unsafe {
        start_ws_future(worker, async move {
            if let Some(sink) = handle.sink.lock().await.as_mut() {
                let _ = sink
                    .send(WsMessage::Close(Some(CloseFrame {
                        code: close_code,
                        reason: reason.into(),
                    })))
                    .await;
            }
            Ok(WsPayload::Null)
        })
    }
}
