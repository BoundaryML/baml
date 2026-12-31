//! What `baml.http` calls: moves values between the GC heap and [`client`],
//! and picks the transport.
//!
//! [`client`]: crate::client

#![allow(clippy::used_underscore_items)]

#[cfg(not(target_family = "wasm"))]
use std::sync::PoisonError;
use std::time::Duration;

use baml_native_rt::{AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Map, Str};
use std_net_policy::{check_method, duration_to_owned, timeout_from_le_bytes};

use crate::{
    bindings::{
        AsyncPanic, OwnedThrow,
        errors::{InvalidArgument, Io, Timeout},
        http::{
            _ResponseBody::{self as ResponseBodyBindings, BytesError, TextError},
            _SseState::{self as SseStateBindings, NextError},
            FetchError, Request, Response, SendError, SendSseError, SseStream,
        },
    },
    client::{
        self, BodyState, ClientRequest, ClientResponse, HttpRequestError, SseReader, Transport,
    },
};

pub struct Natives;

pub mod http {
    use std::sync::{Arc, Mutex};

    use crate::client::{BodyState, SseReader};

    pub struct _ResponseBody {
        pub(crate) state: Arc<Mutex<BodyState>>,
    }

    impl _ResponseBody {
        pub(crate) fn new(state: BodyState) -> Self {
            Self {
                state: Arc::new(Mutex::new(state)),
            }
        }
    }

    pub struct _SseState {
        pub(crate) reader: SseReader,
    }

    #[cfg(not(target_family = "wasm"))]
    pub use crate::native::{_ServerState, _TlsKeys, _Upgraded};
    #[cfg(target_family = "wasm")]
    pub use crate::no_server::{_ServerState, _TlsKeys, _Upgraded};
}

/// `$Error::Io` or `$Error::Timeout`, with `$make` turning the owned instance
/// into the variant's payload.
macro_rules! throw {
    ($Error:ident, $err:expr, $make:expr) => {
        match $err {
            HttpRequestError::Io(message) => $Error::Io($make(Io::Owned { message })),
            HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            } => $Error::Timeout($make(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            })),
        }
    };
}

/// Sends `request` as `events`, a stream of server-sent events, or not.
async fn run(
    transport: &impl Transport,
    request: ClientRequest,
    events: bool,
) -> Result<ClientResponse, HttpRequestError> {
    if events {
        client::open_sse(transport, request).await
    } else {
        client::execute(transport, request).await
    }
}

async fn start(request: ClientRequest, events: bool) -> Result<ClientResponse, HttpRequestError> {
    #[cfg(not(target_family = "wasm"))]
    {
        use baml_native_rt::sysop::{HTTP, Policy, policy};
        match policy(HTTP) {
            Policy::Native => {
                return run(&*crate::native::default_transport(), request, events).await;
            }
            Policy::HostDelegated => {}
            Policy::Denied => {
                return Err(HttpRequestError::Io(
                    "sysop 'http' is disabled by host policy".to_string(),
                ));
            }
        }
    }
    run(&crate::fetch::HostTransport, request, events).await
}

fn limits<'s>(
    gc: &AsyncGc<'s, '_>,
    timeout: &AsyncRoot<'s, Bigint>,
    connect_timeout: &AsyncRoot<'s, Bigint>,
) -> (Option<Duration>, Option<Duration>) {
    let limit = |nanos| timeout_from_le_bytes(&gc.bigint_le_bytes(nanos));
    (limit(timeout), limit(connect_timeout))
}

/// Reads a request out of the GC heap. Fails when its method is not one.
fn client_request<'s>(
    cx: &mut AsyncCx<'s>,
    request: &AsyncRoot<'s, Request::Instance>,
    timeout: &AsyncRoot<'s, Bigint>,
    connect_timeout: &AsyncRoot<'s, Bigint>,
) -> Result<ClientRequest, AsyncRoot<'s, InvalidArgument::Instance>> {
    cx.with_gc(|gc| {
        let request: Request::Owned = gc.to_owned(request);
        let (timeout, connect_timeout) = limits(gc, timeout, connect_timeout);
        match check_method(&request.method) {
            Ok(method) => Ok(ClientRequest {
                method,
                url: request.url,
                headers: request.headers,
                body: request.body,
                timeout,
                connect_timeout,
            }),
            Err(message) => Err(gc.alloc_async(InvalidArgument::Owned { message })),
        }
    })
}

fn alloc_headers<'s>(
    gc: &mut AsyncGc<'s, '_>,
    headers: &[(String, String)],
) -> AsyncRoot<'s, Map<Str, Str>> {
    let mut map = gc.map_builder::<Str, Str>(headers.len());
    for (name, value) in headers {
        let _ = gc.try_scoped_unit::<std::convert::Infallible>(|scope| {
            let name = scope.alloc_str(name);
            let value = scope.alloc_str(value);
            map.insert(scope, name, value);
            Ok(())
        });
    }
    let map = map.finish();
    gc.promote(map)
}

fn alloc_response<'s>(
    gc: &mut AsyncGc<'s, '_>,
    status_code: i64,
    headers: &AsyncRoot<'s, Map<Str, Str>>,
    url: &str,
    body: BodyState,
) -> AsyncRoot<'s, Response::Instance> {
    let headers = gc.local(headers);
    let url = gc.alloc_str(url);
    let body = ResponseBodyBindings::instance(gc, http::_ResponseBody::new(body));
    let response = Response::alloc(gc, status_code, headers, url, body);
    gc.promote(response)
}

fn alloc_received<'s>(
    gc: &mut AsyncGc<'s, '_>,
    response: ClientResponse,
) -> AsyncRoot<'s, Response::Instance> {
    let headers = alloc_headers(gc, &response.headers);
    alloc_response(
        gc,
        response.status_code,
        &headers,
        &response.url,
        response.body,
    )
}

fn alloc_sse_stream<'s>(
    gc: &mut AsyncGc<'s, '_>,
    response: ClientResponse,
) -> AsyncRoot<'s, SseStream::Instance> {
    let headers = alloc_headers(gc, &response.headers);
    let headers = gc.local(&headers);
    let url = gc.alloc_str(&response.url);
    let reader = SseReader::new(response.body, &response.headers);
    let state = SseStateBindings::instance(gc, http::_SseState { reader });
    let stream = SseStream::alloc(gc, url, response.status_code, headers, state);
    gc.promote(stream)
}

impl crate::bindings::http::Rust for Natives {
    async fn _fetch<'s>(
        cx: &mut AsyncCx<'s>,
        url: AsyncRoot<'s, Str>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, FetchError<'s>> {
        let request = cx.with_gc(|gc| {
            let (timeout, connect_timeout) = limits(gc, &timeout_nanos, &connect_timeout_nanos);
            ClientRequest {
                method: "GET".to_string(),
                url: gc.str(&url).to_owned(),
                headers: Vec::new(),
                body: String::new(),
                timeout,
                connect_timeout,
            }
        });
        let response = start(request, false).await;
        cx.with_gc(|gc| match response {
            Ok(response) => Ok(alloc_received(gc, response)),
            Err(e) => Err(throw!(FetchError, e, |owned| gc.alloc_async(owned))),
        })
    }

    async fn _send<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, SendError<'s>> {
        let request = client_request(cx, &request, &timeout_nanos, &connect_timeout_nanos)
            .map_err(SendError::InvalidArgument)?;
        let response = start(request, false).await;
        cx.with_gc(|gc| match response {
            Ok(response) => Ok(alloc_received(gc, response)),
            Err(e) => Err(throw!(SendError, e, |owned| gc.alloc_async(owned))),
        })
    }

    async fn _send_sse<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, SseStream::Instance>, SendSseError<'s>> {
        let request = client_request(cx, &request, &timeout_nanos, &connect_timeout_nanos)
            .map_err(SendSseError::InvalidArgument)?;
        let response = start(request, true).await;
        cx.with_gc(|gc| match response {
            Ok(response) => Ok(alloc_sse_stream(gc, response)),
            Err(e) => Err(throw!(SendSseError, e, |owned| gc.alloc_async(owned))),
        })
    }
}

impl crate::bindings::http::Response::Rust for Natives {
    async fn new<'s>(
        cx: &mut AsyncCx<'s>,
        status_code: i64,
        headers: AsyncRoot<'s, Map<Str, Str>>,
        body: AsyncRoot<'s, Bytes>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        Ok(cx.with_gc(|gc| {
            let body = BodyState::Buffered(gc.bytes(&body).to_vec());
            alloc_response(gc, status_code, &headers, "", body)
        }))
    }

    async fn new_streaming<'s>(
        cx: &mut AsyncCx<'s>,
        status_code: i64,
        headers: AsyncRoot<'s, Map<Str, Str>>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        #[cfg(not(target_family = "wasm"))]
        return Ok(cx.with_gc(|gc| {
            let body = BodyState::Streaming(crate::native::StreamingBody::new());
            alloc_response(gc, status_code, &headers, "", body)
        }));
        #[cfg(target_family = "wasm")]
        {
            let _ = (status_code, headers);
            Err(crate::no_server::unavailable(
                cx,
                "baml.http.Response.new_streaming",
            ))
        }
    }
}

impl crate::bindings::http::_ResponseBody::Rust for http::_ResponseBody {
    async fn text(&self) -> Result<String, TextError> {
        let (bytes, built) = client::read_body(&self.state)
            .await
            .map_err(|e| throw!(TextError, e, |owned| owned))?;
        match String::from_utf8(bytes) {
            Ok(text) => Ok(text),
            Err(e) if built => Err(TextError::Io(Io::Owned {
                message: format!("Buffered HTTP response body is not valid UTF-8: {e}"),
            })),
            Err(e) => {
                let text = String::from_utf8_lossy(e.as_bytes()).into_owned();
                // Longer than what was received, by the replacement characters.
                std_net_policy::check_fits("a body", text.len()).map_err(|e| {
                    TextError::Io(Io::Owned {
                        message: format!("Failed to read HTTP response body: {e}"),
                    })
                })?;
                Ok(text)
            }
        }
    }

    async fn bytes(&self) -> Result<Vec<u8>, BytesError> {
        match client::read_body(&self.state).await {
            Ok((bytes, _)) => Ok(bytes),
            Err(e) => Err(throw!(BytesError, e, |owned| owned)),
        }
    }

    /// Waits until the connection took the previous chunk.
    async fn write(&self, data: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        #[cfg(not(target_family = "wasm"))]
        let written = {
            let sender = match &*self.state.lock().unwrap_or_else(PoisonError::into_inner) {
                BodyState::Streaming(body) => Some(body.sender()),
                _ => None,
            };
            // Out of the lock, which must not be held while waiting.
            match sender {
                Some(sender) => crate::native::write_chunk(sender, data).await,
                None => Err(NOT_STREAMING),
            }
        };
        #[cfg(target_family = "wasm")]
        let written = {
            let _ = data;
            Err(NOT_STREAMING)
        };
        written.map_err(|message: &str| {
            OwnedThrow::Error(Io::Owned {
                message: message.to_string(),
            })
        })
    }

    /// The stream ends once no `write` is in flight. Does nothing to any other
    /// body.
    async fn end(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        #[cfg(not(target_family = "wasm"))]
        if let BodyState::Streaming(body) =
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner)
        {
            body.end();
        }
        Ok(())
    }
}

const NOT_STREAMING: &str = "Response.write requires a response built with Response.new_streaming";

impl crate::bindings::http::_SseState::Rust for http::_SseState {
    async fn next(&self) -> Result<Option<String>, NextError> {
        self.reader
            .next()
            .await
            .map_err(|e| throw!(NextError, e, |owned| owned))
    }

    async fn close(&self) {
        self.reader.close();
    }
}
