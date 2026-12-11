//! `baml.http` on the host's `fetch` (`baml_native_rt::host::http_start`).
//!
//! Exported on wasm; compiled into native test builds, which drive it with an
//! in-process host. The host follows redirects and
//! enforces the time limits it is given; this module encodes requests,
//! decodes the response head, streams the body, and maps host failures to the
//! same BAML errors the operating-system backend raises. HTTP servers and
//! custom TLS configuration raise `HostUnavailable`.

#![allow(clippy::used_underscore_items)]

use std::{
    fmt::Write as _,
    future::poll_fn,
    str::FromStr as _,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
    time::Duration,
};

use ::http::{HeaderName, HeaderValue, Method};
use baml_native_rt::{
    Any, AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Func, Map, Str,
    host::{self, HostOp, Message, Status},
};

use crate::{
    bindings::{
        AsyncGcThrow, AsyncPanic, OwnedThrow,
        errors::{InvalidArgument, Io, Timeout},
        http::{
            _ResponseBody::{self as ResponseBodyBindings, BytesError, TextError},
            _ServerState,
            _SseState::{self as SseStateBindings, NextError},
            _TlsKeys, FetchError, Request, Response, SendError, SendSseError, Server,
            ServerRequest, SseStream, TlsConfig,
        },
        panics::HostUnavailable,
    },
    collect_response_headers, duration_to_owned, optional_timeout_from_le_bytes,
};

/// This backend's implementation of the `baml.http` natives.
pub struct Natives;

pub mod http {
    use std::sync::{Arc, Mutex};

    use super::{BodyState, SseInner};

    /// Body of a response: a live host stream, a buffered body built by
    /// `Response.new`, or consumed.
    pub struct _ResponseBody {
        pub(crate) state: Arc<Mutex<BodyState>>,
    }

    impl _ResponseBody {
        pub(crate) fn from_buffered(bytes: Vec<u8>) -> Self {
            Self {
                state: Arc::new(Mutex::new(BodyState::Buffered(bytes))),
            }
        }
    }

    /// An open server-sent-events stream.
    pub struct _SseState {
        pub(crate) inner: Arc<Mutex<SseInner>>,
    }

    /// Never constructed: `Server.bind` raises `HostUnavailable`.
    pub struct _ServerState;
    /// Never constructed: `TlsConfig` raises `HostUnavailable`.
    pub struct _TlsKeys;
}

pub(crate) enum BodyState {
    Live(HostOp),
    Buffered(Vec<u8>),
    Consumed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HttpRequestError {
    Io(String),
    Timeout {
        message: String,
        duration: Option<Duration>,
        timeout_type: &'static str,
    },
}

pub(crate) struct CompletedHttpResponse {
    pub(crate) status_code: i64,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) url: String,
    pub(crate) body: BodyState,
}

fn host_unavailable(what: &str) -> HostUnavailable::Owned {
    HostUnavailable::Owned {
        resource: "http".to_string(),
        message: format!("{what} is not available in the WebAssembly runtime"),
    }
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// Encodes a request for the host: a little-endian `u32` length, that many
/// bytes of JSON (`method`, `url`, `headers` as `[name, value]` pairs,
/// `timeout_ms`, `connect_timeout_ms`), then the raw body bytes.
pub(crate) fn encode_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Vec<u8> {
    let head = serde_json::json!({
        "method": method,
        "url": url,
        "headers": headers.iter().map(|(k, v)| [k, v]).collect::<Vec<_>>(),
        "timeout_ms": total_timeout.map(duration_ms),
        "connect_timeout_ms": connect_timeout.map(duration_ms),
    });
    let json = serde_json::to_vec(&head).unwrap_or_default();
    let mut out = Vec::with_capacity(4 + json.len() + body.len());
    out.extend_from_slice(&u32::try_from(json.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(body);
    out
}

/// A decoded response head: `{"status": 200, "url": "...", "headers": [[name, value], ...]}`.
pub(crate) struct ResponseHead {
    pub(crate) status: i64,
    pub(crate) url: Option<String>,
    pub(crate) headers: Vec<(String, String)>,
}

pub(crate) fn decode_response_head(bytes: &[u8]) -> Result<ResponseHead, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid response head: {e}"))?;
    let status = value
        .get("status")
        .and_then(serde_json::Value::as_i64)
        .filter(|s| (100..=999).contains(s))
        .ok_or("invalid response head: missing or invalid `status`")?;
    let url = value
        .get("url")
        .and_then(serde_json::Value::as_str)
        .filter(|u| !u.is_empty())
        .map(str::to_owned);
    let mut headers = Vec::new();
    if let Some(list) = value.get("headers") {
        let list = list
            .as_array()
            .ok_or("invalid response head: `headers` is not an array")?;
        for pair in list {
            match pair.as_array().map(Vec::as_slice) {
                Some([serde_json::Value::String(k), serde_json::Value::String(v)]) => {
                    headers.push((k.clone(), v.clone()));
                }
                _ => {
                    return Err(
                        "invalid response head: a header is not a [name, value] pair".into(),
                    );
                }
            }
        }
    }
    Ok(ResponseHead {
        status,
        url,
        headers,
    })
}

/// Sends a request through the host and waits for the response head. The
/// body stays on the host until read.
pub(crate) async fn execute_http_request(
    method: Method,
    url_str: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let parsed = url::Url::parse(&url_str).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP request for '{url_str}': {e}"))
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(HttpRequestError::Io(format!(
                "HTTP request to '{parsed}' failed: unsupported URL scheme '{other}'"
            )));
        }
    }
    for (k, v) in &headers {
        HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| HttpRequestError::Io(format!("Invalid HTTP header name '{k}': {e}")))?;
        HeaderValue::from_str(v).map_err(|e| {
            HttpRequestError::Io(format!("Invalid HTTP header value for '{k}': {e}"))
        })?;
    }

    let request = encode_request(
        method.as_str(),
        parsed.as_str(),
        &headers,
        body.as_deref().unwrap_or("").as_bytes(),
        total_timeout,
        connect_timeout,
    );
    let mut op = host::http_start(&request);
    drop(request);

    let failed =
        |reason: &str| HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {reason}"));
    match op.next_message().await {
        Some(Message {
            status: Status::Data,
            data,
        }) => {
            let head = decode_response_head(&data).map_err(|e| failed(&e))?;
            Ok(CompletedHttpResponse {
                status_code: head.status,
                headers: collect_response_headers(
                    head.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                ),
                url: head.url.unwrap_or_else(|| parsed.to_string()),
                body: BodyState::Live(op),
            })
        }
        Some(
            msg @ Message {
                status: Status::Error,
                ..
            },
        ) => Err(failed(&msg.text())),
        Some(
            msg @ Message {
                status: Status::Timeout,
                ..
            },
        ) => {
            let (duration, timeout_type) = if msg.data == b"connect_timeout" {
                (connect_timeout, "connect_timeout")
            } else {
                (total_timeout, "timeout")
            };
            Err(HttpRequestError::Timeout {
                message: format!("HTTP request to '{url_str}' timed out"),
                duration,
                timeout_type,
            })
        }
        Some(Message {
            status: Status::End,
            ..
        })
        | None => Err(failed("the host ended the request without a response")),
    }
}

fn body_message_error(msg: &Message) -> Option<HttpRequestError> {
    match msg.status {
        Status::Error => Some(HttpRequestError::Io(format!(
            "Failed to read HTTP response body: {}",
            msg.text()
        ))),
        Status::Timeout => Some(HttpRequestError::Timeout {
            message: "HTTP response body read timed out".to_string(),
            duration: None,
            timeout_type: "timeout",
        }),
        Status::Data | Status::End => None,
    }
}

/// Reads the whole body. Returns the bytes and whether they were buffered
/// (`Response.new`) rather than received.
pub(crate) async fn consume_response_bytes(
    state_arc: Arc<Mutex<BodyState>>,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let state = {
        let mut guard = state_arc.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *guard, BodyState::Consumed)
    };
    match state {
        BodyState::Buffered(bytes) => Ok((bytes, true)),
        BodyState::Consumed => Err(HttpRequestError::Io(
            "HTTP response body has already been consumed".to_string(),
        )),
        BodyState::Live(mut op) => {
            let mut body = Vec::new();
            while let Some(msg) = op.next_message().await {
                if let Some(err) = body_message_error(&msg) {
                    return Err(err);
                }
                body.extend_from_slice(&msg.data);
                if msg.status == Status::End {
                    break;
                }
            }
            Ok((body, false))
        }
    }
}

// ── Server-sent events ──────────────────────────────────────────────────────

/// One parsed event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub(crate) event: String,
    pub(crate) data: String,
    pub(crate) id: Option<String>,
}

/// Incremental parser for the `text/event-stream` format (WHATWG HTML,
/// "Server-sent events"), the same rules the VM's parser follows.
#[derive(Default)]
pub(crate) struct SseParser {
    buffer: Vec<u8>,
    event_type: String,
    data_lines: Vec<String>,
    id: Option<String>,
}

impl SseParser {
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some((end, skip)) = self.find_line_end() {
            let line = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
            self.buffer.drain(..end + skip);
            self.process_line(&line, &mut events);
        }
        events
    }

    /// Ends the stream: a partial last line is processed and a pending event
    /// is dispatched even without the closing blank line.
    pub(crate) fn finish(&mut self) -> Vec<SseEvent> {
        if !self.buffer.is_empty() {
            self.buffer.push(b'\n');
        }
        let mut events = self.feed(&[]);
        self.dispatch(&mut events);
        events
    }

    fn dispatch(&mut self, events: &mut Vec<SseEvent>) {
        if !self.data_lines.is_empty() {
            events.push(SseEvent {
                event: if self.event_type.is_empty() {
                    "message".to_string()
                } else {
                    std::mem::take(&mut self.event_type)
                },
                data: self.data_lines.join("\n"),
                id: self.id.clone(),
            });
            self.data_lines.clear();
        }
        self.event_type.clear();
    }

    fn process_line(&mut self, line: &str, events: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.dispatch(events);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => value.clone_into(&mut self.event_type),
            "data" => self.data_lines.push(value.to_owned()),
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            _ => {}
        }
    }

    fn find_line_end(&self) -> Option<(usize, usize)> {
        let bytes = self.buffer.as_slice();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                return Some((i, 1));
            }
            if b == b'\r' {
                // Hold a trailing '\r' until the next chunk shows whether "\n" follows.
                if i + 1 == bytes.len() {
                    return None;
                }
                let skip = if bytes[i + 1] == b'\n' { 2 } else { 1 };
                return Some((i, skip));
            }
        }
        None
    }
}

/// State behind `_SseState`.
pub(crate) struct SseInner {
    op: Option<HostOp>,
    parser: SseParser,
    pending: Vec<SseEvent>,
    error: Option<HttpRequestError>,
    done: bool,
    closed: bool,
}

impl SseInner {
    pub(crate) fn new(body: BodyState) -> Self {
        let (op, pending, done) = match body {
            BodyState::Live(op) => (Some(op), Vec::new(), false),
            BodyState::Buffered(bytes) => {
                let mut parser = SseParser::default();
                let mut events = parser.feed(&bytes);
                events.extend(parser.finish());
                (None, events, true)
            }
            BodyState::Consumed => (None, Vec::new(), true),
        };
        Self {
            op,
            parser: SseParser::default(),
            pending,
            error: None,
            done,
            closed: false,
        }
    }

    fn absorb(&mut self, msg: Option<Message>) {
        match msg {
            Some(msg) => {
                if let Some(err) = body_message_error(&msg) {
                    self.error = Some(err);
                    self.finish_stream();
                    return;
                }
                let events = self.parser.feed(&msg.data);
                self.pending.extend(events);
                if msg.status == Status::End {
                    self.finish_stream();
                }
            }
            None => self.finish_stream(),
        }
    }

    fn finish_stream(&mut self) {
        let events = self.parser.finish();
        self.pending.extend(events);
        self.done = true;
        self.op = None;
    }

    /// Ends the stream and tells the host to abort the request.
    pub(crate) fn close(&mut self) {
        self.closed = true;
        self.done = true;
        self.pending.clear();
        self.error = None;
        self.op = None;
    }
}

/// Encodes a batch of events as the JSON array `SseStream.next()` returns:
/// `[{"event": ..., "data": ..., "id": ...}, ...]`, keys in that order.
pub(crate) fn encode_sse_batch(events: &[SseEvent]) -> String {
    let quote = |s: &str| serde_json::Value::from(s).to_string();
    let mut out = String::from("[");
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let id = e.id.as_deref().map_or_else(|| "null".to_string(), quote);
        let _ = write!(
            out,
            r#"{{"event":{},"data":{},"id":{id}}}"#,
            quote(&e.event),
            quote(&e.data)
        );
    }
    out.push(']');
    out
}

/// Waits for the next batch of events. `Ok(None)` once the stream is done
/// or closed; events received before an error are returned before it.
pub(crate) async fn next_sse_batch(
    inner: &Arc<Mutex<SseInner>>,
) -> Result<Option<String>, HttpRequestError> {
    poll_fn(|cx| {
        let mut state = inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.closed {
                return Poll::Ready(Ok(None));
            }
            if !state.pending.is_empty() {
                let batch = std::mem::take(&mut state.pending);
                return Poll::Ready(Ok(Some(encode_sse_batch(&batch))));
            }
            if let Some(err) = state.error.take() {
                return Poll::Ready(Err(err));
            }
            if state.done {
                return Poll::Ready(Ok(None));
            }
            let Some(op) = state.op.as_mut() else {
                state.done = true;
                continue;
            };
            match op.poll_message(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(msg) => state.absorb(msg),
            }
        }
    })
    .await
}

// ── GC-side glue ────────────────────────────────────────────────────────────

fn alloc_http_response<'s>(
    gc: &mut AsyncGc<'s, '_>,
    resp: CompletedHttpResponse,
) -> AsyncRoot<'s, Response::Instance> {
    let mut builder = gc.map_builder::<Str, Str>(resp.headers.len());
    for (k, v) in &resp.headers {
        let _ = gc.try_scoped_unit::<std::convert::Infallible>(|sub| {
            let k_root = sub.alloc_str(k);
            let v_root = sub.alloc_str(v);
            builder.insert(sub, k_root, v_root);
            Ok(())
        });
    }
    let r_headers = builder.finish();
    let r_url = gc.alloc_str(&resp.url);
    let body = http::_ResponseBody {
        state: Arc::new(Mutex::new(resp.body)),
    };
    let r_body = ResponseBodyBindings::instance(gc, body);
    let local = Response::alloc(gc, resp.status_code, r_headers, r_url, r_body);
    gc.promote(local)
}

fn alloc_sse_stream<'s>(
    gc: &mut AsyncGc<'s, '_>,
    resp: CompletedHttpResponse,
) -> AsyncRoot<'s, SseStream::Instance> {
    let mut builder = gc.map_builder::<Str, Str>(resp.headers.len());
    for (k, v) in &resp.headers {
        let _ = gc.try_scoped_unit::<std::convert::Infallible>(|sub| {
            let k_root = sub.alloc_str(k);
            let v_root = sub.alloc_str(v);
            builder.insert(sub, k_root, v_root);
            Ok(())
        });
    }
    let r_headers = builder.finish();
    let r_url = gc.alloc_str(&resp.url);
    let state = http::_SseState {
        inner: Arc::new(Mutex::new(SseInner::new(resp.body))),
    };
    let r_state = SseStateBindings::instance(gc, state);
    let local = SseStream::alloc(gc, r_url, resp.status_code, r_headers, r_state);
    gc.promote(local)
}

fn timeout_owned(message: String, duration: Option<Duration>, kind: &str) -> Timeout::Owned {
    Timeout::Owned {
        message,
        duration: duration.map(duration_to_owned),
        timeout_type: kind.to_string(),
    }
}

/// Reads the request and limits out of the GC heap.
fn decode_request<'s>(
    cx: &mut AsyncCx<'s>,
    request: &AsyncRoot<'s, Request::Instance>,
    timeout_nanos: &AsyncRoot<'s, Bigint>,
    connect_timeout_nanos: &AsyncRoot<'s, Bigint>,
) -> (Request::Owned, Option<Duration>, Option<Duration>) {
    cx.with_gc(|gc| {
        let req: Request::Owned = gc.to_owned(request);
        let total = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(timeout_nanos));
        let connect = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(connect_timeout_nanos));
        (req, total, connect)
    })
}

fn parse_method(method: &str, op: &str) -> Result<Method, String> {
    if method.is_empty() {
        return Err(format!("baml.http.{op}: Request.method cannot be empty"));
    }
    Method::from_str(method).map_err(|_| format!("baml.http.{op}: invalid HTTP method `{method}`"))
}

impl crate::bindings::http::Rust for Natives {
    async fn _fetch<'s>(
        cx: &mut AsyncCx<'s>,
        url: AsyncRoot<'s, Str>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, FetchError<'s>> {
        let (url, total_timeout, connect_timeout) = cx.with_gc(|gc| {
            let url = gc.str(&url).to_owned();
            let total = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&timeout_nanos));
            let connect =
                optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&connect_timeout_nanos));
            (url, total, connect)
        });
        let res = execute_http_request(
            Method::GET,
            url,
            Vec::new(),
            None,
            total_timeout,
            connect_timeout,
        )
        .await;
        cx.with_gc(|gc| match res {
            Ok(resp) => Ok(alloc_http_response(gc, resp)),
            Err(HttpRequestError::Io(message)) => {
                Err(FetchError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(FetchError::Timeout(gc.alloc_async(timeout_owned(
                message,
                duration,
                timeout_type,
            )))),
        })
    }

    async fn _send<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, SendError<'s>> {
        let (req, total_timeout, connect_timeout) =
            decode_request(cx, &request, &timeout_nanos, &connect_timeout_nanos);
        let method = match parse_method(&req.method, "send") {
            Ok(m) => m,
            Err(message) => {
                return Err(SendError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };
        let res = execute_http_request(
            method,
            req.url,
            req.headers,
            Some(req.body),
            total_timeout,
            connect_timeout,
        )
        .await;
        cx.with_gc(|gc| match res {
            Ok(resp) => Ok(alloc_http_response(gc, resp)),
            Err(HttpRequestError::Io(message)) => {
                Err(SendError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(SendError::Timeout(gc.alloc_async(timeout_owned(
                message,
                duration,
                timeout_type,
            )))),
        })
    }

    async fn _send_sse<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, SseStream::Instance>, SendSseError<'s>> {
        let (req, total_timeout, connect_timeout) =
            decode_request(cx, &request, &timeout_nanos, &connect_timeout_nanos);
        let method = match parse_method(&req.method, "send_sse") {
            Ok(m) => m,
            Err(message) => {
                return Err(SendSseError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };
        let res = open_sse(
            method,
            req.url,
            req.headers,
            req.body,
            total_timeout,
            connect_timeout,
        )
        .await;
        cx.with_gc(|gc| match res {
            Ok(resp) => Ok(alloc_sse_stream(gc, resp)),
            Err(HttpRequestError::Io(message)) => {
                Err(SendSseError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(SendSseError::Timeout(gc.alloc_async(timeout_owned(
                message,
                duration,
                timeout_type,
            )))),
        })
    }
}

/// Sends the request for an event stream. A non-2xx response is an `Io`
/// error carrying the response body, as in the VM.
pub(crate) async fn open_sse(
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let resp = execute_http_request(
        method,
        url,
        headers,
        Some(body),
        total_timeout,
        connect_timeout,
    )
    .await?;
    if (200..300).contains(&resp.status_code) {
        return Ok(resp);
    }
    let status = resp.status_code;
    let body = match consume_response_bytes(Arc::new(Mutex::new(resp.body))).await {
        Ok((bytes, _)) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err @ HttpRequestError::Timeout { .. }) => return Err(err),
        Err(HttpRequestError::Io(_)) => "<could not read body>".to_string(),
    };
    Err(HttpRequestError::Io(format!(
        "SSE request failed with status {status}: {body}"
    )))
}

impl crate::bindings::http::Response::Rust for Natives {
    async fn new<'s>(
        cx: &mut AsyncCx<'s>,
        status_code: i64,
        headers: AsyncRoot<'s, Map<Str, Str>>,
        body: AsyncRoot<'s, Bytes>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        Ok(cx.with_gc(|gc| {
            let body_bytes = gc.bytes(&body).to_vec();
            let r_headers = gc.local(&headers);
            let r_url = gc.alloc_str("");
            let r_body =
                ResponseBodyBindings::instance(gc, http::_ResponseBody::from_buffered(body_bytes));
            let local = Response::alloc(gc, status_code, r_headers, r_url, r_body);
            gc.promote(local)
        }))
    }

    async fn new_streaming<'s>(
        cx: &mut AsyncCx<'s>,
        _status_code: i64,
        _headers: AsyncRoot<'s, Map<Str, Str>>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        Err(AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
            gc.alloc_async(host_unavailable("baml.http.Response.new_streaming"))
        })))
    }
}

fn server_unavailable<'s, E>(cx: &mut AsyncCx<'s>, what: &str) -> AsyncGcThrow<'s, E> {
    AsyncGcThrow::Panic(AsyncPanic::HostUnavailable(
        cx.with_gc(|gc| gc.alloc_async(host_unavailable(what))),
    ))
}

impl crate::bindings::http::Server::Rust for Natives {
    async fn bind<'s>(
        cx: &mut AsyncCx<'s>,
        _addr: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Server::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        Err(server_unavailable(cx, "baml.http.Server"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn _serve<'s>(
        cx: &mut AsyncCx<'s>,
        _state: AsyncRoot<'s, _ServerState::Instance>,
        _handler: AsyncRoot<'s, Func<(ServerRequest::Instance,), Response::Instance>>,
        _websocket: AsyncRoot<'s, Func<(ServerRequest::Instance,), Any>>,
        _tls_keys: Option<AsyncRoot<'s, _TlsKeys::Instance>>,
        _allow_tls1_2: bool,
        _tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
        _allow_http1: bool,
        _allow_http2: bool,
        _max_body_size: i64,
        _max_connections: i64,
        _header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<std::convert::Infallible, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        Err(server_unavailable(cx, "baml.http.Server"))
    }
}

impl crate::bindings::http::TlsConfig::Rust for Natives {
    async fn _new<'s>(
        cx: &mut AsyncCx<'s>,
        _cert_pem: AsyncRoot<'s, Bytes>,
        _key_pem: AsyncRoot<'s, Bytes>,
        _allow_tls1_2: bool,
        _handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, TlsConfig::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        Err(server_unavailable(cx, "baml.http.TlsConfig"))
    }
}

fn body_error_parts(err: HttpRequestError) -> Result<Io::Owned, Timeout::Owned> {
    match err {
        HttpRequestError::Io(message) => Ok(Io::Owned { message }),
        HttpRequestError::Timeout {
            message,
            duration,
            timeout_type,
        } => Err(timeout_owned(message, duration, timeout_type)),
    }
}

impl crate::bindings::http::_ResponseBody::Rust for http::_ResponseBody {
    async fn text(&self) -> Result<String, TextError> {
        let (bytes, is_buffered) = consume_response_bytes(Arc::clone(&self.state))
            .await
            .map_err(|err| match body_error_parts(err) {
                Ok(io) => TextError::Io(io),
                Err(timeout) => TextError::Timeout(timeout),
            })?;
        if is_buffered {
            String::from_utf8(bytes).map_err(|e| {
                TextError::Io(Io::Owned {
                    message: format!("Buffered HTTP response body is not valid UTF-8: {e}"),
                })
            })
        } else {
            Ok(String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
        }
    }

    async fn bytes(&self) -> Result<Vec<u8>, BytesError> {
        let (bytes, _) = consume_response_bytes(Arc::clone(&self.state))
            .await
            .map_err(|err| match body_error_parts(err) {
                Ok(io) => BytesError::Io(io),
                Err(timeout) => BytesError::Timeout(timeout),
            })?;
        Ok(bytes)
    }

    async fn write(&self, _data: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        Err(OwnedThrow::Error(Io::Owned {
            message: "HTTP response body is not a streaming server response".to_string(),
        }))
    }

    async fn end(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        Err(OwnedThrow::Error(Io::Owned {
            message: "HTTP response body is not a streaming server response".to_string(),
        }))
    }
}

impl crate::bindings::http::_SseState::Rust for http::_SseState {
    async fn next(&self) -> Result<Option<String>, NextError> {
        next_sse_batch(&self.inner)
            .await
            .map_err(|err| match body_error_parts(err) {
                Ok(io) => NextError::Io(io),
                Err(timeout) => NextError::Timeout(timeout),
            })
    }

    async fn close(&self) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .close();
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fetch_adversarial_tests.rs"]
mod adversarial_tests;
