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
    task::{Context, Poll},
    time::{Duration, Instant},
};

use ::http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request as HttpRequest, Response as HttpResponse,
    StatusCode, Version,
    header::{CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE},
};
use baml_native_rt::{Any, AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Func, Shared, Str};
use base64::Engine as _;
use bex2_async_io::{
    AsyncTcpListener, AsyncTcpStream, BexHyperExecutor, BexHyperTimer, NativeTaskHandle, TlsStream,
    sleep, spawn_native, timeout,
};
use bytes::Bytes as HyperBytes;
use futures::{
    StreamExt as _,
    channel::{mpsc, oneshot},
    future::{self, BoxFuture, Either},
    stream::FuturesUnordered,
};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::BoxBody};
use hyper::{
    body::{Frame, Incoming},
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
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};
use tungstenite::handshake::derive_accept_key;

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
/// `UpgradedConn`. This struct only names the class for the generated glue.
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
    allow_http1: bool,
    allow_http2: bool,
    max_body_size: usize,
    header_read_timeout: Option<Duration>,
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
        // Clamped to the semaphore's ceiling. Zero is an error: it can serve
        // nothing, and raising it to one would hide the mistake.
        Ok(n) if n > 0 => n.min(Semaphore::MAX_PERMITS),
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
        allow_http1,
        allow_http2,
        max_body_size,
        header_read_timeout,
    });
    let (job_tx, mut jobs) = mpsc::unbounded();
    let conns = Arc::new(ConnSet::default());
    let shutdown = CancellationToken::new();
    let _tasks = ServeTasks {
        accept: spawn_native(accept_loop(
            Arc::clone(&inner.listener),
            config,
            job_tx,
            Arc::clone(&conns),
            Arc::new(Semaphore::new(max_connections)),
            shutdown.clone(),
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
                permit,
            }) => {
                if reply.is_canceled() {
                    continue; // The client hung up before its handler started.
                }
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
                        permit,
                        result,
                    }
                }));
            }
            Event::Done(Done::Handled {
                request,
                upgrade,
                reply,
                permit,
                result,
            }) => {
                let handled =
                    cx.with_gc(|gc| finish_handler(gc, request, result, upgrade.is_some()));
                match (handled, upgrade) {
                    (Handled::Accept(accept), Some(upgrade)) => {
                        let WsUpgrade {
                            key,
                            on_upgrade,
                            closer,
                        } = upgrade;
                        if reply.send(ready(switching_protocols(&key))).is_err() {
                            // The client hung up before the handshake ended.
                            cx.with_gc(|gc| gc.release(accept));
                            continue;
                        }
                        inflight.push(Box::pin(async move {
                            Done::Upgraded {
                                accept,
                                io: on_upgrade.await,
                                closer,
                                permit,
                            }
                        }));
                    }
                    (Handled::Accept(accept), None) => {
                        cx.with_gc(|gc| gc.release(accept));
                        let _ = reply.send(ready(internal_error()));
                    }
                    (Handled::Respond(response), _) => {
                        let _ = reply.send(response);
                    }
                }
            }
            Event::Done(Done::Upgraded {
                accept,
                io,
                closer,
                permit,
            }) => {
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
                        permit,
                    }
                }));
            }
            Event::Done(Done::SocketEnded {
                roots,
                result,
                closer,
                permit,
            }) => {
                // A `WsAccept` owns its socket: once it returns, the socket
                // is closed. Its slot is free once the connection, which
                // shares it, is gone too.
                closer.cancel();
                drop(permit);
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
        reply: oneshot::Sender<Reply>,
        permit: ConnPermit,
        result: CallResult<'s>,
    },
    /// The connection of an accepted upgrade was handed over, or closed
    /// before it could be.
    Upgraded {
        accept: AsyncRoot<'s, Any>,
        io: hyper::Result<Upgraded>,
        closer: CancellationToken,
        permit: ConnPermit,
    },
    /// A `WsAccept` returned.
    SocketEnded {
        roots: [AsyncRoot<'s, Any>; 2],
        result: CallResult<'s>,
        closer: CancellationToken,
        permit: ConnPermit,
    },
}

/// What a handler's call came to.
enum Handled<'s> {
    Respond(Reply),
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
            return Handled::Respond(ready(internal_error()));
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
        _ => ready(internal_error()),
    };
    gc.release(returned);
    Handled::Respond(response)
}

// ── Responses ───────────────────────────────────────────────────────────────

pub(crate) type ServerBody = BoxBody<HyperBytes, Box<dyn std::error::Error + Send + Sync>>;

/// A handler's response on its way back to its connection.
type Reply = HttpResponse<ReplyBody>;

enum ReplyBody {
    Ready(ServerBody),
    /// A fetched response's body. Its connection reads it whole, within the
    /// deadline of the request that fetched it, before answering, as the
    /// VM's `wire_response` does.
    Fetched {
        state: Arc<Mutex<ResponseBodyState>>,
        deadline: Option<Instant>,
    },
}

fn ready(response: HttpResponse<ServerBody>) -> Reply {
    response.map(ReplyBody::Ready)
}

fn full_body(bytes: impl Into<HyperBytes>) -> ServerBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed()
}

/// The chunked body of a `Response.new_streaming`, drained as the handler
/// writes it, as in the VM's `wire_response`.
pub(crate) fn streaming_body(chunks: tokio::sync::mpsc::Receiver<HyperBytes>) -> ServerBody {
    let frames = futures::stream::unfold(chunks, |mut chunks| async move {
        chunks.recv().await.map(|chunk| {
            (
                Ok::<_, std::convert::Infallible>(Frame::data(chunk)),
                chunks,
            )
        })
    });
    StreamBody::new(frames)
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

/// Response headers a handler must not set, because hyper owns message framing
/// or because they are hop-by-hop (RFC 9110 §7.6.1) and must not be forwarded.
/// The same list as the VM's `is_reserved_response_header`.
fn is_reserved_response_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "content-length"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "upgrade"
            | "te"
            | "trailer"
            | "proxy-authenticate"
            | "proxy-authorization"
    )
}

/// Builds the response for a BAML `Response`: a status outside 100..=599, or
/// more headers than a `HeaderMap` holds, is a 500, and a header that is not
/// valid HTTP or is reserved (see `is_reserved_response_header`) is skipped.
fn build_response(
    status: i64,
    headers: &[(String, String)],
    body: &crate::http::_ResponseBody,
) -> Reply {
    let Some(status) = u16::try_from(status)
        .ok()
        .filter(|s| (100..=599).contains(s))
        .and_then(|s| StatusCode::from_u16(s).ok())
    else {
        return ready(internal_error());
    };
    let mut header_map = ::http::HeaderMap::new();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) && !is_reserved_response_header(&name)
            && header_map.try_append(name, value).is_err()
        {
            return ready(internal_error());
        }
    }
    let body = {
        let mut state = body.state.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *state {
            ResponseBodyState::Buffered(bytes) => Some(ReplyBody::Ready(full_body(bytes.clone()))),
            // A streaming body is served once; a second serve is a 500, as
            // in the VM.
            ResponseBodyState::Streaming(stream) => stream
                .receiver
                .take()
                .map(|chunks| ReplyBody::Ready(streaming_body(chunks))),
            ResponseBodyState::Live(_) | ResponseBodyState::Host(_) => Some(ReplyBody::Fetched {
                state: Arc::clone(&body.state),
                deadline: body.deadline,
            }),
            ResponseBodyState::Consumed => None,
        }
    };
    let Some(body) = body else {
        return ready(internal_error());
    };
    let mut resp = HttpResponse::new(body);
    *resp.status_mut() = status;
    *resp.headers_mut() = header_map;
    resp
}

// ── Hand-off between connections and `serve` ────────────────────────────────

/// A request read by a connection, waiting for its handler.
struct Job {
    request: ServerRequest::Owned,
    /// Set for a WebSocket handshake, which goes to the `websocket` handler.
    upgrade: Option<WsUpgrade>,
    reply: oneshot::Sender<Reply>,
    /// Held until the handler returns, so a client that hangs up does not free
    /// its slot while its handler still runs.
    permit: ConnPermit,
}

/// What accepting a WebSocket handshake needs.
struct WsUpgrade {
    /// The client's `Sec-WebSocket-Key`.
    key: HeaderValue,
    /// Resolves to the connection once hyper has sent the `101`.
    on_upgrade: OnUpgrade,
    /// Closes the connection when the socket's `WsAccept` returns.
    closer: CancellationToken,
}

/// A connection's `max_connections` slot. The connection itself holds it,
/// across a WebSocket upgrade too, and so does every handler running for it:
/// the slot is free once the socket is closed and they have all returned.
type ConnPermit = Arc<OwnedSemaphorePermit>;

/// A connection of a serve. Once `closed` is cancelled, reads end and writes
/// fail, so the driver of a WebSocket upgraded from it ends. The VM drops a
/// socket's task instead; here `baml.ws` owns the socket, so its connection
/// is what ends.
struct ConnIo<S> {
    io: S,
    /// Resolves when the WebSocket this connection was upgraded to is done,
    /// or, as a child of the serve's token, when the serve ends.
    closed: Pin<Box<WaitForCancellationFutureOwned>>,
    _permit: ConnPermit,
}

impl<S> ConnIo<S> {
    fn new(io: S, closed: CancellationToken, permit: ConnPermit) -> Self {
        Self {
            io,
            closed: Box::pin(closed.cancelled_owned()),
            _permit: permit,
        }
    }

    /// Whether the connection was closed; if not, closing it wakes `cx`.
    /// Every operation asks first, even one that would not wait, so a task
    /// that last touched the connection with a flush is woken as well.
    fn poll_closed(&mut self, cx: &mut Context<'_>) -> bool {
        self.closed.as_mut().poll(cx).is_ready()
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
        if this.poll_closed(cx) {
            // End of stream.
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.io).poll_read(cx, buf)
    }
}

impl<S: HyperWrite + Unpin> HyperWrite for ConnIo<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.poll_closed(cx) {
            return Poll::Ready(Err(conn_closed()));
        }
        Pin::new(&mut this.io).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.poll_closed(cx) {
            return Poll::Ready(Err(conn_closed()));
        }
        Pin::new(&mut this.io).poll_flush(cx)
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
        if this.poll_closed(cx) {
            return Poll::Ready(Err(conn_closed()));
        }
        Pin::new(&mut this.io).poll_write_vectored(cx, bufs)
    }
}

// ── Accepting connections ───────────────────────────────────────────────────

/// The connection tasks of a serve, cancelled when it ends: what the VM's
/// serve keeps in a `JoinSet`, which needs a tokio runtime.
#[derive(Default)]
struct ConnSet {
    next_id: AtomicU64,
    tasks: Mutex<HashMap<u64, NativeTaskHandle>>,
}

impl ConnSet {
    fn cancel_all(&self) {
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
    shutdown: CancellationToken,
}

impl Drop for ServeTasks {
    fn drop(&mut self) {
        self.accept.cancel();
        // Before `cancel_all`, so the accept loop registers no connection
        // after it.
        self.shutdown.cancel();
        self.conns.cancel_all();
    }
}

/// The longest the accept loop backs off after an accept error, as in the
/// VM's serve. The backoff starts at a millisecond and doubles.
const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

async fn accept_loop(
    listener: Arc<AsyncTcpListener>,
    config: Arc<ConnConfig>,
    jobs: mpsc::UnboundedSender<Job>,
    conns: Arc<ConnSet>,
    limit: Arc<Semaphore>,
    shutdown: CancellationToken,
) {
    let mut backoff = Duration::ZERO;
    loop {
        let tcp = match listener.accept().await {
            Ok((tcp, _peer)) => {
                backoff = Duration::ZERO;
                tcp
            }
            Err(_) => {
                // Out of descriptors, or a connection reset before it was
                // accepted: back off instead of spinning, then retry.
                backoff = (backoff * 2).clamp(Duration::from_millis(1), MAX_ACCEPT_BACKOFF);
                sleep(backoff).await;
                continue;
            }
        };
        // At the cap the accepted socket waits here, and the kernel backlog
        // holds the rest.
        let Ok(permit) = Arc::clone(&limit).acquire_owned().await else {
            return; // Never closed.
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
        if shutdown.is_cancelled() {
            return;
        }
        let task = spawn_native(run_connection(
            tcp,
            Arc::clone(&config),
            jobs.clone(),
            permit,
            shutdown.child_token(),
            entry,
        ));
        tasks.insert(id, task);
    }
}

async fn run_connection(
    tcp: AsyncTcpStream,
    config: Arc<ConnConfig>,
    jobs: mpsc::UnboundedSender<Job>,
    permit: OwnedSemaphorePermit,
    closer: CancellationToken,
    _entry: ConnEntry,
) {
    let permit: ConnPermit = Arc::new(permit);
    let Some(tls) = &config.tls else {
        serve_connection(
            ConnIo::new(tcp, closer.clone(), Arc::clone(&permit)),
            &config,
            jobs,
            closer,
            permit,
        )
        .await;
        return;
    };
    // ALPN offers only the versions the serve allows, and `serve_connection`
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
    serve_connection(
        ConnIo::new(stream, closer.clone(), Arc::clone(&permit)),
        &config,
        jobs,
        closer,
        permit,
    )
    .await;
}

/// Serves one connection with the versions the serve allows, as the VM's
/// `serve_connection` does: both → hyper-util's auto builder picks one (ALPN
/// for TLS, the HTTP/2 preface for cleartext); otherwise that version alone.
/// The HTTP/1 paths serve upgrades; hyper-util ignores `http1_only` when it
/// does, so HTTP/1 alone is hyper's own HTTP/1 server. Errors end only this
/// connection: a client that hung up, a malformed request, or a timeout.
async fn serve_connection<S>(
    io: S,
    config: &ConnConfig,
    jobs: mpsc::UnboundedSender<Job>,
    closer: CancellationToken,
    permit: ConnPermit,
) where
    S: HyperRead + HyperWrite + Unpin + Send + 'static,
{
    let max_body_size = config.max_body_size;
    let dispatched = Arc::new(AtomicBool::new(false));
    let first_request = Arc::clone(&dispatched);
    let service = service_fn(move |req: HttpRequest<Incoming>| {
        first_request.store(true, Ordering::Release);
        let jobs = jobs.clone();
        let closer = closer.clone();
        let permit = Arc::clone(&permit);
        async move {
            Ok::<_, std::convert::Infallible>(
                handle_request(req, max_body_size, &jobs, closer, permit).await,
            )
        }
    });
    if config.allow_http1 && config.allow_http2 {
        let mut builder = auto::Builder::new(BexHyperExecutor::new());
        builder
            .http1()
            .timer(BexHyperTimer::new())
            .header_read_timeout(config.header_read_timeout);
        builder.http2().timer(BexHyperTimer::new());
        let conn = builder.serve_connection_with_upgrades(io, service);
        match config.header_read_timeout {
            // hyper-util reads the bytes that tell HTTP/2 from HTTP/1 with
            // no timer, and HTTP/1's header timeout starts only after them.
            // So a connection that has not sent a request by the time
            // `header_read_timeout` passes is dropped. The timer is polled
            // first, so a request that arrives late is not served even if it
            // is readable by the time this task runs.
            Some(limit) => {
                let raced = future::select(Box::pin(sleep(limit)), Box::pin(conn)).await;
                if let Either::Left(((), conn)) = raced
                    && dispatched.load(Ordering::Acquire)
                {
                    let _ = conn.await;
                }
            }
            None => {
                let _ = conn.await;
            }
        }
    } else if config.allow_http1 {
        let mut builder = http1::Builder::new();
        builder
            .timer(BexHyperTimer::new())
            .header_read_timeout(config.header_read_timeout);
        let _ = builder.serve_connection(io, service).with_upgrades().await;
    } else if config.allow_http2 {
        let mut builder = http2::Builder::new(BexHyperExecutor::new());
        builder.timer(BexHyperTimer::new());
        let _ = builder.serve_connection(io, service).await;
    }
}

/// Folds hyper's headers into `ServerRequest.headers`, as the VM's
/// `collect_headers` does: repeated values are joined with ", " (RFC 7230
/// §3.2.2), except `Cookie`, which joins with "; " (RFC 6265 §5.4).
fn collect_headers(headers: &::http::HeaderMap) -> Vec<(String, String)> {
    let mut collected: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        let sep = if name == ::http::header::COOKIE {
            "; "
        } else {
            ", "
        };
        if let Some((_, existing)) = collected.iter_mut().find(|(n, _)| n == name.as_str()) {
            existing.push_str(sep);
            existing.push_str(&value);
        } else {
            collected.push((name.as_str().to_owned(), value.into_owned()));
        }
    }
    collected
}

async fn handle_request(
    mut req: HttpRequest<Incoming>,
    max_body_size: usize,
    jobs: &mpsc::UnboundedSender<Job>,
    closer: CancellationToken,
    permit: ConnPermit,
) -> HttpResponse<ServerBody> {
    let upgrade = websocket_key(&req).map(|key| WsUpgrade {
        key,
        on_upgrade: hyper::upgrade::on(&mut req),
        closer,
    });
    let (parts, body) = req.into_parts();
    // A handshake carries no body (RFC 6455 §4.1), and reading one would
    // consume the stream the upgrade needs, so, as in the VM, none is read.
    let body = if upgrade.is_some() {
        HyperBytes::new()
    } else {
        match Limited::new(body, max_body_size).collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(e) if e.is::<http_body_util::LengthLimitError>() => {
                return plain_response(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large");
            }
            Err(_) => return plain_response(StatusCode::BAD_REQUEST, "Bad Request"),
        }
    };
    let headers = collect_headers(&parts.headers);
    let url = parts.uri.to_string();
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
        permit,
    };
    if jobs.unbounded_send(job).is_err() {
        return plain_response(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
    }
    // `serve` ended (or its handler's response was dropped) before answering.
    let Ok(response) = response.await else {
        return internal_error();
    };
    let (parts, body) = response.into_parts();
    let body = match body {
        ReplyBody::Ready(body) => body,
        // A body that cannot be read in time, or was read already, is a 500.
        ReplyBody::Fetched { state, deadline } => {
            match super::consume_response_bytes(state, deadline, None).await {
                Ok((bytes, _)) => full_body(bytes),
                Err(_) => return internal_error(),
            }
        }
    };
    HttpResponse::from_parts(parts, body)
}

// ── WebSocket upgrades ──────────────────────────────────────────────────────

/// The `Sec-WebSocket-Key` of an RFC 6455 upgrade handshake, or `None` if
/// `req` is an ordinary request, which goes to `handler`. A handshake is an
/// HTTP/1.1 `GET` with `Connection: upgrade`, `Upgrade: websocket`, one
/// version, 13, and one key of 16 bytes in base64. Neither the version nor
/// the key may be repeated (RFC 6455 §11.3).
fn websocket_key<B>(req: &HttpRequest<B>) -> Option<HeaderValue> {
    if req.method() != Method::GET || req.version() != Version::HTTP_11 {
        return None;
    }
    if !header_has_token(req.headers(), &CONNECTION, "upgrade")
        || !header_has_token(req.headers(), &UPGRADE, "websocket")
    {
        return None;
    }
    let mut versions = req.headers().get_all(SEC_WEBSOCKET_VERSION).iter();
    match (versions.next(), versions.next()) {
        (Some(version), None) if version.as_bytes() == b"13" => {}
        _ => return None,
    }
    let mut keys = req.headers().get_all(SEC_WEBSOCKET_KEY).iter();
    match (keys.next(), keys.next()) {
        (Some(key), None)
            if base64::engine::general_purpose::STANDARD
                .decode(key.as_bytes())
                .is_ok_and(|key| key.len() == 16) =>
        {
            Some(key.clone())
        }
        _ => None,
    }
}

/// Whether any comma-separated token of header `name` equals `token`, ignoring
/// case, as in the VM.
fn header_has_token(headers: &HeaderMap, name: &HeaderName, token: &str) -> bool {
    headers.get_all(name).iter().any(|value| {
        value.to_str().is_ok_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
    })
}

/// The `101 Switching Protocols` that accepts the handshake with `key`, built
/// as the VM builds it.
fn switching_protocols(key: &HeaderValue) -> HttpResponse<ServerBody> {
    HttpResponse::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_ACCEPT, derive_accept_key(key.as_bytes()))
        .body(full_body(HyperBytes::new()))
        .unwrap_or_else(|_| internal_error())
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

    use ::http::header::HOST;
    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};
    use futures::task::{ArcWake, waker};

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

    // ── Closing connections ─────────────────────────────────────────────────

    #[derive(Default)]
    struct CountWakes(AtomicUsize);

    impl ArcWake for CountWakes {
        fn wake_by_ref(arc_self: &Arc<Self>) {
            arc_self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A connection that never makes progress, like an idle WebSocket.
    struct Stalled;

    impl HyperRead for Stalled {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: ReadBufCursor<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl HyperWrite for Stalled {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    fn test_permit() -> ConnPermit {
        Arc::new(Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap())
    }

    /// A connection whose writes and flushes finish at once.
    struct Writable;

    impl HyperWrite for Writable {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// The driver of a WebSocket whose receive queue is full only flushes.
    #[test]
    fn closing_wakes_a_task_whose_last_flush_finished() {
        let closer = CancellationToken::new();
        let count = Arc::<CountWakes>::default();
        let waker = waker(Arc::clone(&count));
        let mut cx = Context::from_waker(&waker);
        let mut conn = ConnIo::new(Writable, closer.clone(), test_permit());
        assert!(matches!(
            Pin::new(&mut conn).poll_flush(&mut cx),
            Poll::Ready(Ok(()))
        ));
        closer.cancel();
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert!(matches!(
            Pin::new(&mut conn).poll_flush(&mut cx),
            Poll::Ready(Err(_))
        ));
    }

    #[test]
    fn ending_the_serve_closes_every_connection() {
        let shutdown = CancellationToken::new();
        let counts: Vec<Arc<CountWakes>> = (0..3).map(|_| Arc::default()).collect();
        let closers: Vec<_> = counts.iter().map(|_| shutdown.child_token()).collect();
        let mut conns: Vec<ConnIo<Stalled>> = closers
            .iter()
            .map(|closer| ConnIo::new(Stalled, closer.clone(), test_permit()))
            .collect();
        for (conn, count) in conns.iter_mut().zip(&counts) {
            let waker = waker(Arc::clone(count));
            let mut cx = Context::from_waker(&waker);
            assert!(Pin::new(conn).poll_write(&mut cx, b"x").is_pending());
        }

        // A socket's `WsAccept` returning closes its connection alone.
        closers[0].cancel();
        assert_eq!(counts[0].0.load(Ordering::SeqCst), 1);
        assert_eq!(counts[1].0.load(Ordering::SeqCst), 0);

        shutdown.cancel();
        let noop = futures::task::noop_waker();
        let mut cx = Context::from_waker(&noop);
        for (conn, count) in conns.iter_mut().zip(&counts) {
            assert_eq!(
                count.0.load(Ordering::SeqCst),
                1,
                "every connection is woken"
            );
            assert!(matches!(
                Pin::new(&mut *conn).poll_write(&mut cx, b"x"),
                Poll::Ready(Err(_))
            ));
            let mut raw = [0; 4];
            let mut buf = hyper::rt::ReadBuf::new(&mut raw);
            assert!(matches!(
                Pin::new(&mut *conn).poll_read(&mut cx, buf.unfilled()),
                Poll::Ready(Ok(()))
            ));
            assert!(buf.filled().is_empty(), "end of stream");
        }
    }

    // ── Accept loop ─────────────────────────────────────────────────────────

    const MAX_CONNECTIONS: usize = 8;
    /// No connection registered, and no slot held.
    const IDLE: (usize, usize) = (0, 0);

    struct TestServer {
        addr: SocketAddr,
        conns: Arc<ConnSet>,
        limit: Arc<Semaphore>,
        /// The requests the connections read, for a test to answer.
        jobs: Option<mpsc::UnboundedReceiver<Job>>,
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
                allow_http1,
                allow_http2,
                max_body_size: 1024,
                header_read_timeout,
            });
            let (job_tx, jobs) = mpsc::unbounded();
            let conns = Arc::new(ConnSet::default());
            let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            let shutdown = CancellationToken::new();
            let accept = spawn_native(accept_loop(
                Arc::new(listener),
                config,
                job_tx,
                Arc::clone(&conns),
                Arc::clone(&limit),
                shutdown.clone(),
            ));
            Self {
                addr,
                limit,
                jobs: Some(jobs),
                _tasks: ServeTasks {
                    accept,
                    conns: Arc::clone(&conns),
                    shutdown,
                },
                conns,
            }
        }

        /// (registered tasks, held slots)
        fn open_connections(&self) -> (usize, usize) {
            let registered = self
                .conns
                .tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len();
            (registered, MAX_CONNECTIONS - self.limit.available_permits())
        }

        /// Waits up to `limit` for every connection to end.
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
        assert_eq!(open, IDLE, "(registered tasks, held slots)");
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
        assert_eq!(open, IDLE, "(registered tasks, held slots)");
    }

    /// A request that became readable only after the timeout is not served,
    /// even if the connection's task resumes too late to tell them apart.
    #[test]
    fn auto_mode_does_not_serve_a_request_that_arrives_late() {
        let served = run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let mut client = std::net::TcpStream::connect(addr).unwrap();
            let (tcp, _) = listener.accept().await.unwrap();
            let config = ConnConfig {
                tls: None,
                tls_handshake_timeout: None,
                allow_http1: true,
                allow_http2: true,
                max_body_size: 1024,
                header_read_timeout: Some(Duration::from_millis(100)),
            };
            let (job_tx, mut jobs) = mpsc::unbounded();
            let closer = CancellationToken::new();
            let permit = test_permit();
            let conn = Box::pin(serve_connection(
                ConnIo::new(tcp, closer.clone(), Arc::clone(&permit)),
                &config,
                job_tx,
                closer,
                permit,
            ));
            let wait = Box::pin(sleep(Duration::from_millis(20)));
            let Either::Right(((), conn)) = future::select(conn, wait).await else {
                panic!("the connection ended early");
            };
            // Block the task itself past the timeout, then send the request.
            std::thread::sleep(Duration::from_millis(200));
            std::io::Write::write_all(&mut client, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let wait = Box::pin(sleep(Duration::from_secs(2)));
            let ended = matches!(future::select(conn, wait).await, Either::Left(_));
            !ended || jobs.next().await.is_some()
        });
        assert!(!served);
    }

    #[test]
    fn auto_mode_keeps_a_request_that_outlasts_the_timeout() {
        let response = run_on_bex_scheduler(2, async {
            let mut server = TestServer::start(true, true, Some(Duration::from_millis(200))).await;
            let mut jobs = server.jobs.take().unwrap();
            let _responder = spawn_native(async move {
                while let Some(job) = jobs.next().await {
                    sleep(Duration::from_millis(400)).await;
                    let _ = job.reply.send(ready(plain_response(StatusCode::OK, "ok")));
                }
            });
            let addr = server.addr;
            let (tx, rx) = oneshot::channel();
            std::thread::spawn(move || {
                use std::io::Write as _;
                let mut client = std::net::TcpStream::connect(addr).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                client
                    .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                    .unwrap();
                let mut response = Vec::new();
                let _ = client.read_to_end(&mut response);
                let _ = tx.send(response);
            });
            rx.await.unwrap()
        });
        assert!(
            response.starts_with(b"HTTP/1.1 200"),
            "{}",
            String::from_utf8_lossy(&response)
        );
    }

    /// A client that hangs up frees its slot only once its handler is done.
    #[test]
    fn a_running_handler_keeps_its_slot_after_the_client_hangs_up() {
        let (while_running, after) = run_on_bex_scheduler(2, async {
            let mut server = TestServer::start(true, false, None).await;
            let mut jobs = server.jobs.take().unwrap();
            let mut client = std::net::TcpStream::connect(server.addr).unwrap();
            std::io::Write::write_all(&mut client, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let job = jobs.next().await.unwrap();
            drop(client);
            let start = Instant::now();
            while !job.reply.is_canceled() && start.elapsed() < Duration::from_secs(5) {
                sleep(Duration::from_millis(10)).await;
            }
            assert!(job.reply.is_canceled(), "the connection ended");
            sleep(Duration::from_millis(50)).await;
            let while_running = server.open_connections();
            drop(job);
            (while_running, server.settle(Duration::from_secs(5)).await)
        });
        assert_eq!(while_running, (0, 1), "(registered tasks, held slots)");
        assert_eq!(after, IDLE, "(registered tasks, held slots)");
    }

    // ── Responses ───────────────────────────────────────────────────────────

    #[test]
    fn too_many_response_headers_are_a_500() {
        let body = crate::http::_ResponseBody::from_buffered(Vec::new());
        let respond = |headers: Vec<(String, String)>| build_response(200, &headers, &body);
        let many = |name: fn(usize) -> String| -> Vec<(String, String)> {
            (0..40_000).map(|i| (name(i), "v".to_string())).collect()
        };
        assert_eq!(
            respond(many(|i| format!("x-{i}"))).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        // Invalid names are skipped, however many there are.
        let skipped = respond(many(|i| format!("bad name {i}")));
        assert_eq!(skipped.status(), StatusCode::OK);
        assert!(skipped.headers().is_empty());
    }

    // ── WebSocket handshakes ────────────────────────────────────────────────

    fn handshake_request(key: Option<&str>) -> HttpRequest<()> {
        let mut req = HttpRequest::builder()
            .method("GET")
            .uri("/ws")
            .version(Version::HTTP_11)
            .header(HOST, "localhost")
            .header(CONNECTION, "keep-alive, Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13");
        if let Some(key) = key {
            req = req.header(SEC_WEBSOCKET_KEY, key);
        }
        req.body(()).unwrap()
    }

    #[test]
    fn websocket_handshake_needs_a_16_byte_base64_key() {
        // The example key of RFC 6455.
        let key = websocket_key(&handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ==")))
            .expect("a valid handshake");
        let ok = switching_protocols(&key);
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
            assert!(websocket_key(&handshake_request(key)).is_none(), "{key:?}");
        }

        let mut two_keys = handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ=="));
        two_keys.headers_mut().append(
            SEC_WEBSOCKET_KEY,
            HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
        );
        assert!(websocket_key(&two_keys).is_none());

        for second in ["12", "13"] {
            let mut two_versions = handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ=="));
            two_versions
                .headers_mut()
                .append(SEC_WEBSOCKET_VERSION, HeaderValue::from_static(second));
            assert!(websocket_key(&two_versions).is_none(), "13 and {second}");
        }
    }
}
