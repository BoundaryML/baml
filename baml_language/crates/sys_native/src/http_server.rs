use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use base64::Engine as _;
use bex_external_types::{BexExternalAdt, TaggedHeapHandleKind};
use bytes::Bytes;
use http_body_util::{
    BodyExt, Full, LengthLimitError, Limited, StreamBody, combinators::UnsyncBoxBody,
};
use hyper::{
    Request as HyperRequest, Response as HyperResponse,
    body::{Frame, Incoming},
    header::{
        CONNECTION, HeaderMap, HeaderName, HeaderValue, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY,
        SEC_WEBSOCKET_VERSION, UPGRADE,
    },
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use indexmap::IndexMap;
use sys_ops::io::{SysOpOutput, VmBamlError, owned};
use sys_types::{
    AsBexExternalValue, BexExternalValue, CancellationToken, FromOpValue, Handle, OpOutput,
    OpValue, VmInternalError, VmRustFnError, VmSpawner,
    http::{ListenerUnavailable, ServerState, StreamTake, TlsKeys},
    network::{NetworkCarrier, NetworkContext},
    resource::HttpBodyResource,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};
use tokio_rustls::{TlsAcceptor, rustls};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{handshake::derive_accept_key, protocol::Role},
};

use crate::io_impls::timeout_from_nanos;

pub(crate) enum HttpBody {
    Client {
        carrier: Option<NetworkCarrier>,
        body: crate::http_client_body::ClientBody,
    },
    Bytes(Bytes),
    Streaming(StreamingBody),
}

pub(crate) struct StreamingBody {
    sender: tokio::sync::Mutex<Option<tokio::sync::mpsc::Sender<Bytes>>>,
    receiver: std::sync::Mutex<Option<tokio::sync::mpsc::Receiver<Bytes>>>,
}

impl HttpBodyResource for HttpBody {
    fn text(self: Arc<Self>) -> OpOutput<String> {
        OpOutput::async_op(async move { Ok(self.read_text().await?) })
    }

    fn bytes(self: Arc<Self>) -> OpOutput<Vec<u8>> {
        OpOutput::async_op(async move { Ok(self.read_bytes().await?.to_vec()) })
    }

    fn write(self: Arc<Self>, data: Vec<u8>) -> OpOutput<()> {
        OpOutput::async_op(async move { Ok(self.write_chunk(data).await?) })
    }

    fn end(self: Arc<Self>) -> OpOutput<()> {
        OpOutput::async_op(async move { Ok(self.end_stream().await?) })
    }

    fn take_stream(&self) -> StreamTake {
        let HttpBody::Streaming(stream) = self else {
            return StreamTake::Whole;
        };
        let taken = stream
            .receiver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        taken.map_or(StreamTake::Taken, StreamTake::Chunks)
    }

    fn measure(&self, meter: &mut sys_types::Meter) {
        match self {
            HttpBody::Client { body, .. } => meter.bytes(body.retained()),
            HttpBody::Streaming(_) => {}
            HttpBody::Bytes(bytes) => meter.bytes(bytes.len()),
        }
    }

    fn network(&self) -> Option<&NetworkContext> {
        match self {
            HttpBody::Client { carrier, .. } => carrier.as_ref().map(NetworkCarrier::network),
            HttpBody::Bytes(_) | HttpBody::Streaming(_) => None,
        }
    }
}

impl HttpBody {
    pub(crate) fn client(
        response: reqwest::Response,
        timeouts: crate::io_impls::HttpTimeoutOptions,
        network: Option<NetworkContext>,
        readers: &sys_types::http_readers::HttpReaders,
    ) -> Arc<Self> {
        Arc::new(HttpBody::Client {
            carrier: network.clone().map(NetworkCarrier::new),
            body: crate::http_client_body::ClientBody::new(response, timeouts, network, readers),
        })
    }

    pub(crate) async fn read_bytes(&self) -> Result<Bytes, VmBamlError> {
        match self {
            HttpBody::Bytes(b) => Ok(b.clone()),
            HttpBody::Client { body, .. } => body.read().await,
            HttpBody::Streaming(_) => Err(VmBamlError::Io {
                message: "a streaming response body cannot be read with bytes()/text(); \
                          it is written with write()/end()"
                    .to_string(),
            }),
        }
    }

    pub(crate) async fn write_chunk(&self, data: Vec<u8>) -> Result<(), VmBamlError> {
        let HttpBody::Streaming(s) = self else {
            return Err(VmBamlError::Io {
                message: "Response.write requires a response built with Response.new_streaming"
                    .to_string(),
            });
        };
        let sender = s.sender.lock().await.clone();
        match sender {
            Some(tx) => tx
                .send(Bytes::from(data))
                .await
                .map_err(|_| VmBamlError::Io {
                    message: "streaming response could not be written: the client has hung up"
                        .to_string(),
                }),
            None => Err(VmBamlError::Io {
                message: "streaming response has already been ended".to_string(),
            }),
        }
    }

    pub(crate) async fn end_stream(&self) -> Result<(), VmBamlError> {
        if let HttpBody::Streaming(s) = self {
            s.sender.lock().await.take();
        }
        Ok(())
    }

    pub(crate) async fn read_text(&self) -> Result<String, VmBamlError> {
        match self {
            HttpBody::Bytes(b) => String::from_utf8(b.to_vec()).map_err(|e| VmBamlError::Io {
                message: format!("Invalid UTF-8 in response body: {e}"),
            }),
            HttpBody::Client { .. } => {
                let bytes = self.read_bytes().await?;
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            }
            HttpBody::Streaming(_) => Err(VmBamlError::Io {
                message: "a streaming response body cannot be read with bytes()/text(); \
                          it is written with write()/end()"
                    .to_string(),
            }),
        }
    }
}

type WireBody = UnsyncBoxBody<Bytes, Infallible>;

type ConnPermit = Arc<std::sync::Mutex<Option<tokio::sync::OwnedSemaphorePermit>>>;

enum MaybeTlsStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
}

impl AsyncRead for MaybeTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MaybeTlsStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            MaybeTlsStream::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MaybeTlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            MaybeTlsStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            MaybeTlsStream::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MaybeTlsStream::Plain(s) => Pin::new(s).poll_flush(cx),
            MaybeTlsStream::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MaybeTlsStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            MaybeTlsStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

fn build_acceptor(
    keys: &TlsKeys,
    allow_tls1_2: bool,
    allow_http1: bool,
    allow_http2: bool,
) -> Result<TlsAcceptor, VmRustFnError> {
    crate::ensure_rustls_crypto_provider();

    let tls13_only: [&'static rustls::SupportedProtocolVersion; 1] = [&rustls::version::TLS13];
    let versions: &[&rustls::SupportedProtocolVersion] = if allow_tls1_2 {
        rustls::ALL_VERSIONS
    } else {
        &tls13_only
    };

    let mut server_config = rustls::ServerConfig::builder_with_protocol_versions(versions)
        .with_no_client_auth()
        .with_single_cert(keys.certificates().to_vec(), keys.private_key().clone_key())
        .map_err(|e| VmBamlError::Io {
            message: format!("invalid TLS configuration: {e}"),
        })?;

    let mut alpn: Vec<Vec<u8>> = Vec::new();
    if allow_http2 {
        alpn.push(b"h2".to_vec());
    }
    if allow_http1 {
        alpn.push(b"http/1.1".to_vec());
    }
    server_config.alpn_protocols = alpn;

    Ok(TlsAcceptor::from(Arc::new(server_config)))
}

struct ListenerLease {
    state: Arc<ServerState>,
    listener: Option<TcpListener>,
}

impl ListenerLease {
    fn take(state: Arc<ServerState>) -> Result<Self, VmRustFnError> {
        let listener = state
            .take_listener()
            .map_err(|unavailable| VmBamlError::Io {
                message: match unavailable {
                    ListenerUnavailable::Serving => "server is already serving".to_string(),
                    ListenerUnavailable::Lost => {
                        "server lost its listener after an earlier serve; bind a new one"
                            .to_string()
                    }
                },
            })?;
        let listener = match TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(e) => {
                state.lose_listener();
                return Err(VmBamlError::Io {
                    message: format!("failed to resume the server's listener: {e}"),
                }
                .into());
            }
        };
        Ok(Self {
            state,
            listener: Some(listener),
        })
    }

    fn listener(&self) -> &TcpListener {
        self.listener
            .as_ref()
            .unwrap_or_else(|| unreachable!("the lease holds its listener until it drops"))
    }
}

impl Drop for ListenerLease {
    fn drop(&mut self) {
        let Some(listener) = self.listener.take() else {
            return;
        };
        match listener.into_std() {
            Ok(listener) => self.state.return_listener(listener),
            Err(e) => {
                tracing::warn!("could not keep the server's listener after a serve: {e}");
                self.state.lose_listener();
            }
        }
    }
}

pub(crate) fn bind(addr: String) -> SysOpOutput<owned::http::Server> {
    SysOpOutput::async_op(async move {
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| VmBamlError::Io {
                message: format!("failed to bind '{addr}': {e}"),
            })?;
        let bound = listener.local_addr().map_err(|e| VmBamlError::Io {
            message: format!("failed to read bound address for '{addr}': {e}"),
        })?;
        let listener = listener.into_std().map_err(|e| VmBamlError::Io {
            message: format!("failed to hold the listener bound to '{addr}': {e}"),
        })?;
        Ok(owned::http::Server {
            _addr: bound.to_string(),
            _state: Arc::new(ServerState::new(listener)),
        })
    })
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn serve(
    state: Arc<ServerState>,
    handler: Handle,
    websocket: Handle,
    tls_keys: Option<Arc<TlsKeys>>,
    allow_tls1_2: bool,
    tls_handshake_timeout_nanos: Arc<num_bigint::BigInt>,
    allow_http1: bool,
    allow_http2: bool,
    max_body_size: i64,
    max_connections: i64,
    header_read_timeout_nanos: Arc<num_bigint::BigInt>,
    spawner: Arc<dyn VmSpawner>,
    cancel: CancellationToken,
) -> SysOpOutput<()> {
    SysOpOutput::async_op(async move {
        if !allow_http1 && !allow_http2 {
            return Err(VmBamlError::Io {
                message: "server must allow at least one of HTTP/1 or HTTP/2".to_string(),
            }
            .into());
        }

        let max_body_size = usize::try_from(max_body_size.max(0)).unwrap_or(usize::MAX);
        let max_connections = usize::try_from(max_connections.max(1))
            .unwrap_or(usize::MAX)
            .min(Semaphore::MAX_PERMITS);
        let header_read_timeout = timeout_from_nanos(&header_read_timeout_nanos);

        let lease = ListenerLease::take(state)?;

        let acceptor = match tls_keys {
            Some(keys) => Some((
                build_acceptor(&keys, allow_tls1_2, allow_http1, allow_http2)?,
                timeout_from_nanos(&tls_handshake_timeout_nanos),
            )),
            None => None,
        };

        let mut conns: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
        let conn_limit = Arc::new(Semaphore::new(max_connections));
        let mut accept_backoff = Duration::ZERO;
        loop {
            let accepted = tokio::select! {
                result = lease.listener().accept() => result,
                Some(_) = conns.join_next(), if !conns.is_empty() => continue,
            };

            let stream = match accepted {
                Ok((stream, _peer)) => {
                    accept_backoff = Duration::ZERO;
                    stream
                }
                Err(_) => {
                    accept_backoff =
                        (accept_backoff * 2).clamp(Duration::from_millis(1), MAX_ACCEPT_BACKOFF);
                    tokio::time::sleep(accept_backoff).await;
                    continue;
                }
            };

            let permit = Arc::clone(&conn_limit)
                .acquire_owned()
                .await
                .expect("connection semaphore is never closed");
            while conns.try_join_next().is_some() {}

            let acceptor = acceptor.clone();
            let handler = handler.clone();
            let websocket = websocket.clone();
            let spawner = Arc::clone(&spawner);
            let cancel = cancel.clone();
            conns.spawn(async move {
                let permit = Arc::new(std::sync::Mutex::new(Some(permit)));
                let stream = match acceptor {
                    Some((acceptor, handshake_timeout)) => {
                        let handshake = acceptor.accept(stream);
                        let tls = match handshake_timeout {
                            Some(t) => match tokio::time::timeout(t, handshake).await {
                                Ok(Ok(tls)) => tls,
                                Ok(Err(_)) | Err(_) => return,
                            },
                            None => match handshake.await {
                                Ok(tls) => tls,
                                Err(_) => return,
                            },
                        };
                        MaybeTlsStream::Tls(Box::new(tls))
                    }
                    None => MaybeTlsStream::Plain(stream),
                };

                let io = TokioIo::new(stream);
                let dispatched = Arc::new(AtomicBool::new(false));
                let first_request = Arc::clone(&dispatched);
                let service = service_fn(move |req: HyperRequest<Incoming>| {
                    first_request.store(true, Ordering::Release);
                    let handler = handler.clone();
                    let websocket = websocket.clone();
                    let spawner = Arc::clone(&spawner);
                    let cancel = cancel.child_token();
                    let permit = Arc::clone(&permit);
                    async move {
                        Ok::<_, Infallible>(
                            handle_request(
                                req,
                                handler,
                                websocket,
                                spawner,
                                cancel,
                                max_body_size,
                                permit,
                            )
                            .await,
                        )
                    }
                });

                serve_connection(
                    io,
                    service,
                    allow_http1,
                    allow_http2,
                    header_read_timeout,
                    &dispatched,
                )
                .await;
            });
        }
    })
}

const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

async fn serve_connection<S>(
    io: TokioIo<MaybeTlsStream>,
    service: S,
    allow_http1: bool,
    allow_http2: bool,
    header_read_timeout: Option<Duration>,
    dispatched: &AtomicBool,
) where
    S: hyper::service::Service<
            HyperRequest<Incoming>,
            Response = HyperResponse<WireBody>,
            Error = Infallible,
        > + Send
        + 'static,
    S::Future: Send,
{
    if allow_http1 && allow_http2 {
        let mut builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
        if let Some(t) = header_read_timeout {
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(t);
        }
        let conn = builder.serve_connection_with_upgrades(io, service);
        match header_read_timeout {
            Some(t) => {
                let raced =
                    futures::future::select(Box::pin(conn), Box::pin(tokio::time::sleep(t))).await;
                if let futures::future::Either::Right(((), conn)) = raced
                    && dispatched.load(Ordering::Acquire)
                {
                    let _ = conn.await;
                }
            }
            None => {
                let _ = conn.await;
            }
        }
    } else if allow_http1 {
        let mut builder = hyper::server::conn::http1::Builder::new();
        if let Some(t) = header_read_timeout {
            builder.timer(TokioTimer::new()).header_read_timeout(t);
        }
        let _ = builder.serve_connection(io, service).with_upgrades().await;
    } else if allow_http2 {
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(io, service)
            .await;
    }
}

async fn handle_request(
    req: HyperRequest<Incoming>,
    handler: Handle,
    websocket: Handle,
    spawner: Arc<dyn VmSpawner>,
    cancel: CancellationToken,
    max_body_size: usize,
    conn_permit: ConnPermit,
) -> HyperResponse<WireBody> {
    if let Some(key) = websocket_key(&req) {
        return handle_websocket(req, key, websocket, spawner, cancel, conn_permit).await;
    }

    let request = match to_baml_request(req, max_body_size).await {
        Ok(request) => request,
        Err(BadRequest::TooLarge) => return status_response(413, "payload too large"),
        Err(BadRequest::Malformed) => return status_response(400, "bad request"),
    };

    match spawner
        .spawn_with_callable(
            handler,
            vec![request.into_bex_external_value().into()],
            cancel,
        )
        .await
    {
        Ok(response) => match wire_response(response).await {
            Ok(resp) => resp,
            Err(e) => {
                tracing::warn!("HTTP handler returned an invalid response: {e}");
                status_response(500, "handler returned an invalid response")
            }
        },
        Err(_) => {
            tracing::debug!("HTTP request handler failed (threw, panicked, or was cancelled)");
            status_response(500, "request handler failed")
        }
    }
}

fn websocket_key<B>(req: &HyperRequest<B>) -> Option<HeaderValue> {
    if req.method() != hyper::Method::GET || req.version() != hyper::Version::HTTP_11 {
        return None;
    }
    if !header_has_token(req.headers(), &CONNECTION, "upgrade")
        || !header_has_token(req.headers(), &UPGRADE, "websocket")
    {
        return None;
    }
    if req
        .headers()
        .get(SEC_WEBSOCKET_VERSION)
        .map(HeaderValue::as_bytes)
        != Some(b"13")
    {
        return None;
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

fn header_has_token(headers: &HeaderMap, name: &HeaderName, token: &str) -> bool {
    headers.get_all(name).iter().any(|value| {
        value.to_str().is_ok_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
    })
}

#[expect(
    clippy::large_enum_variant,
    reason = "One short-lived local per handshake, moved straight into the \
              matching branch; boxing would add an allocation to the refuse \
              path to shrink a value that is never stored."
)]
enum WsOutcome {
    Accept(Handle),
    Refuse(OpValue),
}

fn websocket_outcome(value: OpValue) -> WsOutcome {
    let OpValue::External(value) = value else {
        return WsOutcome::Refuse(value);
    };
    let value = match value {
        BexExternalValue::Union { value, .. } => *value,
        value => value,
    };
    match value {
        BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
            kind: TaggedHeapHandleKind::Callable,
            heap_handle,
            ..
        }) => WsOutcome::Accept(heap_handle),
        value => WsOutcome::Refuse(OpValue::External(value)),
    }
}

async fn handle_websocket(
    mut req: HyperRequest<Incoming>,
    key: HeaderValue,
    websocket: Handle,
    spawner: Arc<dyn VmSpawner>,
    cancel: CancellationToken,
    conn_permit: ConnPermit,
) -> HyperResponse<WireBody> {
    let request = owned::http::ServerRequest {
        method: req.method().as_str().to_string(),
        url: req.uri().to_string(),
        headers: collect_headers(req.headers()),
        body: String::new(),
    };

    let Ok(outcome) = Arc::clone(&spawner)
        .spawn_with_callable(
            websocket,
            vec![request.into_bex_external_value().into()],
            cancel.clone(),
        )
        .await
    else {
        tracing::debug!("WebSocket handler failed (threw, panicked, or was cancelled)");
        return status_response(500, "websocket handler failed");
    };

    let accept = match websocket_outcome(outcome) {
        WsOutcome::Accept(accept) => accept,
        WsOutcome::Refuse(response) => {
            return match wire_response(response).await {
                Ok(resp) => resp,
                Err(e) => {
                    tracing::warn!("WebSocket handler returned an invalid response: {e}");
                    status_response(500, "websocket handler returned an invalid response")
                }
            };
        }
    };

    let upgraded = hyper::upgrade::on(&mut req);
    let handler_cancel = cancel.child_token();
    let permit = conn_permit
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    tokio::spawn(async move {
        let _permit = permit;
        tokio::select! {
            () = cancel.cancelled() => {}
            () = run_websocket(upgraded, accept, spawner, handler_cancel) => {}
        }
    });

    HyperResponse::builder()
        .status(101)
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_ACCEPT, derive_accept_key(key.as_bytes()))
        .body(Full::new(Bytes::new()).boxed_unsync())
        .unwrap_or_else(|_| status_response(500, "could not build the upgrade response"))
}

async fn run_websocket(
    upgraded: hyper::upgrade::OnUpgrade,
    accept: Handle,
    spawner: Arc<dyn VmSpawner>,
    cancel: CancellationToken,
) {
    use futures::StreamExt;

    let Ok(upgraded) = upgraded.await else {
        return;
    };
    let stream = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
    let (sink, source) = stream.split();
    let socket = crate::ws::WebSocketHandle::new(Box::new(sink), Box::new(source));

    let _ = spawner
        .spawn_with_callable(
            accept,
            vec![OpValue::from(Arc::clone(&socket) as owned::ws::WebSocket)],
            cancel,
        )
        .await;

    socket.hangup().await;
}

enum BadRequest {
    TooLarge,
    Malformed,
}

async fn to_baml_request(
    req: HyperRequest<Incoming>,
    max_body_size: usize,
) -> Result<owned::http::ServerRequest, BadRequest> {
    let (parts, body) = req.into_parts();
    let method = parts.method.as_str().to_string();
    let url = parts.uri.to_string();
    let headers = collect_headers(&parts.headers);
    let body_bytes = match Limited::new(body, max_body_size).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(e) if e.downcast_ref::<LengthLimitError>().is_some() => {
            return Err(BadRequest::TooLarge);
        }
        Err(_) => return Err(BadRequest::Malformed),
    };
    let body = String::from_utf8_lossy(&body_bytes).into_owned();

    Ok(owned::http::ServerRequest {
        method,
        url,
        headers,
        body,
    })
}

fn collect_headers(headers: &HeaderMap) -> IndexMap<String, String> {
    let mut collected: IndexMap<String, String> = IndexMap::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        let sep = if name == hyper::header::COOKIE {
            "; "
        } else {
            ", "
        };
        collected
            .entry(name.as_str().to_string())
            .and_modify(|existing| {
                existing.push_str(sep);
                existing.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    collected
}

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

async fn wire_response(value: OpValue) -> Result<HyperResponse<WireBody>, VmRustFnError> {
    let response = owned::http::Response::from_op_value(value).map_err(|e| {
        VmInternalError::BridgeFailure {
            message: format!("HTTP handler return value did not decode as a Response: {e}"),
        }
    })?;
    let status = u16::try_from(response.status_code)
        .ok()
        .filter(|s| (100..=599).contains(s))
        .unwrap_or(500);

    let body = response._body;
    let wire_body = match body.take_stream() {
        StreamTake::Chunks(rx) => {
            let frames = futures::stream::unfold(rx, |mut rx| async move {
                rx.recv()
                    .await
                    .map(|chunk| (Ok::<_, Infallible>(Frame::data(chunk)), rx))
            });
            StreamBody::new(frames).boxed_unsync()
        }
        StreamTake::Taken => {
            return Err(VmBamlError::Io {
                message: "streaming response body has already been served".to_string(),
            }
            .into());
        }
        StreamTake::Whole => {
            Full::new(Bytes::from(HttpBodyResource::bytes(body).resolve().await?)).boxed_unsync()
        }
    };

    let mut builder = HyperResponse::builder().status(status);
    for (name, value) in &response.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            if is_reserved_response_header(&name) {
                continue;
            }
            builder = builder.header(name, value);
        }
    }
    Ok(match builder.body(wire_body) {
        Ok(resp) => resp,
        Err(_) => status_response(500, "invalid response"),
    })
}

fn status_response(status: u16, message: &str) -> HyperResponse<WireBody> {
    HyperResponse::builder()
        .status(status)
        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::copy_from_slice(message.as_bytes())).boxed_unsync())
        .unwrap_or_else(|_| HyperResponse::new(Full::new(Bytes::new()).boxed_unsync()))
}

pub(crate) fn tls_config_new(
    cert_pem: Vec<u8>,
    key_pem: Vec<u8>,
    allow_tls1_2: bool,
    handshake_timeout_nanos: Arc<num_bigint::BigInt>,
) -> SysOpOutput<owned::http::TlsConfig> {
    let mut cert_reader = std::io::Cursor::new(cert_pem);
    let certs = match rustls_pemfile::certs(&mut cert_reader).collect::<Result<Vec<_>, _>>() {
        Ok(certs) if !certs.is_empty() => certs,
        Ok(_) => {
            return SysOpOutput::err(VmBamlError::Io {
                message: "no certificates found in cert_pem".to_string(),
            });
        }
        Err(e) => {
            return SysOpOutput::err(VmBamlError::Io {
                message: format!("invalid certificate PEM: {e}"),
            });
        }
    };

    let mut key_reader = std::io::Cursor::new(key_pem);
    let key = match rustls_pemfile::private_key(&mut key_reader) {
        Ok(Some(key)) => key,
        Ok(None) => {
            return SysOpOutput::err(VmBamlError::Io {
                message: "no private key found in key_pem".to_string(),
            });
        }
        Err(e) => {
            return SysOpOutput::err(VmBamlError::Io {
                message: format!("invalid private key PEM: {e}"),
            });
        }
    };

    SysOpOutput::ok(owned::http::TlsConfig {
        allow_tls1_2,
        _keys: Arc::new(TlsKeys::new(certs, key)),
        _handshake_timeout_nanos: handshake_timeout_nanos,
    })
}

pub(crate) fn build_response(
    status_code: i64,
    headers: IndexMap<String, String>,
    body: Vec<u8>,
) -> owned::http::Response {
    owned::http::Response {
        status_code,
        headers,
        url: String::new(),
        _body: Arc::new(HttpBody::Bytes(Bytes::from(body))),
    }
}

pub(crate) fn build_streaming_response(
    status_code: i64,
    headers: IndexMap<String, String>,
) -> owned::http::Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(1);
    owned::http::Response {
        status_code,
        headers,
        url: String::new(),
        _body: Arc::new(HttpBody::Streaming(StreamingBody {
            sender: tokio::sync::Mutex::new(Some(tx)),
            receiver: std::sync::Mutex::new(Some(rx)),
        })),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    fn handshake_request(key: Option<&str>) -> HyperRequest<()> {
        let mut req = HyperRequest::builder()
            .method("GET")
            .uri("/ws")
            .version(hyper::Version::HTTP_11)
            .header(hyper::header::HOST, "localhost")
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
        let key = websocket_key(&handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ==")))
            .expect("a valid handshake");
        assert_eq!(
            derive_accept_key(key.as_bytes()),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        for key in [
            None,
            Some(""),
            Some("not base64!!"),
            Some("AAAA"),
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        ] {
            assert!(websocket_key(&handshake_request(key)).is_none(), "{key:?}");
        }

        let mut two_keys = handshake_request(Some("dGhlIHNhbXBsZSBub25jZQ=="));
        two_keys.headers_mut().append(
            SEC_WEBSOCKET_KEY,
            HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
        );
        assert!(websocket_key(&two_keys).is_none());
    }

    async fn serve_one(
        handler_delay: Duration,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let dispatched = Arc::new(AtomicBool::new(false));
            let first_request = Arc::clone(&dispatched);
            let service = service_fn(move |_req: HyperRequest<Incoming>| {
                first_request.store(true, Ordering::Release);
                async move {
                    tokio::time::sleep(handler_delay).await;
                    Ok::<_, Infallible>(status_response(200, "ok"))
                }
            });
            serve_connection(
                TokioIo::new(MaybeTlsStream::Plain(stream)),
                service,
                true,
                true,
                Some(Duration::from_millis(200)),
                &dispatched,
            )
            .await;
        });
        (addr, server)
    }

    #[tokio::test]
    async fn auto_mode_drops_a_client_that_sends_nothing() {
        let (addr, server) = serve_one(Duration::ZERO).await;
        let mut client = TcpStream::connect(addr).await.unwrap();
        let start = std::time::Instant::now();
        let read = tokio::time::timeout(Duration::from_secs(5), client.read(&mut [0; 1]))
            .await
            .expect("the server closes the connection");
        assert!(
            matches!(&read, Ok(0))
                || matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset),
            "{read:?}"
        );
        assert!(start.elapsed() < Duration::from_secs(3));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn auto_mode_keeps_a_request_that_outlasts_the_timeout() {
        let (addr, server) = serve_one(Duration::from_millis(400)).await;
        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut response))
            .await
            .expect("the server answers")
            .unwrap();
        assert!(
            response.starts_with(b"HTTP/1.1 200"),
            "{}",
            String::from_utf8_lossy(&response)
        );
        server.await.unwrap();
    }
}
