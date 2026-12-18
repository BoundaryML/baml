//! `baml.http.Server` on the operating system: hyper's server connections over
//! `bex2_async_io` TCP and rustls.
//!
//! A `serve` is one async Rust function that runs until its BAML thread is
//! cancelled. An accept loop and one task per connection run as native tasks;
//! each request they read is handed to the `serve` function, which calls the
//! BAML handler on a BAML thread of its own and hands the `Response` back.
//! Dropping the `serve` function cancels the accept loop, every connection,
//! every handler still running, and closes every accepted WebSocket.
//!
//! A WebSocket upgrade a `websocket` handler accepts is answered with `101`,
//! and hyper hands over the connection. `baml.ws` owns `baml.ws.WebSocket`,
//! so the connection goes to it as a `baml.http._Upgraded` (see
//! [`UpgradedConn`]), through the BAML function `baml.http._run_websocket`.

#![allow(clippy::used_underscore_items)]

use std::{
    collections::HashMap,
    future::poll_fn,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use ::http::{
    HeaderName, HeaderValue, Request as HttpRequest, Response as HttpResponse, StatusCode, Version,
    header::{CONNECTION, CONTENT_LENGTH, HOST, SEC_WEBSOCKET_KEY, TRANSFER_ENCODING},
};
use baml_native_rt::{Any, AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Func, Shared, Str};
use base64::Engine as _;
use bex2_async_io::{
    AsyncTcpListener, AsyncTcpStream, BexHyperExecutor, BexHyperTimer, BexSleep, NativeTaskHandle,
    TlsStream, sleep, sleep_until, spawn_native, timeout,
};
use bytes::Bytes as HyperBytes;
use futures::{
    FutureExt as _, StreamExt as _,
    channel::{mpsc, oneshot},
    future::{BoxFuture, Shared as SharedFuture},
    stream::FuturesUnordered,
};
use http_body_util::{BodyExt, Full, Limited, combinators::BoxBody};
use hyper::{
    body::{Body, Frame, Incoming, SizeHint},
    rt::{Read as HyperRead, ReadBufCursor, Write as HyperWrite},
    server::conn::{http1, http2},
    service::service_fn,
    upgrade::{OnUpgrade, Upgraded},
};
use hyper_util::server::conn::auto;
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
};

use super::ResponseBodyState;
use crate::{
    bindings::{
        AsyncGcThrow,
        errors::Io,
        http::{
            _ResponseBody as ResponseBodyBindings, _ServerState as ServerStateBindings,
            _TlsKeys as TlsKeysBindings, _Upgraded as UpgradedBindings, Response, Server,
            ServerRequest, TlsConfig,
        },
        ws::WebSocket,
    },
    optional_timeout_from_le_bytes,
};

type IoThrow<'s> = AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>;

fn io_throw<'s>(cx: &mut AsyncCx<'s>, message: String) -> IoThrow<'s> {
    AsyncGcThrow::Error(cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })))
}

// ── Server state and TLS keys ───────────────────────────────────────────────

/// The listener a `Server` holds between serves.
pub(crate) struct ServerStateInner {
    listener: Arc<AsyncTcpListener>,
    serving: AtomicBool,
}

/// Clears the serving flag when a serve ends, however it ends.
struct ServingGuard<'a>(&'a AtomicBool);

impl Drop for ServingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// A parsed certificate chain and private key.
pub(crate) struct TlsKeys {
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

impl TlsKeys {
    fn parse(cert_pem: &[u8], key_pem: &[u8]) -> Result<Self, String> {
        let certs = CertificateDer::pem_slice_iter(cert_pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("baml.http.TlsConfig: invalid certificate PEM: {e}"))?;
        if certs.is_empty() {
            return Err("baml.http.TlsConfig: no certificate found in cert_pem".to_string());
        }
        let key = PrivateKeyDer::from_pem_slice(key_pem)
            .map_err(|e| format!("baml.http.TlsConfig: invalid private key PEM: {e}"))?;
        Ok(Self { certs, key })
    }

    /// The rustls configuration for a serve, checking that the key fits the
    /// certificate.
    fn server_config(
        &self,
        allow_tls1_2: bool,
        allow_http1: bool,
        allow_http2: bool,
    ) -> Result<Arc<ServerConfig>, String> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let versions: &[&rustls::SupportedProtocolVersion] = if allow_tls1_2 {
            &[&rustls::version::TLS13, &rustls::version::TLS12]
        } else {
            &[&rustls::version::TLS13]
        };
        let mut config = ServerConfig::builder_with_protocol_versions(versions)
            .with_no_client_auth()
            .with_single_cert(self.certs.clone(), self.key.clone_key())
            .map_err(|e| format!("baml.http.TlsConfig: invalid certificate or key: {e}"))?;
        if allow_http2 {
            config.alpn_protocols.push(b"h2".to_vec());
        }
        if allow_http1 {
            config.alpn_protocols.push(b"http/1.1".to_vec());
        }
        Ok(Arc::new(config))
    }
}

/// Never constructed: the value of a `baml.http._Upgraded` is an
/// [`UpgradedConn`]. This struct only names the class for the generated glue.
pub struct _Upgraded;

/// The value of a `baml.http._Upgraded`: a connection upgraded to WebSocket,
/// until `baml.ws._accept_upgraded` takes it. `std_ws` reads it, and spells
/// the same type; see [`Shared`] for why it is not a type of this crate.
type UpgradedConn = Shared<Mutex<Option<Upgraded>>, UpgradedBindings::Instance>;

// ── Natives ─────────────────────────────────────────────────────────────────

pub(crate) async fn bind<'s>(
    cx: &mut AsyncCx<'s>,
    addr: AsyncRoot<'s, Str>,
) -> Result<AsyncRoot<'s, Server::Instance>, IoThrow<'s>> {
    let addr = cx.with_gc(|gc| gc.str(&addr).to_owned());
    let bound = match AsyncTcpListener::bind(&addr).await {
        Ok(listener) => listener
            .local_addr()
            .map(|local| (listener, local.to_string())),
        Err(e) => Err(e),
    };
    let (listener, local) = match bound {
        Ok(bound) => bound,
        Err(e) => {
            return Err(io_throw(
                cx,
                format!("baml.http.Server.bind: failed to bind '{addr}': {e}"),
            ));
        }
    };
    let state = crate::http::_ServerState {
        inner: ServerStateInner {
            listener: Arc::new(listener),
            serving: AtomicBool::new(false),
        },
    };
    Ok(cx.with_gc(|gc| {
        let r_addr = gc.alloc_str(&local);
        let r_state = ServerStateBindings::instance(gc, state);
        let local = Server::alloc(gc, r_addr, r_state);
        gc.promote(local)
    }))
}

pub(crate) fn tls_config_new<'s>(
    cx: &mut AsyncCx<'s>,
    cert_pem: &AsyncRoot<'s, Bytes>,
    key_pem: &AsyncRoot<'s, Bytes>,
    allow_tls1_2: bool,
    handshake_timeout_nanos: &AsyncRoot<'s, Bigint>,
) -> Result<AsyncRoot<'s, TlsConfig::Instance>, IoThrow<'s>> {
    let (cert_pem, key_pem) =
        cx.with_gc(|gc| (gc.bytes(cert_pem).to_vec(), gc.bytes(key_pem).to_vec()));
    let parsed = TlsKeys::parse(&cert_pem, &key_pem).and_then(|keys| {
        // Reject a key that does not fit the certificate now, not at serve.
        keys.server_config(allow_tls1_2, true, true)?;
        Ok(keys)
    });
    let keys = match parsed {
        Ok(keys) => keys,
        Err(message) => return Err(io_throw(cx, message)),
    };
    Ok(cx.with_gc(|gc| {
        let r_keys = TlsKeysBindings::instance(gc, crate::http::_TlsKeys { keys });
        let r_timeout = gc.local(handshake_timeout_nanos);
        let local = TlsConfig::alloc(gc, allow_tls1_2, r_keys, r_timeout);
        gc.promote(local)
    }))
}

/// Everything a connection needs from `serve`'s arguments.
struct ConnConfig {
    tls: Option<Arc<ServerConfig>>,
    tls_handshake_timeout: Option<Duration>,
    http: HttpBuilder,
    max_body_size: usize,
    header_read_timeout: Option<Duration>,
}

/// hyper's server for the HTTP versions a serve allows.
enum HttpBuilder {
    /// Both versions: the auto builder picks one by the HTTP/2 preface.
    Auto(auto::Builder<BexHyperExecutor>),
    /// HTTP/1 only. hyper-util's auto builder ignores `http1_only` when it
    /// serves upgrades, so this is hyper's own HTTP/1 server.
    Http1(http1::Builder),
    /// HTTP/2 only, which has no upgrades.
    Http2(http2::Builder<BexHyperExecutor>),
}

impl HttpBuilder {
    fn new(allow_http1: bool, allow_http2: bool, header_read_timeout: Option<Duration>) -> Self {
        match (allow_http1, allow_http2) {
            (true, true) => {
                let mut builder = auto::Builder::new(BexHyperExecutor::new());
                builder
                    .http1()
                    .timer(BexHyperTimer::new())
                    .header_read_timeout(header_read_timeout);
                builder.http2().timer(BexHyperTimer::new());
                Self::Auto(builder)
            }
            (true, false) => {
                let mut builder = http1::Builder::new();
                builder
                    .timer(BexHyperTimer::new())
                    .header_read_timeout(header_read_timeout);
                Self::Http1(builder)
            }
            _ => {
                let mut builder = http2::Builder::new(BexHyperExecutor::new());
                builder.timer(BexHyperTimer::new());
                Self::Http2(builder)
            }
        }
    }
}

type HandlerFn = Func<(ServerRequest::Instance,), Response::Instance>;
type WebsocketFn = Func<(ServerRequest::Instance,), Any>;
/// `baml.http.WsAccept`.
type WsAcceptFn = Func<(WebSocket::Instance,), ()>;
type RunWebsocketFn = Func<(UpgradedBindings::Instance, WsAcceptFn), ()>;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve<'s>(
    cx: &mut AsyncCx<'s>,
    state: AsyncRoot<'s, ServerStateBindings::Instance>,
    handler: AsyncRoot<'s, HandlerFn>,
    websocket: AsyncRoot<'s, WebsocketFn>,
    run_websocket: AsyncRoot<'s, RunWebsocketFn>,
    tls_keys: Option<AsyncRoot<'s, TlsKeysBindings::Instance>>,
    allow_tls1_2: bool,
    tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
    allow_http1: bool,
    allow_http2: bool,
    max_body_size: i64,
    max_connections: i64,
    header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
) -> Result<std::convert::Infallible, IoThrow<'s>> {
    let (state, keys, tls_handshake_timeout, header_read_timeout) = cx.with_gc(|gc| {
        (
            gc.rust_arc::<crate::http::_ServerState>(&state),
            tls_keys
                .as_ref()
                .map(|keys| gc.rust_arc::<crate::http::_TlsKeys>(keys)),
            optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&tls_handshake_timeout_nanos)),
            optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&header_read_timeout_nanos)),
        )
    });

    if !allow_http1 && !allow_http2 {
        return Err(io_throw(
            cx,
            "baml.http.Server.serve: at least one of allow_http1 and allow_http2 must be true"
                .to_string(),
        ));
    }
    let Ok(max_body_size) = usize::try_from(max_body_size) else {
        return Err(io_throw(
            cx,
            format!(
                "baml.http.Server.serve: max_body_size must not be negative, got {max_body_size}"
            ),
        ));
    };
    let max_connections = match usize::try_from(max_connections) {
        Ok(n) if n > 0 => n,
        _ => {
            return Err(io_throw(
                cx,
                format!(
                    "baml.http.Server.serve: max_connections must be at least 1, got {max_connections}"
                ),
            ));
        }
    };
    let tls = match keys.map(|k| k.keys.server_config(allow_tls1_2, allow_http1, allow_http2)) {
        None => None,
        Some(Ok(config)) => Some(config),
        Some(Err(message)) => return Err(io_throw(cx, message)),
    };

    let inner = &state.inner;
    if inner
        .serving
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(io_throw(
            cx,
            "baml.http.Server.serve: this server is already serving".to_string(),
        ));
    }
    let _serving = ServingGuard(&inner.serving);

    let config = Arc::new(ConnConfig {
        tls,
        tls_handshake_timeout,
        http: HttpBuilder::new(allow_http1, allow_http2, header_read_timeout),
        max_body_size,
        header_read_timeout,
    });
    let (job_tx, mut jobs) = mpsc::unbounded();
    let conns = Arc::new(ConnSet::default());
    let shutdown = Arc::new(Closer::default());
    let _tasks = ServeTasks {
        accept: spawn_native(accept_loop(
            Arc::clone(&inner.listener),
            config,
            job_tx,
            Arc::clone(&conns),
            Arc::new(ConnLimit::new(max_connections)),
            Arc::clone(&shutdown),
        )),
        conns,
        shutdown,
    };

    // Each item is polled only when it is woken.
    let mut inflight: FuturesUnordered<BoxFuture<'s, Done<'s>>> = FuturesUnordered::new();
    loop {
        let event = poll_fn(|task_cx| {
            // Finished work first: it answers a waiting connection and frees
            // the roots of its request.
            if let Poll::Ready(Some(done)) = inflight.poll_next_unpin(task_cx) {
                return Poll::Ready(Event::Done(done));
            }
            match jobs.poll_next_unpin(task_cx) {
                Poll::Ready(Some(job)) => Poll::Ready(Event::Job(job)),
                // The accept loop holds a sender for as long as `serve` runs.
                Poll::Ready(None) | Poll::Pending => Poll::Pending,
            }
        })
        .await;

        match event {
            Event::Job(Job {
                request,
                upgrade,
                reply,
            }) => {
                let request = cx.with_gc(|gc| gc.alloc_async(request)).into_any();
                let call = if upgrade.is_some() {
                    cx.call(&websocket, &[&request])
                } else {
                    cx.call(&handler, &[&request])
                };
                inflight.push(Box::pin(async move {
                    let result = call.await;
                    Done::Handled {
                        request,
                        upgrade,
                        reply,
                        result,
                    }
                }));
            }
            Event::Done(Done::Handled {
                request,
                upgrade,
                reply,
                result,
            }) => {
                let handled =
                    cx.with_gc(|gc| finish_handler(gc, request, result, upgrade.is_some()));
                match (handled, upgrade) {
                    (Handled::Accept(accept), Some(upgrade)) => {
                        let WsUpgrade {
                            switching,
                            on_upgrade,
                            closer,
                        } = upgrade;
                        if reply.send(switching).is_err() {
                            // The client hung up before the handshake ended.
                            cx.with_gc(|gc| gc.release(accept));
                            continue;
                        }
                        inflight.push(Box::pin(async move {
                            Done::Upgraded {
                                accept,
                                io: on_upgrade.await,
                                closer,
                            }
                        }));
                    }
                    (Handled::Accept(accept), None) => {
                        cx.with_gc(|gc| gc.release(accept));
                        let _ = reply.send(internal_error());
                    }
                    (Handled::Respond(response), _) => {
                        let _ = reply.send(response);
                    }
                }
            }
            Event::Done(Done::Upgraded { accept, io, closer }) => {
                let Ok(io) = io else {
                    cx.with_gc(|gc| gc.release(accept));
                    continue;
                };
                let conn = cx
                    .with_gc(|gc| {
                        let local =
                            UpgradedBindings::instance(gc, UpgradedConn::new(Mutex::new(Some(io))));
                        gc.promote(local)
                    })
                    .into_any();
                let call = cx.call(&run_websocket, &[&conn, &accept]);
                inflight.push(Box::pin(async move {
                    let result = call.await;
                    Done::SocketEnded {
                        roots: [conn, accept],
                        result,
                        closer,
                    }
                }));
            }
            Event::Done(Done::SocketEnded {
                roots,
                result,
                closer,
            }) => {
                // A `WsAccept` owns its socket: once it returns, the socket
                // is closed.
                closer.close();
                cx.with_gc(|gc| {
                    for root in roots {
                        gc.release(root);
                    }
                    match result {
                        Ok(root) | Err(root) => gc.release(root),
                    }
                });
            }
        }
    }
}

type CallResult<'s> = Result<AsyncRoot<'s, Any>, AsyncRoot<'s, Any>>;

enum Event<'s> {
    Job(Job),
    Done(Done<'s>),
}

/// Work of `serve` that finished.
enum Done<'s> {
    /// A `handler` or `websocket` call returned.
    Handled {
        request: AsyncRoot<'s, Any>,
        upgrade: Option<WsUpgrade>,
        reply: oneshot::Sender<HttpResponse<ServerBody>>,
        result: CallResult<'s>,
    },
    /// The connection of an accepted upgrade was handed over, or closed
    /// before it could be.
    Upgraded {
        accept: AsyncRoot<'s, Any>,
        io: hyper::Result<Upgraded>,
        closer: Arc<Closer>,
    },
    /// A `WsAccept` returned.
    SocketEnded {
        roots: [AsyncRoot<'s, Any>; 2],
        result: CallResult<'s>,
        closer: Arc<Closer>,
    },
}

/// What a handler's call came to.
enum Handled<'s> {
    Respond(HttpResponse<ServerBody>),
    /// A `websocket` handler accepted the upgrade with this `WsAccept`.
    Accept(AsyncRoot<'s, Any>),
}

/// Turns what a handler returned into the response to send, and releases the
/// roots of the request.
fn finish_handler<'s>(
    gc: &mut AsyncGc<'s, '_>,
    request: AsyncRoot<'s, Any>,
    result: CallResult<'s>,
    websocket: bool,
) -> Handled<'s> {
    gc.release(request);
    let returned = match result {
        Ok(returned) => returned,
        Err(thrown) => {
            gc.release(thrown);
            return Handled::Respond(internal_error());
        }
    };
    let decoded = Response::downcast(gc.borrow(&returned)).map(|resp| {
        let status = resp.instance_field(0).as_int();
        let headers: Vec<(String, String)> = resp
            .instance_field(1)
            .as_map()
            .map(|map| {
                map.entries()
                    .filter_map(|(k, v)| Some((k.as_str()?.to_owned(), v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let body = ResponseBodyBindings::downcast(resp.instance_field(3))
            .map(baml_native_rt::Ref::rust_arc::<crate::http::_ResponseBody>);
        (status, headers, body)
    });
    let response = match decoded {
        Some((Some(status), headers, Some(body))) => build_response(status, &headers, &body),
        // `websocket` returns `Response | WsAccept`, so anything else is a
        // `WsAccept`.
        None if websocket => return Handled::Accept(returned),
        _ => internal_error(),
    };
    gc.release(returned);
    Handled::Respond(response)
}

// ── Responses ───────────────────────────────────────────────────────────────

pub(crate) type ServerBody = BoxBody<HyperBytes, Box<dyn std::error::Error + Send + Sync>>;

fn full_body(bytes: impl Into<HyperBytes>) -> ServerBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed()
}

fn plain_response(status: StatusCode, message: &str) -> HttpResponse<ServerBody> {
    let mut resp = HttpResponse::new(full_body(message.to_owned()));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        ::http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

fn internal_error() -> HttpResponse<ServerBody> {
    plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
}

/// Builds the hyper response for a BAML `Response`. Framing headers are
/// hyper's to set, so `Content-Length` and `Transfer-Encoding` are dropped.
fn build_response(
    status: i64,
    headers: &[(String, String)],
    body: &crate::http::_ResponseBody,
) -> HttpResponse<ServerBody> {
    let Some(status) = u16::try_from(status)
        .ok()
        .and_then(|s| StatusCode::from_u16(s).ok())
    else {
        return internal_error();
    };
    let mut header_map = ::http::HeaderMap::with_capacity(headers.len());
    for (name, value) in headers {
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) else {
            return internal_error();
        };
        if name == CONTENT_LENGTH || name == TRANSFER_ENCODING || name == CONNECTION {
            continue;
        }
        header_map.append(name, value);
    }
    let body = {
        let mut state = body.state.lock().unwrap_or_else(PoisonError::into_inner);
        match &*state {
            ResponseBodyState::Buffered(bytes) => Some(full_body(bytes.clone())),
            ResponseBodyState::Streaming(chan) => chan
                .take_body()
                .map(|body| body.map_err(|never| match never {}).boxed()),
            ResponseBodyState::Live(_) => {
                // A fetched response, returned as is: stream it through, within
                // the deadline of the request that fetched it.
                match std::mem::replace(&mut *state, ResponseBodyState::Consumed) {
                    ResponseBodyState::Live(incoming) => Some(match body.deadline {
                        None => incoming.map_err(Into::into).boxed(),
                        Some(deadline) => DeadlineBody::new(incoming, deadline).boxed(),
                    }),
                    _ => unreachable!("matched Live above"),
                }
            }
            ResponseBodyState::Consumed => None,
        }
    };
    let Some(body) = body else {
        return internal_error();
    };
    let mut resp = HttpResponse::new(body);
    *resp.status_mut() = status;
    *resp.headers_mut() = header_map;
    resp
}

/// A fetched body forwarded until its request's deadline: once that passes,
/// it stops reading `B` and ends with an error, which aborts the response.
struct DeadlineBody<B> {
    /// `None` once the deadline passed, which drops (and so stops reading)
    /// the upstream body.
    inner: Option<B>,
    deadline: BexSleep,
}

impl<B> DeadlineBody<B> {
    fn new(inner: B, deadline: Instant) -> Self {
        Self {
            inner: Some(inner),
            deadline: sleep_until(deadline),
        }
    }
}

impl<B> Body for DeadlineBody<B>
where
    B: Body<Data = HyperBytes> + Unpin,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    type Data = HyperBytes;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<HyperBytes>, Self::Error>>> {
        let this = self.get_mut();
        let Some(inner) = &mut this.inner else {
            return Poll::Ready(None);
        };
        // The deadline first, so a body that is always ready cannot outrun it.
        if Pin::new(&mut this.deadline).poll(cx).is_ready() {
            this.inner = None;
            return Poll::Ready(Some(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP response body read timed out",
            )
            .into())));
        }
        Pin::new(inner)
            .poll_frame(cx)
            .map(|frame| frame.map(|frame| frame.map_err(Into::into)))
    }

    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().is_none_or(Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.inner
            .as_ref()
            .map_or_else(|| SizeHint::with_exact(0), Body::size_hint)
    }
}

// ── Hand-off between connections and `serve` ────────────────────────────────

/// A request read by a connection, waiting for its handler.
struct Job {
    request: ServerRequest::Owned,
    /// Set for a WebSocket handshake, which goes to the `websocket` handler.
    upgrade: Option<WsUpgrade>,
    reply: oneshot::Sender<HttpResponse<ServerBody>>,
}

/// What accepting a WebSocket handshake needs.
struct WsUpgrade {
    /// The `101 Switching Protocols` answer.
    switching: HttpResponse<ServerBody>,
    /// Resolves to the connection once hyper has sent `switching`.
    on_upgrade: OnUpgrade,
    /// Closes the connection when the socket's `WsAccept` returns.
    closer: Arc<Closer>,
}

/// Closes connections of a serve: an upgraded one when the `WsAccept` of its
/// socket returns, and all of them when the serve ends. Every connection of
/// a serve shares its shutdown `Closer`, so each waits on a [`CloseWatch`] of
/// its own, and closing wakes them all.
struct Closer {
    closed: AtomicBool,
    /// Dropped to close, which completes `on_close`.
    signal: Mutex<Option<oneshot::Sender<()>>>,
    on_close: SharedFuture<oneshot::Receiver<()>>,
}

impl Default for Closer {
    fn default() -> Self {
        let (signal, on_close) = oneshot::channel();
        Self {
            closed: AtomicBool::new(false),
            signal: Mutex::new(Some(signal)),
            on_close: on_close.shared(),
        }
    }
}

impl Closer {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let signal = self
            .signal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(signal);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn watch(&self) -> CloseWatch {
        CloseWatch(self.on_close.clone())
    }
}

/// One waiter on a [`Closer`], with a waker of its own.
struct CloseWatch(SharedFuture<oneshot::Receiver<()>>);

impl CloseWatch {
    /// Whether the closer closed; if not, `cx` is woken when it does.
    fn poll_closed(&mut self, cx: &mut Context<'_>) -> bool {
        self.0.poll_unpin(cx).is_ready()
    }
}

/// A connection of a serve. It holds the connection's slot under the
/// [`ConnLimit`] for as long as it lives, which for an accepted WebSocket is
/// as long as the socket. Once either closer closes, reads end and writes
/// fail, so a WebSocket's driver ends and drops it.
struct ConnIo<S> {
    io: S,
    /// Closed when the WebSocket this connection was upgraded to is done.
    closer: Arc<Closer>,
    /// Closed when the serve ends.
    shutdown: Arc<Closer>,
    on_close: CloseWatch,
    on_shutdown: CloseWatch,
    _permit: ConnPermit,
}

impl<S> ConnIo<S> {
    fn new(io: S, closer: Arc<Closer>, shutdown: Arc<Closer>, permit: ConnPermit) -> Self {
        Self {
            io,
            on_close: closer.watch(),
            on_shutdown: shutdown.watch(),
            closer,
            shutdown,
            _permit: permit,
        }
    }

    fn is_closed(&self) -> bool {
        self.closer.is_closed() || self.shutdown.is_closed()
    }

    /// Turns a `Pending` of the connection into the end of it if a closer
    /// closed; otherwise either closing wakes `cx`.
    fn pending_or_closed<T>(
        &mut self,
        cx: &mut Context<'_>,
        closed: impl FnOnce() -> T,
    ) -> Poll<T> {
        // Both register the waker, so either closing wakes the connection.
        let by_closer = self.on_close.poll_closed(cx);
        let by_shutdown = self.on_shutdown.poll_closed(cx);
        if by_closer || by_shutdown {
            Poll::Ready(closed())
        } else {
            Poll::Pending
        }
    }
}

fn conn_closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the connection was closed")
}

impl<S: HyperRead + Unpin> HyperRead for ConnIo<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.is_closed() {
            // End of stream.
            return Poll::Ready(Ok(()));
        }
        match Pin::new(&mut this.io).poll_read(cx, buf) {
            Poll::Pending => this.pending_or_closed(cx, || Ok(())),
            ready @ Poll::Ready(_) => ready,
        }
    }
}

impl<S: HyperWrite + Unpin> HyperWrite for ConnIo<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.is_closed() {
            return Poll::Ready(Err(conn_closed()));
        }
        match Pin::new(&mut this.io).poll_write(cx, buf) {
            Poll::Pending => this.pending_or_closed(cx, || Err(conn_closed())),
            ready @ Poll::Ready(_) => ready,
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.is_closed() {
            return Poll::Ready(Err(conn_closed()));
        }
        match Pin::new(&mut this.io).poll_flush(cx) {
            Poll::Pending => this.pending_or_closed(cx, || Err(conn_closed())),
            ready @ Poll::Ready(_) => ready,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.is_closed() {
            return Poll::Ready(Err(conn_closed()));
        }
        match Pin::new(&mut this.io).poll_write_vectored(cx, bufs) {
            Poll::Pending => this.pending_or_closed(cx, || Err(conn_closed())),
            ready @ Poll::Ready(_) => ready,
        }
    }
}

// ── Accepting connections ───────────────────────────────────────────────────

/// The connections of a serve, so ending it cancels them.
#[derive(Default)]
struct ConnSet {
    next_id: AtomicU64,
    tasks: Mutex<HashMap<u64, NativeTaskHandle>>,
    closed: AtomicBool,
}

impl ConnSet {
    fn cancel_all(&self) {
        self.closed.store(true, Ordering::Release);
        let tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        for task in tasks.values() {
            task.cancel();
        }
    }
}

/// Removes a connection from its [`ConnSet`] when it ends.
struct ConnEntry {
    set: Arc<ConnSet>,
    id: u64,
}

impl Drop for ConnEntry {
    fn drop(&mut self) {
        let task = self
            .set
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        drop(task);
    }
}

/// Ends a serve's native tasks, and closes its connections, upgraded ones
/// included, when the serve ends.
struct ServeTasks {
    accept: NativeTaskHandle,
    conns: Arc<ConnSet>,
    shutdown: Arc<Closer>,
}

impl Drop for ServeTasks {
    fn drop(&mut self) {
        self.accept.cancel();
        self.conns.cancel_all();
        self.shutdown.close();
    }
}

/// Bounds the connections served at once.
struct ConnLimit {
    max: usize,
    inner: Mutex<(usize, Option<Waker>)>,
}

impl ConnLimit {
    const fn new(max: usize) -> Self {
        Self {
            max,
            inner: Mutex::new((0, None)),
        }
    }

    async fn acquire(self: &Arc<Self>) -> ConnPermit {
        poll_fn(|cx| {
            let mut s = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if s.0 < self.max {
                s.0 += 1;
                Poll::Ready(ConnPermit(Arc::clone(self)))
            } else {
                s.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }
}

/// A connection's slot under the [`ConnLimit`], freed on drop.
struct ConnPermit(Arc<ConnLimit>);

impl Drop for ConnPermit {
    fn drop(&mut self) {
        let waker = {
            let mut s = self.0.inner.lock().unwrap_or_else(PoisonError::into_inner);
            s.0 -= 1;
            s.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

async fn accept_loop(
    listener: Arc<AsyncTcpListener>,
    config: Arc<ConnConfig>,
    jobs: mpsc::UnboundedSender<Job>,
    conns: Arc<ConnSet>,
    limit: Arc<ConnLimit>,
    shutdown: Arc<Closer>,
) {
    loop {
        // At the cap, wait here: new connections queue in the kernel backlog.
        let permit = limit.acquire().await;
        let Ok((tcp, _peer)) = listener.accept().await else {
            // Out of descriptors, or a connection reset before it was
            // accepted: back off briefly instead of spinning.
            drop(permit);
            sleep(Duration::from_millis(10)).await;
            continue;
        };
        let id = conns.next_id.fetch_add(1, Ordering::Relaxed);
        let entry = ConnEntry {
            set: Arc::clone(&conns),
            id,
        };
        // Spawn and register under the lock: the connection's `ConnEntry`
        // takes the same lock to unregister, so it cannot finish before it is
        // registered. Spawning only queues the task, so this cannot deadlock.
        let mut tasks = conns.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        if conns.closed.load(Ordering::Acquire) {
            return;
        }
        let task = spawn_native(run_connection(
            tcp,
            Arc::clone(&config),
            jobs.clone(),
            permit,
            Arc::clone(&shutdown),
            entry,
        ));
        tasks.insert(id, task);
    }
}

async fn run_connection(
    tcp: AsyncTcpStream,
    config: Arc<ConnConfig>,
    jobs: mpsc::UnboundedSender<Job>,
    permit: ConnPermit,
    shutdown: Arc<Closer>,
    _entry: ConnEntry,
) {
    let closer = Arc::new(Closer::default());
    let Some(tls) = &config.tls else {
        let io = ConnIo::new(tcp, Arc::clone(&closer), shutdown, permit);
        serve_io(io, &config, jobs, closer).await;
        return;
    };
    // ALPN offers only the versions the serve allows, and the HTTP builder
    // serves only those, so the negotiated protocol needs no checking here.
    let accept = TlsStream::accept(tcp, Arc::clone(tls));
    let stream = match config.tls_handshake_timeout {
        Some(limit) => match timeout(limit, accept).await {
            Ok(Ok(stream)) => stream,
            _ => return,
        },
        None => match accept.await {
            Ok(stream) => stream,
            Err(_) => return,
        },
    };
    let io = ConnIo::new(stream, Arc::clone(&closer), shutdown, permit);
    serve_io(io, &config, jobs, closer).await;
}

async fn serve_io<S>(
    io: S,
    config: &ConnConfig,
    jobs: mpsc::UnboundedSender<Job>,
    closer: Arc<Closer>,
) where
    S: HyperRead + HyperWrite + Unpin + Send + 'static,
{
    let max_body_size = config.max_body_size;
    let dispatched = Arc::new(AtomicBool::new(false));
    let first_request = Arc::clone(&dispatched);
    let service = service_fn(move |req: HttpRequest<Incoming>| {
        first_request.store(true, Ordering::Release);
        let jobs = jobs.clone();
        let closer = Arc::clone(&closer);
        async move {
            Ok::<_, std::convert::Infallible>(
                handle_request(req, max_body_size, &jobs, closer).await,
            )
        }
    });
    // Errors end only this connection: a client that hung up, a malformed
    // request, or a header read timeout.
    match &config.http {
        HttpBuilder::Auto(builder) => {
            let conn = builder.serve_connection_with_upgrades(io, service);
            match config.header_read_timeout {
                // hyper-util reads the first bytes, to tell HTTP/2 from
                // HTTP/1, with no timer, and HTTP/1's header timeout starts
                // only after that. So the first request must arrive within
                // `header_read_timeout`, or the connection is dropped.
                Some(limit) => {
                    let _ = FirstRequestDeadline::new(conn, dispatched, limit).await;
                }
                None => {
                    let _ = conn.await;
                }
            }
        }
        HttpBuilder::Http1(builder) => {
            let _ = builder.serve_connection(io, service).with_upgrades().await;
        }
        HttpBuilder::Http2(builder) => {
            let _ = builder.serve_connection(io, service).await;
        }
    }
}

/// Runs `conn`, or gives up on it (`None`) if `dispatched` is not set within
/// a time limit.
struct FirstRequestDeadline<F> {
    conn: Pin<Box<F>>,
    dispatched: Arc<AtomicBool>,
    /// `None` once the first request was dispatched in time.
    deadline: Option<BexSleep>,
}

impl<F> FirstRequestDeadline<F> {
    fn new(conn: F, dispatched: Arc<AtomicBool>, limit: Duration) -> Self {
        Self {
            conn: Box::pin(conn),
            dispatched,
            deadline: Some(sleep(limit)),
        }
    }
}

impl<F: Future> Future for FirstRequestDeadline<F> {
    type Output = Option<F::Output>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Poll::Ready(result) = this.conn.as_mut().poll(cx) {
            return Poll::Ready(Some(result));
        }
        if let Some(deadline) = &mut this.deadline
            && Pin::new(deadline).poll(cx).is_ready()
        {
            if !this.dispatched.load(Ordering::Acquire) {
                return Poll::Ready(None);
            }
            this.deadline = None;
        }
        Poll::Pending
    }
}

async fn handle_request(
    mut req: HttpRequest<Incoming>,
    max_body_size: usize,
    jobs: &mpsc::UnboundedSender<Job>,
    closer: Arc<Closer>,
) -> HttpResponse<ServerBody> {
    let upgrade = websocket_handshake(&req).map(|switching| WsUpgrade {
        switching,
        on_upgrade: hyper::upgrade::on(&mut req),
        closer,
    });
    let (parts, body) = req.into_parts();
    let body = match Limited::new(body, max_body_size).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(e) if e.is::<http_body_util::LengthLimitError>() => {
            return plain_response(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large");
        }
        Err(_) => return plain_response(StatusCode::BAD_REQUEST, "Bad Request"),
    };
    let mut headers = crate::collect_response_headers(
        parts
            .headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.to_str().unwrap_or(""))),
    );
    // HTTP/2 carries the authority in the request line, not a `host` header.
    if !headers.iter().any(|(k, _)| k == HOST.as_str())
        && let Some(authority) = parts.uri.authority()
    {
        headers.push((HOST.as_str().to_owned(), authority.to_string()));
    }
    let url = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.to_string(), ToString::to_string);
    let (reply, response) = oneshot::channel();
    let job = Job {
        request: ServerRequest::Owned {
            method: parts.method.to_string(),
            url,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        },
        upgrade,
        reply,
    };
    if jobs.unbounded_send(job).is_err() {
        return plain_response(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
    }
    // `serve` ended (or its handler's response was dropped) before answering.
    response.await.unwrap_or_else(|_| internal_error())
}

/// The `101 Switching Protocols` answer to `req` if it is a complete RFC 6455
/// opening handshake over HTTP/1.1; tungstenite checks the rest of the
/// request and derives `Sec-WebSocket-Accept`.
fn websocket_handshake<B>(req: &HttpRequest<B>) -> Option<HttpResponse<ServerBody>> {
    if req.version() != Version::HTTP_11 || !valid_websocket_key(req) {
        return None;
    }
    tungstenite::handshake::server::create_response_with_body(req, || full_body(HyperBytes::new()))
        .ok()
}

/// Whether `req` has the one `Sec-WebSocket-Key` RFC 6455 requires: 16 bytes
/// in base64. tungstenite takes any key.
fn valid_websocket_key<B>(req: &HttpRequest<B>) -> bool {
    let mut keys = req.headers().get_all(SEC_WEBSOCKET_KEY).iter();
    match (keys.next(), keys.next()) {
        (Some(key), None) => base64::engine::general_purpose::STANDARD
            .decode(key.as_bytes())
            .is_ok_and(|key| key.len() == 16),
        _ => false,
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::items_after_statements, unsafe_code)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        future::Future,
        io::Read as _,
        net::SocketAddr,
        ptr,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};
    use futures::task::{ArcWake, waker};
    use http_body_util::StreamBody;

    use super::*;

    // A copy of `native.rs`'s test harness, whose helpers are private to it.
    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    fn run_on_bex_scheduler<F, T>(workers: usize, fut: F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let _guard = TEST_SCHED_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = bex2_netpoll::BexNetPoller::global();

        let done = Arc::new(Mutex::new(None::<T>));
        let done_bg = Arc::clone(&done);
        let stop_root = Arc::new(AtomicBool::new(false));
        let stop_root_bg = Arc::clone(&stop_root);

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), workers);
        let mut main_worker = OSWorker::new(Arc::clone(&rt));

        let _handle = sched.spawn_native_future(async move {
            let _stop = StopOnDrop(stop_root_bg);
            let val = fut.await;
            *done_bg.lock().unwrap() = Some(val);
        });

        STOP_FLAG_PTR.store(Arc::as_ptr(&stop_root) as usize, Ordering::Release);

        unsafe extern "C" fn wait_root(
            mut worker: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            let flag = unsafe { &*(STOP_FLAG_PTR.load(Ordering::Acquire) as *const AtomicBool) };
            while !flag.load(Ordering::Acquire) {
                worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
            }
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            worker
        }

        let _ = unsafe { sched.run_rust_root_task(&mut main_worker, wait_root, ptr::null(), 0) };

        done.lock()
            .unwrap()
            .take()
            .expect("future panicked or exited without storing result")
    }

    // ── DeadlineBody ────────────────────────────────────────────────────────

    type TestFrame = Result<Frame<HyperBytes>, std::convert::Infallible>;

    #[test]
    fn deadline_body_forwards_frames_before_its_deadline() {
        run_on_bex_scheduler(2, async {
            let frames =
                futures::stream::iter([TestFrame::Ok(Frame::data(HyperBytes::from_static(b"hi")))]);
            let deadline = Instant::now() + Duration::from_secs(60);
            let collected = DeadlineBody::new(StreamBody::new(frames), deadline)
                .collect()
                .await
                .expect("within the deadline");
            assert_eq!(&collected.to_bytes()[..], b"hi");
        });
    }

    #[test]
    fn deadline_body_ends_with_an_error_at_its_deadline() {
        run_on_bex_scheduler(2, async {
            // An upstream that never sends.
            let silent = StreamBody::new(futures::stream::pending::<TestFrame>());
            let mut body = DeadlineBody::new(silent, Instant::now() + Duration::from_millis(100));
            let err = body.frame().await.expect("an error frame").unwrap_err();
            assert!(err.to_string().contains("timed out"), "{err}");
            assert!(body.frame().await.is_none(), "ends after the error");
            assert!(body.inner.is_none(), "stops reading upstream");

            // An upstream that is always ready cannot outrun the deadline.
            let endless = StreamBody::new(futures::stream::repeat_with(|| {
                TestFrame::Ok(Frame::data(HyperBytes::from_static(b"x")))
            }));
            let mut body = DeadlineBody::new(endless, Instant::now());
            assert!(body.frame().await.expect("a frame").is_err());
        });
    }

    // ── Closer ──────────────────────────────────────────────────────────────

    #[derive(Default)]
    struct CountWakes(AtomicUsize);

    impl ArcWake for CountWakes {
        fn wake_by_ref(arc_self: &Arc<Self>) {
            arc_self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn closing_wakes_every_watcher() {
        let closer = Closer::default();
        let counts: Vec<Arc<CountWakes>> = (0..3).map(|_| Arc::default()).collect();
        let mut watches: Vec<CloseWatch> = counts.iter().map(|_| closer.watch()).collect();
        for (watch, count) in watches.iter_mut().zip(&counts) {
            let waker = waker(Arc::clone(count));
            assert!(!watch.poll_closed(&mut Context::from_waker(&waker)));
        }
        assert!(!closer.is_closed());

        closer.close();
        assert!(closer.is_closed());
        for (watch, count) in watches.iter_mut().zip(&counts) {
            assert_eq!(count.0.load(Ordering::SeqCst), 1, "every watcher is woken");
            let waker = waker(Arc::clone(count));
            assert!(watch.poll_closed(&mut Context::from_waker(&waker)));
        }
        // A watch taken after closing sees it at once.
        let waker = futures::task::noop_waker();
        assert!(closer.watch().poll_closed(&mut Context::from_waker(&waker)));
    }

    // ── Accept loop ─────────────────────────────────────────────────────────

    /// No connection registered, and only the accept loop's permit held.
    const IDLE: (usize, usize) = (0, 1);

    struct TestServer {
        addr: SocketAddr,
        conns: Arc<ConnSet>,
        limit: Arc<ConnLimit>,
        _jobs: mpsc::UnboundedReceiver<Job>,
        _tasks: ServeTasks,
    }

    impl TestServer {
        async fn start(
            allow_http1: bool,
            allow_http2: bool,
            header_read_timeout: Option<Duration>,
        ) -> Self {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let config = Arc::new(ConnConfig {
                tls: None,
                tls_handshake_timeout: None,
                http: HttpBuilder::new(allow_http1, allow_http2, header_read_timeout),
                max_body_size: 1024,
                header_read_timeout,
            });
            let (job_tx, jobs) = mpsc::unbounded();
            let conns = Arc::new(ConnSet::default());
            let limit = Arc::new(ConnLimit::new(8));
            let shutdown = Arc::new(Closer::default());
            let accept = spawn_native(accept_loop(
                Arc::new(listener),
                config,
                job_tx,
                Arc::clone(&conns),
                Arc::clone(&limit),
                Arc::clone(&shutdown),
            ));
            Self {
                addr,
                limit,
                _jobs: jobs,
                _tasks: ServeTasks {
                    accept,
                    conns: Arc::clone(&conns),
                    shutdown,
                },
                conns,
            }
        }

        fn open_connections(&self) -> (usize, usize) {
            let registered = self
                .conns
                .tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len();
            let permits = self
                .limit
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            (registered, permits)
        }

        /// Waits up to `limit` for every connection to end. The accept loop,
        /// waiting for the next connection, holds one permit.
        async fn settle(&self, limit: Duration) -> (usize, usize) {
            let start = Instant::now();
            loop {
                let open = self.open_connections();
                if open == IDLE || start.elapsed() > limit {
                    return open;
                }
                sleep(Duration::from_millis(10)).await;
            }
        }
    }

    #[test]
    fn finished_connections_leave_the_registry() {
        let open = run_on_bex_scheduler(2, async {
            let server = TestServer::start(true, false, None).await;
            // Each connects and hangs up at once, so each connection ends as
            // soon as it starts.
            for _ in 0..32 {
                drop(std::net::TcpStream::connect(server.addr).unwrap());
            }
            // Wait until all were accepted, then until they are gone.
            sleep(Duration::from_millis(100)).await;
            server.settle(Duration::from_secs(5)).await
        });
        assert_eq!(open, IDLE, "(registered tasks, held permits)");
    }

    #[test]
    fn auto_mode_drops_a_client_that_sends_nothing() {
        let (read, elapsed, open) = run_on_bex_scheduler(2, async {
            let server = TestServer::start(true, true, Some(Duration::from_millis(200))).await;
            let addr = server.addr;
            let (tx, rx) = oneshot::channel();
            std::thread::spawn(move || {
                let mut client = std::net::TcpStream::connect(addr).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let start = Instant::now();
                let read = client.read(&mut [0; 1]).map_err(|e| e.kind());
                let _ = tx.send((read, start.elapsed()));
            });
            let (read, elapsed) = rx.await.unwrap();
            let open = server.settle(Duration::from_secs(1)).await;
            (read, elapsed, open)
        });
        // The server closed the connection: end of stream, or a reset.
        assert!(
            matches!(read, Ok(0) | Err(io::ErrorKind::ConnectionReset)),
            "{read:?}"
        );
        assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
        assert_eq!(open, IDLE, "(registered tasks, held permits)");
    }

    // ── WebSocket handshakes ────────────────────────────────────────────────

    fn handshake_request(key: Option<&str>) -> HttpRequest<()> {
        let mut req = HttpRequest::builder()
            .method("GET")
            .uri("/ws")
            .version(Version::HTTP_11)
            .header(HOST, "localhost")
            .header(CONNECTION, "Upgrade")
            .header(::http::header::UPGRADE, "websocket")
            .header(::http::header::SEC_WEBSOCKET_VERSION, "13");
        if let Some(key) = key {
            req = req.header(SEC_WEBSOCKET_KEY, key);
        }
        req.body(()).unwrap()
    }

    #[test]
    fn websocket_handshake_needs_a_16_byte_base64_key() {
        // The example key of RFC 6455.
        let ok = websocket_handshake(&handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ==")))
            .expect("a valid handshake");
        assert_eq!(ok.status(), StatusCode::SWITCHING_PROTOCOLS);
        assert_eq!(
            ok.headers()["sec-websocket-accept"],
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        for key in [
            None,
            Some(""),
            Some("not base64!!"),
            Some("AAAA"),                             // 3 bytes
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"), // 24 bytes
        ] {
            assert!(
                websocket_handshake(&handshake_request(key)).is_none(),
                "{key:?}"
            );
        }

        let mut two_keys = handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ=="));
        two_keys.headers_mut().append(
            SEC_WEBSOCKET_KEY,
            HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
        );
        assert!(websocket_handshake(&two_keys).is_none());
    }
}
