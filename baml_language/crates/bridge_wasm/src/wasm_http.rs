use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use bex_events::run::{HeaderObservation, InMemoryRunStore};
use js_sys::{Function, Object, Promise, Reflect};
use sys_ops::io::{self, IoClassHttpResponse, IoNamespaceHttp};
use sys_types::{
    BexHeap, CallId, OpOutput, SysOpContext, SysOpOutput, VmBamlError, VmInternalError, VmPanic,
    VmRustFnError,
    resource::{HttpBodyResource, SseStreamResource},
};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::{
    registry::{WasmRegistry, WasmResponseBody, WasmSseStreamHandle},
    send_wrapper::SendFuture,
};

pub(crate) struct WasmHttp {
    fetch_fn: crate::send_wrapper::SendWrapper<Function>,
    registry: Arc<WasmRegistry>,
    run_store: Arc<InMemoryRunStore>,
    notification_callback: crate::send_wrapper::SendWrapper<Function>,
    next_fetch_id: AtomicU64,
}

impl WasmHttp {
    pub(crate) fn new(
        fetch_fn: Function,
        run_store: Arc<InMemoryRunStore>,
        notification_callback: crate::send_wrapper::SendWrapper<Function>,
    ) -> Self {
        Self {
            fetch_fn: crate::send_wrapper::SendWrapper::new(fetch_fn),
            registry: Arc::new(WasmRegistry::new()),
            run_store,
            notification_callback,
            next_fetch_id: AtomicU64::new(1),
        }
    }

    fn fetch_fn(&self) -> &Function {
        self.fetch_fn.inner()
    }

    fn do_send(
        &self,
        call_id: CallId,
        request: io::owned::http::Request,
    ) -> SysOpOutput<io::owned::http::Response> {
        let fetch_fn = self.fetch_fn().clone();
        let registry = Arc::clone(&self.registry);
        let run_store = self.run_store.clone();
        let notification_callback = self.notification_callback.clone();
        let fetch_id = self.next_fetch_id.fetch_add(1, Ordering::Relaxed);
        let host_call_id = crate::runs::wasm_host_call_id(call_id);
        if let Some(host_call_id) = &host_call_id
            && let Some(patch) = self.run_store.ingest_fetch_started(
                host_call_id,
                fetch_id,
                request.method.clone(),
                request.url.clone(),
                header_observations(&request.headers),
                Some(request.body.len()),
            )
        {
            crate::runs::send_run_patch(&self.notification_callback, &patch);
        }

        SysOpOutput::async_op(SendFuture(async move {
            let headers_json = serde_json::to_string(&request.headers).map_err(|e| {
                VmInternalError::BridgeFailure {
                    message: format!("failed to serialize request headers: {e}"),
                }
            })?;

            let promise = fetch_fn
                .call5(
                    &wasm_bindgen::JsValue::NULL,
                    #[allow(clippy::cast_precision_loss)]
                    &wasm_bindgen::JsValue::from_f64(call_id.0 as f64),
                    &request.method.into(),
                    &request.url.clone().into(),
                    &headers_json.into(),
                    &request.body.into(),
                )
                .map_err(|e| {
                    let msg = e.as_string().unwrap_or_else(|| format!("{e:?}"));
                    VmBamlError::Io {
                        message: format!("Failed to call fetch function: {msg}"),
                    }
                })?;

            let promise: Promise = promise.dyn_into().map_err(|_| VmBamlError::Io {
                message: "Fetch function did not return a Promise".into(),
            })?;

            let result = match JsFuture::from(promise).await {
                Ok(result) => result,
                Err(e) => {
                    let msg = e
                        .as_string()
                        .or_else(|| {
                            e.dyn_ref::<js_sys::Error>()
                                .map(|err| String::from(err.message()))
                        })
                        .unwrap_or_else(|| format!("{e:?}"));
                    if let Some(host_call_id) = &host_call_id
                        && let Some(patch) = run_store.ingest_fetch_updated(
                            host_call_id,
                            fetch_id,
                            None,
                            None,
                            Vec::new(),
                            None,
                            Some(msg.clone()),
                        )
                    {
                        crate::runs::send_run_patch(&notification_callback, &patch);
                    }
                    return Err(VmRustFnError::from(VmBamlError::Io {
                        message: format!("HTTP request failed: {msg}"),
                    }));
                }
            };

            let obj: Object = result.dyn_into().map_err(|_| VmBamlError::Io {
                message: "Fetch response is not an object".into(),
            })?;

            let status_f64 = Reflect::get(&obj, &"status".into())
                .map_err(|_| VmBamlError::Io {
                    message: "Response missing 'status' field".into(),
                })?
                .as_f64()
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response 'status' is not a number".into(),
                })?;
            let status =
                <i64 as num_traits::FromPrimitive>::from_f64(status_f64).ok_or_else(|| {
                    VmBamlError::Io {
                        message: format!(
                            "Response 'status' must be a finite integer, got {status_f64}"
                        ),
                    }
                })?;

            let headers_str = Reflect::get(&obj, &"headersJson".into())
                .map_err(|_| VmBamlError::Io {
                    message: "Response missing 'headersJson' field".into(),
                })?
                .as_string()
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response 'headersJson' is not a string".into(),
                })?;

            let final_url = Reflect::get(&obj, &"url".into())
                .map_err(|_| VmBamlError::Io {
                    message: "Response missing 'url' field".into(),
                })?
                .as_string()
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response 'url' is not a string".into(),
                })?;

            let body_promise = Reflect::get(&obj, &"bodyPromise".into())
                .map_err(|_| VmBamlError::Io {
                    message: "Response missing 'bodyPromise' field".into(),
                })?
                .dyn_into::<Promise>()
                .map_err(|_| VmBamlError::Io {
                    message: "Response 'bodyPromise' is not a Promise".into(),
                })?;

            let headers: indexmap::IndexMap<String, String> = serde_json::from_str(&headers_str)
                .map_err(|e| VmBamlError::ParseError {
                    message: format!("Failed to parse headersJson: {e}"),
                })?;
            if let Some(host_call_id) = &host_call_id
                && let Some(patch) = run_store.ingest_fetch_updated(
                    host_call_id,
                    fetch_id,
                    Some(status),
                    None,
                    header_observations(&headers),
                    None,
                    None,
                )
            {
                crate::runs::send_run_patch(&notification_callback, &patch);
            }

            let key = registry.store_body_promise(body_promise);
            Ok(io::owned::http::Response {
                status_code: status,
                headers,
                url: final_url,
                _body: Arc::new(WasmResponseBody { registry, key }),
            })
        }))
    }
}

fn not_writable() -> VmBamlError {
    VmBamlError::Io {
        message: "a fetched response's body is read, not written".into(),
    }
}

impl HttpBodyResource for WasmResponseBody {
    fn text(self: Arc<Self>) -> OpOutput<String> {
        OpOutput::async_op(SendFuture(async move {
            let promise = self
                .registry
                .take_body_promise(self.key)
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response body has already been consumed".into(),
                })?;
            let value = JsFuture::from(promise).await.map_err(|e| {
                let msg = e
                    .as_string()
                    .or_else(|| {
                        e.dyn_ref::<js_sys::Error>()
                            .map(|err| String::from(err.message()))
                    })
                    .unwrap_or_else(|| format!("{e:?}"));
                VmBamlError::Io {
                    message: format!("Failed to read response body: {msg}"),
                }
            })?;
            value
                .as_string()
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response body did not resolve to a string".into(),
                })
                .map_err(VmRustFnError::from)
        }))
    }

    fn bytes(self: Arc<Self>) -> OpOutput<Vec<u8>> {
        OpOutput::async_op(SendFuture(async move {
            let promise = self
                .registry
                .take_body_promise(self.key)
                .ok_or_else(|| VmBamlError::Io {
                    message: "Response body has already been consumed".into(),
                })?;
            let value = JsFuture::from(promise).await.map_err(|e| {
                let msg = e
                    .as_string()
                    .or_else(|| {
                        e.dyn_ref::<js_sys::Error>()
                            .map(|err| String::from(err.message()))
                    })
                    .unwrap_or_else(|| format!("{e:?}"));
                VmBamlError::Io {
                    message: format!("Failed to read response body: {msg}"),
                }
            })?;
            if let Some(arr) = value.dyn_ref::<js_sys::Uint8Array>() {
                Ok(arr.to_vec())
            } else if let Some(buf) = value.dyn_ref::<js_sys::ArrayBuffer>() {
                Ok(js_sys::Uint8Array::new(buf).to_vec())
            } else {
                Err(VmBamlError::Io {
                    message: "Response body did not resolve to a Uint8Array or ArrayBuffer".into(),
                })
            }
            .map_err(VmRustFnError::from)
        }))
    }

    fn write(self: Arc<Self>, _data: Vec<u8>) -> OpOutput<()> {
        OpOutput::err(not_writable())
    }

    fn end(self: Arc<Self>) -> OpOutput<()> {
        OpOutput::err(not_writable())
    }

    fn measure(&self, _: &mut sys_types::Meter) {
    }
}

impl IoClassHttpResponse for WasmHttp {
    fn new(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _body: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn new_streaming(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpTlsConfig for WasmHttp {
    fn _new(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _cert_pem: Vec<u8>,
        _key_pem: Vec<u8>,
        _allow_tls1_2: bool,
        _handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::TlsConfig> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpServer for WasmHttp {
    fn bind(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Server> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _serve(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _state: io::owned::http::ServerState,
        _handler: sys_types::Handle,
        _websocket: sys_types::Handle,
        _run_websocket: sys_types::Handle,
        _tls_keys: Option<io::owned::http::TlsKeys>,
        _allow_tls1_2: bool,
        _tls_handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _allow_http1: bool,
        _allow_http2: bool,
        _max_body_size: i64,
        _max_connections: i64,
        _header_read_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl SseStreamResource for WasmSseStreamHandle {
    fn next(self: Arc<Self>) -> OpOutput<Option<String>> {
        let handle = self;

        if handle.is_done() {
            return OpOutput::ok(None);
        }

        match drain_receiver(&handle) {
            DrainResult::Events(events) => {
                return match serialize_sse_events(events) {
                    Ok(json) => OpOutput::ok(Some(json)),
                    Err(e) => OpOutput::err(e),
                };
            }
            DrainResult::Error(e) => {
                return OpOutput::err(VmBamlError::Io {
                    message: format!("SSE stream error: {e}"),
                });
            }
            DrainResult::Done => {
                return OpOutput::ok(None);
            }
            DrainResult::Empty => {
            }
        }

        OpOutput::async_op(SendFuture(async move {
            use futures::stream::StreamExt;

            let event = futures::future::poll_fn(|cx| {
                let mut guard = handle.receiver_ref().borrow_mut();
                let Some(receiver) = guard.as_mut() else {
                    return std::task::Poll::Ready(None);
                };
                receiver.poll_next_unpin(cx)
            })
            .await;

            match event {
                Some(Ok(first)) => {
                    handle.received(&first);
                    let mut events = vec![first];
                    match drain_receiver(&handle) {
                        DrainResult::Events(more) => events.extend(more),
                        DrainResult::Error(e) => {
                            return Err(VmRustFnError::from(VmBamlError::Io {
                                message: format!("SSE stream error: {e}"),
                            }));
                        }
                        DrainResult::Done | DrainResult::Empty => {}
                    }
                    Ok(Some(serialize_sse_events(events)?))
                }
                Some(Err(e)) => {
                    handle.mark_done();
                    Err(VmBamlError::Io {
                        message: format!("SSE stream error: {e}"),
                    })
                }
                None => {
                    handle.mark_done();
                    Ok(None)
                }
            }
            .map_err(VmRustFnError::from)
        }))
    }

    fn close(self: Arc<Self>) -> OpOutput<()> {
        self.mark_done();
        OpOutput::ok(())
    }

    fn measure(&self, meter: &mut sys_types::Meter) {
        meter.bytes(self.retained_bytes());
    }
}

enum DrainResult {
    Events(Vec<sys_types::sse::SseEvent>),
    Error(String),
    Done,
    Empty,
}

fn drain_receiver(handle: &WasmSseStreamHandle) -> DrainResult {
    let mut guard = handle.receiver_ref().borrow_mut();
    let Some(receiver) = guard.as_mut() else {
        return DrainResult::Done;
    };

    let mut events = Vec::new();
    loop {
        match receiver.try_recv() {
            Ok(Ok(event)) => {
                handle.received(&event);
                events.push(event);
            }
            Ok(Err(e)) => {
                guard.take();
                return DrainResult::Error(e);
            }
            Err(futures::channel::mpsc::TryRecvError::Closed) => {
                guard.take();
                if events.is_empty() {
                    return DrainResult::Done;
                }
                return DrainResult::Events(events);
            }
            Err(futures::channel::mpsc::TryRecvError::Empty) => {
                if events.is_empty() {
                    return DrainResult::Empty;
                }
                return DrainResult::Events(events);
            }
        }
    }
}

fn serialize_sse_events(events: Vec<sys_types::sse::SseEvent>) -> Result<String, VmRustFnError> {
    let json_events: Vec<serde_json::Value> = events
        .into_iter()
        .map(|e| {
            serde_json::json!({
                "event": e.event,
                "data": e.data,
                "id": e.id,
            })
        })
        .collect();
    serde_json::to_string(&json_events).map_err(|e| {
        VmInternalError::BridgeFailure {
            message: format!("failed to serialize SSE events: {e}"),
        }
        .into()
    })
}

async fn sse_background_task(
    byte_stream: crate::registry::ByteStream,
    content_type: Option<String>,
    sender: futures::channel::mpsc::UnboundedSender<Result<sys_types::sse::SseEvent, String>>,
    retained: Arc<sys_types::RetainedBytes>,
) {
    use futures::StreamExt;

    let mut stream = byte_stream;
    let mut parser = sys_types::sse::StreamDecoder::for_content_type(content_type.as_deref());

    loop {
        match stream.next().await {
            Some(Ok(bytes)) => {
                let events = match parser.feed(&bytes) {
                    Ok(events) => events,
                    Err(e) => {
                        let _ = sender.unbounded_send(Err(e.to_string()));
                        return;
                    }
                };
                for event in events {
                    let bytes = event.retained_bytes();
                    if sender.unbounded_send(Ok(event)).is_err() {
                        return;
                    }
                    retained.add(bytes);
                }
            }
            Some(Err(e)) => {
                let _ = sender.unbounded_send(Err(format!("{e}")));
                return;
            }
            None => {
                let final_events = match parser.finish() {
                    Ok(events) => events,
                    Err(e) => {
                        let _ = sender.unbounded_send(Err(e.to_string()));
                        return;
                    }
                };
                for event in final_events {
                    let bytes = event.retained_bytes();
                    if sender.unbounded_send(Ok(event)).is_err() {
                        return;
                    }
                    retained.add(bytes);
                }
                return;
            }
        }
    }
}

impl IoNamespaceHttp for WasmHttp {
    fn _fetch(
        &self,
        _heap: &Arc<BexHeap>,
        call_id: CallId,
        url: String,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        let req = io::owned::http::Request {
            method: "GET".to_string(),
            url,
            headers: indexmap::IndexMap::new(),
            body: String::new(),
            timeout: None,
            connect_timeout: None,
        };
        self.do_send(call_id, req)
    }

    fn _send(
        &self,
        _heap: &Arc<BexHeap>,
        call_id: CallId,
        request: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        self.do_send(call_id, request)
    }

    fn _send_sse(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        request: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::SseStream> {
        SysOpOutput::async_op(SendFuture(async move {
            let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|e| {
                VmBamlError::InvalidArgument {
                    message: format!("Invalid HTTP method '{}': {e}", request.method),
                }
            })?;

            let client = reqwest::Client::new();
            let mut builder = client.request(method, &request.url);

            for (key, value) in &request.headers {
                builder = builder.header(key.as_str(), value.as_str());
            }

            if !request.body.is_empty() {
                builder = builder.body(request.body.clone());
            }

            let response = builder.send().await.map_err(|e| VmBamlError::Io {
                message: format!("SSE connection failed: {e}"),
            })?;

            if !response.status().is_success() {
                let status = response.status().as_u16();
                let body = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "<could not read body>".to_string());
                return Err(VmRustFnError::from(VmBamlError::Io {
                    message: format!("SSE request failed with status {status}: {body}"),
                }));
            }

            let url = response.url().to_string();
            let status_code = i64::from(response.status().as_u16());
            let headers: indexmap::IndexMap<String, String> = response
                .headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
                .collect();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let byte_stream = Box::pin(response.bytes_stream());

            let (sender, receiver) = futures::channel::mpsc::unbounded();
            let retained = Arc::new(sys_types::RetainedBytes::new(0));
            wasm_bindgen_futures::spawn_local(sse_background_task(
                byte_stream,
                content_type,
                sender,
                Arc::clone(&retained),
            ));

            Ok(io::owned::http::SseStream {
                url,
                status_code,
                headers,
                _state: Arc::new(WasmSseStreamHandle::new(receiver, retained)),
            })
        }))
    }
}

fn header_observations(headers: &indexmap::IndexMap<String, String>) -> Vec<HeaderObservation> {
    headers
        .iter()
        .map(|(name, value)| HeaderObservation::observe(name, value))
        .collect()
}
