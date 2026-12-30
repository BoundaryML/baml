//! `baml.http` on the operating system: hyper over `bex2_async_io` TCP and
//! rustls.

#![allow(clippy::used_underscore_items)]

use std::{
    collections::HashMap,
    ffi::OsString,
    future::Future as _,
    pin::Pin,
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
    task::{Context, Poll},
    time::{Duration, Instant},
};

use ::http::{Request as HttpRequest, Response as HttpResponse, Uri, header::PROXY_AUTHORIZATION};
use baml_native_rt::{Any, AsyncCx, AsyncRoot, Bigint, Bytes, Func, Str};
use bex2_async_io::{
    AsyncTcpStream, BexHyperExecutor, BexHyperTimer, BexSleep, ConnectDeadline, MaybeTlsStream,
    TlsStream,
    proxy::{
        ProxyMatcher, ProxyTarget, establish_http_proxy_tunnel, format_host_port, resolve_proxy,
    },
    server_name_from_host, sleep, timeout,
};
use bytes::Bytes as HyperBytes;
use http_body_util::Full;
use hyper::body::{Body as _, Incoming};
use hyper_util::client::legacy::{
    Client,
    connect::{Connected, Connection},
};
use rustls::{ClientConfig, RootCertStore};
use std_net_policy::{Url, header_text};

use crate::{
    Natives,
    bindings::{
        AsyncGcThrow,
        errors::Io,
        http::{
            _ServerState as ServerStateBindings, _TlsKeys as TlsKeysBindings, Response, Server,
            ServerRequest, TlsConfig,
        },
    },
    client::{Blob, BodyStream, Hop, HopResponse, SendError, StreamError, Transport},
    fetch::HostBody,
};

static HTTP_TLS_CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

fn tls_client_config() -> Arc<ClientConfig> {
    Arc::clone(HTTP_TLS_CONFIG.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut root_store = RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for cert in native.certs {
            let _ = root_store.add(cert);
        }
        if root_store.is_empty() {
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let mut config = ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Arc::new(config)
    }))
}

#[path = "native_server.rs"]
mod server;

/// Backs a [`BodyState::Streaming`] body, as `StreamingBody` backs
/// the VM's. `write` and `end` drive the `sender`; the server takes the
/// `receiver`, once, and drains it as chunked frames. Only the server then
/// holds it, so a client that hangs up drops it and the next `write` fails.
/// The channel holds one chunk, so `write` waits until the connection took
/// the previous one.
pub(crate) struct StreamingBody {
    /// `None` once ended. Dropping the last sender, `end` or the body itself,
    /// ends the stream.
    sender: Option<tokio::sync::mpsc::Sender<HyperBytes>>,
    /// `None` once served.
    pub(crate) receiver: Option<tokio::sync::mpsc::Receiver<HyperBytes>>,
}

impl StreamingBody {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        Self {
            sender: Some(sender),
            receiver: Some(receiver),
        }
    }

    pub(crate) fn sender(&self) -> Option<ChunkSender> {
        self.sender.clone()
    }

    pub(crate) fn end(&mut self) {
        self.sender = None;
    }
}

type ChunkSender = tokio::sync::mpsc::Sender<HyperBytes>;

/// Waits, through the one-chunk channel, until the connection took the
/// previous chunk.
pub(crate) async fn write_chunk(
    sender: Option<ChunkSender>,
    chunk: Vec<u8>,
) -> Result<(), &'static str> {
    sender
        .ok_or("streaming response has already been ended")?
        .send(HyperBytes::from(chunk))
        .await
        .map_err(|_| "streaming response could not be written: the client has hung up")
}

pub struct _ServerState {
    pub(crate) inner: server::ServerStateInner,
}

pub struct _TlsKeys {
    pub(crate) keys: server::TlsKeys,
}

pub use server::_Upgraded;

/// A proxy and how to authenticate with it. Equal when they are the same peer.
pub(crate) struct Proxy(ProxyTarget);

impl PartialEq for Proxy {
    fn eq(&self, other: &Self) -> bool {
        self.0.use_tls == other.0.use_tls
            && self
                .0
                .connect_addr
                .eq_ignore_ascii_case(&other.0.connect_addr)
    }
}

fn proxy_tls_config(custom: Option<&Arc<ClientConfig>>) -> Arc<ClientConfig> {
    let base = custom.map_or_else(tls_client_config, Arc::clone);
    let mut cfg = (*base).clone();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
}

// ============================================================================
// Pooled client: hyper-util's legacy `Client` over a `bex2_async_io` connector
// ============================================================================

/// The pooled HTTP/1.1 + HTTP/2 client one set of connection settings uses.
type HttpClient = Client<BexConnector, Full<HyperBytes>>;

/// How long an idle pooled connection stays open.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// When an idle connection is first probed, and how often after that, so one
/// whose peer is gone fails instead of hanging: reqwest's defaults.
const KEEPALIVE: Duration = Duration::from_secs(15);
const KEEPALIVE_RETRIES: u32 = 3;

/// Keys rarely vary. A program that derives a new connect limit for every
/// request starts the cache over rather than growing it forever.
const MAX_CACHED_CLIENTS: usize = 32;

/// The settings a connection is made with, so the settings two requests must
/// agree on to share one. The total limit is per request and is not here.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ClientKey {
    /// `Request.connect_timeout`: one deadline across TCP, proxy and TLS.
    connect_timeout: Option<Duration>,
    /// A `Proxy-Authorization` header sent on the `CONNECT` that tunnels an
    /// `https` request through a proxy: the tunnel is authenticated with it.
    tunnel_proxy_auth: Option<String>,
}

/// Where requests go and how they are secured: the proxy rules and the TLS
/// roots. Owns one pooled client per [`ClientKey`].
pub(crate) struct RequestTransportOptions {
    proxy_matcher: Arc<ProxyMatcher>,
    tls_config: Option<Arc<ClientConfig>>,
    clients: Mutex<HashMap<ClientKey, HttpClient>>,
}

impl RequestTransportOptions {
    fn new(proxy_matcher: ProxyMatcher, tls_config: Option<Arc<ClientConfig>>) -> Self {
        Self {
            proxy_matcher: Arc::new(proxy_matcher),
            tls_config,
            clients: Mutex::default(),
        }
    }

    fn client(&self, key: ClientKey) -> HttpClient {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = clients.get(&key) {
            return client.clone();
        }
        let connector = BexConnector {
            proxy_matcher: Arc::clone(&self.proxy_matcher),
            tls_config: self.tls_config.clone(),
            connect_timeout: key.connect_timeout,
            tunnel_proxy_auth: key.tunnel_proxy_auth.as_deref().map(Arc::from),
        };
        let client = Client::builder(BexHyperExecutor::new())
            .timer(BexHyperTimer::new())
            .pool_timer(BexHyperTimer::new())
            .pool_idle_timeout(POOL_IDLE_TIMEOUT)
            .build(connector);
        if clients.len() >= MAX_CACHED_CLIENTS {
            clients.clear();
        }
        clients.insert(key, client.clone());
        client
    }
}

/// The environment variables the proxy rules are read from
/// (`REQUEST_METHOD` marks a CGI process, where `HTTP_PROXY` is ignored).
const PROXY_ENV: [&str; 9] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "REQUEST_METHOD",
];

/// The process-wide transport for the current proxy environment, so pooled
/// connections are shared across `baml.http` calls. Changing a proxy variable
/// between requests applies to the next one.
pub(crate) fn default_transport() -> Arc<RequestTransportOptions> {
    type EnvKey = [Option<OsString>; PROXY_ENV.len()];
    static TRANSPORTS: LazyLock<Mutex<HashMap<EnvKey, Arc<RequestTransportOptions>>>> =
        LazyLock::new(Mutex::default);

    let env = PROXY_ENV.map(std::env::var_os);
    let mut transports = TRANSPORTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(transport) = transports.get(&env) {
        return Arc::clone(transport);
    }
    let transport = Arc::new(RequestTransportOptions::new(ProxyMatcher::from_env(), None));
    if transports.len() >= MAX_CACHED_CLIENTS {
        transports.clear();
    }
    transports.insert(env, Arc::clone(&transport));
    transport
}

/// Why a connection could not be made. It carries no URL: the request that
/// asked for the connection renders it with its own (see [`Self::to_send_error`]).
#[derive(Debug)]
enum ConnectError {
    Tcp(String),
    ProxyConfig(String),
    ProxyServerName { host: String, error: String },
    ProxyTls(String),
    ProxyConnect(String),
    ServerName { host: String, error: String },
    Tls(String),
    TimedOut(Duration),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp(e) => write!(f, "connect failed: {e}"),
            Self::ProxyConfig(e) => write!(f, "proxy configuration failed: {e}"),
            Self::ProxyServerName { host, error } => {
                write!(f, "invalid proxy TLS server name '{host}': {error}")
            }
            Self::ProxyTls(e) => write!(f, "proxy TLS handshake failed: {e}"),
            Self::ProxyConnect(e) => write!(f, "proxy CONNECT failed: {e}"),
            Self::ServerName { host, error } => {
                write!(f, "invalid TLS server name '{host}': {error}")
            }
            Self::Tls(e) => write!(f, "TLS handshake failed: {e}"),
            Self::TimedOut(limit) => write!(f, "connect timed out after {limit:?}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl ConnectError {
    /// An address that used up its share of `limit` is a timeout, even when a
    /// later address failed before the whole limit passed.
    fn from_tcp(err: &std::io::Error, limit: Option<Duration>) -> Self {
        match limit {
            Some(limit) if err.kind() == std::io::ErrorKind::TimedOut => Self::TimedOut(limit),
            _ => Self::Tcp(err.to_string()),
        }
    }

    fn to_send_error(&self, url: &Url) -> SendError {
        SendError::Io(match self {
            Self::Tcp(e) => format!("HTTP request to '{url}' failed: {e}"),
            Self::ProxyConfig(e) => format!("HTTP proxy configuration for '{url}' failed: {e}"),
            Self::ProxyServerName { host, error } => {
                format!("HTTP invalid proxy TLS server name '{host}': {error}")
            }
            Self::ProxyTls(e) => format!("HTTP proxy TLS handshake to '{url}' failed: {e}"),
            Self::ProxyConnect(e) => format!("HTTP proxy CONNECT to '{url}' failed: {e}"),
            Self::ServerName { host, error } => {
                format!("HTTP invalid TLS server name '{host}': {error}")
            }
            Self::Tls(e) => format!("HTTP TLS handshake to '{url}' failed: {e}"),
            Self::TimedOut(_) => return SendError::ConnectTimeout,
        })
    }
}

/// Maps a pooled client's error to the request's: a connect failure keeps
/// its own wording, anything else is the underlying hyper error.
fn client_error(url: &Url, err: &hyper_util::client::legacy::Error) -> SendError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = source {
        if let Some(connect) = e.downcast_ref::<ConnectError>() {
            return connect.to_send_error(url);
        }
        if let Some(hyper_err) = e.downcast_ref::<hyper::Error>() {
            return SendError::Io(format!("HTTP request to '{url}' failed: {hyper_err}"));
        }
        source = e.source();
    }
    SendError::Io(format!("HTTP request to '{url}' failed: {err}"))
}

/// Opens connections for [`HttpClient`] on `bex2_async_io`: TCP, then an
/// optional TLS hop to the proxy, a `CONNECT` tunnel for `https` through a
/// proxy, and TLS to the origin (ALPN `h2` / `http/1.1`), all within one
/// connect deadline.
#[derive(Clone)]
struct BexConnector {
    proxy_matcher: Arc<ProxyMatcher>,
    tls_config: Option<Arc<ClientConfig>>,
    connect_timeout: Option<Duration>,
    tunnel_proxy_auth: Option<Arc<str>>,
}

impl tower_service::Service<Uri> for BexConnector {
    type Response = PooledIo;
    type Error = ConnectError;
    type Future = Pin<Box<dyn std::future::Future<Output = Result<PooledIo, ConnectError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, dst: Uri) -> Self::Future {
        let this = self.clone();
        Box::pin(async move { this.connect(&dst).await })
    }
}

/// Runs one connect step within what is left of `deadline`.
async fn within_deadline<F: std::future::Future>(
    deadline: Option<ConnectDeadline>,
    fut: F,
) -> Result<F::Output, ConnectError> {
    match deadline {
        Some(cd) => cd
            .run(fut)
            .await
            .map_err(|_| ConnectError::TimedOut(cd.limit())),
        None => Ok(fut.await),
    }
}

impl BexConnector {
    async fn connect(&self, dst: &Uri) -> Result<PooledIo, ConnectError> {
        let use_tls = dst.scheme_str() == Some("https");
        let host = dst.host().unwrap_or("");
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let port = dst.port_u16().unwrap_or(if use_tls { 443 } else { 80 });
        let target_addr = format_host_port(host, port);

        let origin = url::Url::parse(&dst.to_string())
            .map_err(|e| ConnectError::ProxyConfig(e.to_string()))?;
        let proxy =
            resolve_proxy(&origin, &self.proxy_matcher).map_err(ConnectError::ProxyConfig)?;

        let deadline = self.connect_timeout.map(ConnectDeadline::start);
        let tcp_addr = proxy
            .as_ref()
            .map_or(target_addr.as_str(), |p| p.connect_addr.as_str());
        let tcp = within_deadline(
            deadline,
            AsyncTcpStream::connect_with_limit(tcp_addr, self.connect_timeout),
        )
        .await?
        .map_err(|e| ConnectError::from_tcp(&e, self.connect_timeout))?;
        // Best effort: a connection works without it.
        let _ = tcp.set_keepalive(KEEPALIVE, KEEPALIVE, KEEPALIVE_RETRIES);

        let mut proxy_io = match &proxy {
            Some(proxy_cfg) if proxy_cfg.use_tls => {
                let proxy_sn = server_name_from_host(&proxy_cfg.host).map_err(|e| {
                    ConnectError::ProxyServerName {
                        host: proxy_cfg.host.clone(),
                        error: e.to_string(),
                    }
                })?;
                let tls = within_deadline(
                    deadline,
                    TlsStream::connect(tcp, proxy_sn, proxy_tls_config(self.tls_config.as_ref())),
                )
                .await?
                .map_err(|e| ConnectError::ProxyTls(e.to_string()))?;
                MaybeTlsStream::Tls(Box::new(tls))
            }
            _ => MaybeTlsStream::Plain(tcp),
        };

        if !use_tls {
            // Plain `http` through a proxy is forwarded: the request goes to
            // the proxy in absolute form.
            return Ok(PooledIo {
                io: MaybeTlsStream::Plain(proxy_io),
                h2: false,
                proxied: proxy.is_some(),
            });
        }

        if let Some(proxy_cfg) = &proxy {
            let proxy_auth = self
                .tunnel_proxy_auth
                .as_deref()
                .or(proxy_cfg.basic_auth.as_deref());
            within_deadline(
                deadline,
                establish_http_proxy_tunnel(&mut proxy_io, &target_addr, proxy_auth),
            )
            .await?
            .map_err(ConnectError::ProxyConnect)?;
        }

        let server_name = server_name_from_host(host).map_err(|e| ConnectError::ServerName {
            host: host.to_string(),
            error: e.to_string(),
        })?;
        let tls_cfg = self
            .tls_config
            .as_ref()
            .map_or_else(tls_client_config, Arc::clone);
        let tls = within_deadline(deadline, TlsStream::connect(proxy_io, server_name, tls_cfg))
            .await?
            .map_err(|e| ConnectError::Tls(e.to_string()))?;
        let h2 = tls.alpn_protocol() == Some(b"h2");
        Ok(PooledIo {
            io: MaybeTlsStream::Tls(Box::new(tls)),
            h2,
            proxied: false,
        })
    }
}

/// One connection in the pool: TCP, optionally TLS to a proxy, optionally TLS
/// to the origin.
struct PooledIo {
    io: MaybeTlsStream<MaybeTlsStream<AsyncTcpStream>>,
    h2: bool,
    proxied: bool,
}

impl Connection for PooledIo {
    fn connected(&self) -> Connected {
        let connected = Connected::new().proxy(self.proxied);
        if self.h2 {
            connected.negotiated_h2()
        } else {
            connected
        }
    }
}

impl hyper::rt::Read for PooledIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl hyper::rt::Write for PooledIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

impl Transport for RequestTransportOptions {
    type Proxy = Proxy;

    fn proxy(&self, url: &Url) -> Result<Option<Proxy>, String> {
        let url = url::Url::parse(url.as_str()).map_err(|e| e.to_string())?;
        Ok(resolve_proxy(&url, &self.proxy_matcher)?.map(Proxy))
    }

    async fn send(&self, hop: Hop<'_, Proxy>) -> Result<HopResponse, SendError> {
        let deadline = hop.timeout.map(|left| Instant::now() + left);
        let response = match hop.timeout {
            Some(left) => timeout(left, self.request(&hop))
                .await
                .unwrap_or(Err(SendError::Timeout))?,
            None => self.request(&hop).await?,
        };
        let (head, incoming) = response.into_parts();
        let headers = head.headers.iter();
        Ok(HopResponse {
            status: head.status.as_u16(),
            url: None,
            headers: headers
                .map(|(name, value)| (name.as_str().to_string(), header_text(value.as_bytes())))
                .collect(),
            body: HyperBody {
                incoming,
                deadline: deadline.map(|at| {
                    (
                        at,
                        Box::pin(sleep(at.saturating_duration_since(Instant::now()))),
                    )
                }),
            }
            .into(),
        })
    }
}

impl RequestTransportOptions {
    async fn request(&self, hop: &Hop<'_, Proxy>) -> Result<HttpResponse<Incoming>, SendError> {
        // `http` through a proxy is forwarded, so proxy credentials ride on the
        // request; `https` is tunneled, so they ride on the `CONNECT`.
        let tunneled = hop.url.scheme() == "https";
        let (forward_auth, tunnel_proxy_auth) = match hop.proxy {
            Some(Proxy(proxy)) if !tunneled => (
                hop.proxy_authorization
                    .as_ref()
                    .or(proxy.basic_auth.as_ref()),
                None,
            ),
            Some(_) => (None, hop.proxy_authorization.clone()),
            None => (None, None),
        };
        let request = build_hyper_request(hop, forward_auth).map_err(|e| {
            SendError::Io(format!(
                "Failed to build HTTP request for '{}': {e}",
                hop.url
            ))
        })?;
        let client = self.client(ClientKey {
            connect_timeout: hop.connect_timeout,
            tunnel_proxy_auth,
        });
        for _ in 0..MAX_REFUSAL_RETRIES {
            match client.request(request.clone()).await {
                Err(e) if refused_unprocessed(&e) => {}
                result => return result.map_err(|e| client_error(hop.url, &e)),
            }
        }
        client
            .request(request)
            .await
            .map_err(|e| client_error(hop.url, &e))
    }
}

/// The URI is absolute: the pooled client picks the connection from it, then
/// writes origin form to an origin and absolute form to a forward proxy, and
/// adds `Host` on HTTP/1.1.
fn build_hyper_request(
    hop: &Hop<'_, Proxy>,
    proxy_authorization: Option<&String>,
) -> ::http::Result<HttpRequest<Full<HyperBytes>>> {
    let mut request = HttpRequest::builder()
        .method(hop.method)
        .uri(hop.url.request_target());
    for (name, value) in &hop.headers {
        request = request.header(name, value);
    }
    if let Some(auth) = proxy_authorization {
        request = request.header(PROXY_AUTHORIZATION, auth);
    }
    request.body(Full::new(hop.body.clone()))
}

/// A body hyper reads from the connection, until `deadline`.
pub(crate) struct HyperBody {
    incoming: Incoming,
    deadline: Option<(Instant, Pin<Box<BexSleep>>)>,
}

impl BodyStream for HyperBody {
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Blob, StreamError>>> {
        // Past the deadline nothing more is read, even what already arrived.
        if let Some((deadline, _)) = &self.deadline
            && *deadline <= Instant::now()
        {
            return Poll::Ready(Some(Err(StreamError::Timeout)));
        }
        loop {
            match Pin::new(&mut self.incoming).poll_frame(cx) {
                Poll::Ready(Some(Ok(frame))) => {
                    // Trailers are not part of the body.
                    if let Ok(data) = frame.into_data() {
                        return Poll::Ready(Some(Ok(data)));
                    }
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Some(Err(StreamError::Io(e.to_string()))));
                }
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => break,
            }
        }
        match &mut self.deadline {
            Some((_, expired)) => expired
                .as_mut()
                .poll(cx)
                .map(|()| Some(Err(StreamError::Timeout))),
            None => Poll::Pending,
        }
    }

    fn is_done(&self) -> bool {
        self.incoming.is_end_stream()
    }

    fn len_hint(&self) -> Option<u64> {
        self.incoming.size_hint().exact()
    }
}

/// The body of a response on this target: read by hyper, or by the host where
/// `SysopPolicy::HostDelegated` is set.
pub(crate) enum LiveBody {
    Hyper(HyperBody),
    Host(HostBody),
}

impl From<HyperBody> for LiveBody {
    fn from(body: HyperBody) -> Self {
        Self::Hyper(body)
    }
}

impl From<HostBody> for LiveBody {
    fn from(body: HostBody) -> Self {
        Self::Host(body)
    }
}

impl BodyStream for LiveBody {
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Blob, StreamError>>> {
        match self {
            Self::Hyper(body) => body.poll_chunk(cx),
            Self::Host(body) => body.poll_chunk(cx),
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Self::Hyper(body) => body.is_done(),
            Self::Host(body) => body.is_done(),
        }
    }

    fn len_hint(&self) -> Option<u64> {
        match self {
            Self::Hyper(body) => body.len_hint(),
            Self::Host(body) => body.len_hint(),
        }
    }
}

/// How often a request the server refused unprocessed is sent again: reqwest's
/// default.
const MAX_REFUSAL_RETRIES: usize = 2;

/// Whether an HTTP/2 server turned the request away without processing it, so
/// sending it again is safe whatever its method (RFC 9113 §8.7): it refused
/// the stream, or was shutting the connection down cleanly. The rule reqwest
/// retries by.
fn refused_unprocessed(err: &hyper_util::client::legacy::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = source {
        if let Some(h2_err) = e.downcast_ref::<h2::Error>() {
            return h2_err.is_remote()
                && (h2_err.is_go_away() && h2_err.reason() == Some(h2::Reason::NO_ERROR)
                    || h2_err.is_reset() && h2_err.reason() == Some(h2::Reason::REFUSED_STREAM));
        }
        source = e.source();
    }
    false
}

impl crate::bindings::http::Server::Rust for Natives {
    async fn bind<'s>(
        cx: &mut AsyncCx<'s>,
        addr: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Server::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        server::bind(cx, addr).await
    }

    async fn _serve<'s>(
        cx: &mut AsyncCx<'s>,
        state: AsyncRoot<'s, ServerStateBindings::Instance>,
        handler: AsyncRoot<'s, Func<(ServerRequest::Instance,), Response::Instance>>,
        websocket: AsyncRoot<'s, Func<(ServerRequest::Instance,), Any>>,
        run_websocket: AsyncRoot<
            's,
            Func<
                (
                    crate::bindings::http::_Upgraded::Instance,
                    Func<(crate::bindings::ws::WebSocket::Instance,), ()>,
                ),
                (),
            >,
        >,
        tls_keys: Option<AsyncRoot<'s, TlsKeysBindings::Instance>>,
        allow_tls1_2: bool,
        tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
        allow_http1: bool,
        allow_http2: bool,
        max_body_size: i64,
        max_connections: i64,
        header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<std::convert::Infallible, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        server::serve(
            cx,
            state,
            handler,
            websocket,
            run_websocket,
            tls_keys,
            allow_tls1_2,
            tls_handshake_timeout_nanos,
            allow_http1,
            allow_http2,
            max_body_size,
            max_connections,
            header_read_timeout_nanos,
        )
        .await
    }
}

impl crate::bindings::http::TlsConfig::Rust for Natives {
    async fn _new<'s>(
        cx: &mut AsyncCx<'s>,
        cert_pem: AsyncRoot<'s, Bytes>,
        key_pem: AsyncRoot<'s, Bytes>,
        allow_tls1_2: bool,
        handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, TlsConfig::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        server::tls_config_new(
            cx,
            &cert_pem,
            &key_pem,
            allow_tls1_2,
            &handshake_timeout_nanos,
        )
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::items_after_statements, unsafe_code)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        collections::HashSet,
        future::Future,
        net::Shutdown,
        ptr,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        task::Waker,
    };

    use ::http::Method;
    use bex2_abi::{OSWorker, Runtime};
    use bex2_async_io::{AsyncTcpListener, spawn_native};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};
    use http_body_util::BodyExt as _;

    use super::*;
    use crate::{
        bindings::{
            OwnedThrow,
            http::_ResponseBody::{BytesError, Rust as _, TextError},
        },
        client::{BodyState, ClientRequest, HttpRequestError, SseReader, execute, open_sse},
        messages::SSE_ERROR_BODY_LIMIT,
    };

    fn buffered_body(bytes: Vec<u8>) -> crate::http::_ResponseBody {
        crate::http::_ResponseBody::new(BodyState::Buffered(bytes))
    }

    struct TestResponse {
        status_code: i64,
        headers: Vec<(String, String)>,
        url: String,
        body: crate::http::_ResponseBody,
    }

    async fn execute_http_request_with_options(
        method: Method,
        url: String,
        headers: Vec<(String, String)>,
        body: Option<String>,
        timeout: Option<Duration>,
        connect_timeout: Option<Duration>,
        transport: &RequestTransportOptions,
    ) -> Result<TestResponse, HttpRequestError> {
        let request = ClientRequest {
            method: method.to_string(),
            url,
            headers,
            body: body.unwrap_or_default(),
            timeout,
            connect_timeout,
        };
        let response = execute(transport, request).await?;
        Ok(TestResponse {
            status_code: response.status_code,
            headers: response.headers,
            url: response.url,
            body: crate::http::_ResponseBody::new(response.body),
        })
    }

    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    fn direct_transport() -> RequestTransportOptions {
        RequestTransportOptions::new(ProxyMatcher::builder().build(), None)
    }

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
        let _guard = TEST_SCHED_LOCK.lock().unwrap();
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

    /// Waits for what a server task sends when it is done. A task that panics
    /// drops its sender, which ends the wait.
    async fn server_result<T>(result: tokio::sync::oneshot::Receiver<T>) -> T {
        timeout(Duration::from_secs(5), result)
            .await
            .expect("the server task stalled")
            .expect("the server task panicked")
    }

    /// Takes the body a server sends for `response`, as `serve` does.
    fn serve_body(response: &crate::http::_ResponseBody) -> Option<server::ServerBody> {
        match &mut *response.state.lock().unwrap() {
            BodyState::Streaming(body) => body.receiver.take().map(server::streaming_body),
            _ => panic!("a streaming body"),
        }
    }

    #[test]
    fn streaming_body_hands_over_chunks_in_order_then_ends() {
        run_on_bex_scheduler(2, async {
            let response =
                crate::http::_ResponseBody::new(BodyState::Streaming(StreamingBody::new()));
            let mut body = serve_body(&response).expect("first serve");
            assert!(serve_body(&response).is_none(), "a body is served once");

            response.write(b"a".to_vec()).await.unwrap();
            let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
            assert_eq!(&first[..], b"a");
            response.write(b"b".to_vec()).await.unwrap();
            response.end().await.unwrap();
            response.end().await.unwrap(); // a no-op when already ended
            let second = body.frame().await.unwrap().unwrap().into_data().unwrap();
            assert_eq!(&second[..], b"b");
            assert!(body.frame().await.is_none(), "ended after the last chunk");
            let Err(OwnedThrow::Error(err)) = response.write(b"c".to_vec()).await else {
                panic!("a write after end fails");
            };
            assert_eq!(err.message, "streaming response has already been ended");

            // The connection going away fails the writer instead of blocking it.
            let hung_up =
                crate::http::_ResponseBody::new(BodyState::Streaming(StreamingBody::new()));
            drop(serve_body(&hung_up).unwrap());
            let Err(OwnedThrow::Error(err)) = hung_up.write(b"x".to_vec()).await else {
                panic!("a write after the client hung up fails");
            };
            assert!(err.message.contains("hung up"), "{}", err.message);

            // `end` is a no-op on any other body; `write` fails on it.
            let buffered = buffered_body(Vec::new());
            assert!(buffered.end().await.is_ok());
            assert!(buffered.write(Vec::new()).await.is_err());
        });
    }

    #[test]
    fn dropped_streaming_response_body_ends_its_stream() {
        run_on_bex_scheduler(2, async {
            let response =
                crate::http::_ResponseBody::new(BodyState::Streaming(StreamingBody::new()));
            let mut body = serve_body(&response).unwrap();
            drop(response);
            assert!(body.frame().await.is_none());
        });
    }

    #[test]
    fn buffered_response_body_text_and_bytes() {
        run_on_bex_scheduler(2, async {
            let body = buffered_body(b"hello http".to_vec());
            assert_eq!(body.text().await.unwrap(), "hello http");
            // Second read fails because body was consumed.
            assert!(matches!(body.bytes().await, Err(BytesError::Io(_))));

            let invalid_utf8 = buffered_body(vec![0xff, 0xfe]);
            assert!(matches!(invalid_utf8.text().await, Err(TextError::Io(_))));
        });
    }

    #[test]
    fn live_http_loopback_request_and_body_read() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let (done_tx, done) = tokio::sync::oneshot::channel();
            let _server = spawn_native(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf).await.unwrap();
                let resp = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/plain\r\n",
                    "X-Test: one\r\n",
                    "X-Test: two\r\n",
                    "Content-Length: 5\r\n",
                    "Connection: close\r\n",
                    "\r\n",
                    "hello"
                );
                stream.write_all(resp.as_bytes()).await.unwrap();
                let _ = stream.shutdown(Shutdown::Write);
                let _ = done_tx.send(());
            });

            let url = format!("http://{addr}/ping");
            let resp = execute_http_request_with_options(
                Method::GET,
                url,
                vec![("x-client".to_string(), "test".to_string())],
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
                &direct_transport(),
            )
            .await
            .unwrap_or_else(|_| panic!("HTTP loopback request failed"));

            assert_eq!(resp.status_code, 200);
            assert!(
                resp.headers
                    .iter()
                    .any(|(k, v)| k == "x-test" && v == "one, two")
            );
            assert_eq!(resp.body.text().await.unwrap(), "hello");
            server_result(done).await;
        });
    }

    #[test]
    fn live_http_redirect_and_timeout() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let (listener_tx, listener_rx) = tokio::sync::oneshot::channel();
            let _server = spawn_native(async move {
                // Hop 1: 302 redirect to /final
                let (s1, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = s1.read(&mut buf).await.unwrap();
                let r1 = concat!(
                    "HTTP/1.1 302 Found\r\n",
                    "Location: /final\r\n",
                    "Content-Length: 0\r\n",
                    "Connection: close\r\n",
                    "\r\n"
                );
                s1.write_all(r1.as_bytes()).await.unwrap();
                let _ = s1.shutdown(Shutdown::Write);

                // Hop 2: 200 OK
                let (s2, _) = listener.accept().await.unwrap();
                let _ = s2.read(&mut buf).await.unwrap();
                let r2 = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Length: 7\r\n",
                    "Connection: close\r\n",
                    "\r\n",
                    "arrived"
                );
                s2.write_all(r2.as_bytes()).await.unwrap();
                let _ = s2.shutdown(Shutdown::Write);

                let _ = listener_tx.send(listener);
            });

            let resp = execute_http_request_with_options(
                Method::GET,
                format!("http://{addr}/start"),
                Vec::new(),
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
                &direct_transport(),
            )
            .await
            .unwrap_or_else(|_| panic!("HTTP redirect request failed"));
            assert_eq!(resp.status_code, 200);
            assert_eq!(resp.url, format!("http://{addr}/final"));
            assert_eq!(resp.body.text().await.unwrap(), "arrived");

            // Still listening, but nothing answers any more. The server does not
            // wait for this request: on a busy machine it can time out before
            // it connects.
            let _listener = server_result(listener_rx).await;
            let timed_out = execute_http_request_with_options(
                Method::GET,
                format!("http://{addr}/slow"),
                Vec::new(),
                None,
                Some(Duration::from_millis(30)),
                None,
                &direct_transport(),
            )
            .await;
            assert!(matches!(timed_out, Err(HttpRequestError::Timeout { .. })));
        });
    }

    const TEST_CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBczCCARqgAwIBAgIUJAdJRAqrXGAa3I7HDs5+ocwAbbgwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAXMRUwEwYDVQQDDAxCZXgyIFRlc3QgQ0EwWTATBgcqhkjOPQIB\n\
BggqhkjOPQMBBwNCAAQ7oc2TDXhyBhXS21NI/ogIiDVCi6UQedYHV9QQNyFo2/TA\n\
Eh4rrgp83OSIImd8xbfaWxI65/uDCWFtgWDhCH2Ao0IwQDAdBgNVHQ4EFgQUvWfv\n\
QTNLbgSIhLbyOjUv1BK2DqswDwYDVR0TAQH/BAUwAwEB/zAOBgNVHQ8BAf8EBAMC\n\
AQYwCgYIKoZIzj0EAwIDRwAwRAIgGISEluzQTIDCtGaCNBOcdzuPIgXFuq5WfcF2\n\
HPwoGz4CIGNltnXdvgNg5iEV8hKCxwRxYOYpmq0TBqkDJ7TQaHkR\n\
-----END CERTIFICATE-----\n";

    const TEST_LEAF_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBgDCCASagAwIBAgIUUD8G5pQq26RarFcZTiEWQNm4N4AwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggq\n\
hkjOPQMBBwNCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0XJ+GE2IsGud30OukgIn/\n\
nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3o1EwTzAMBgNVHRMBAf8EAjAAMA4G\n\
A1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARggls\n\
b2NhbGhvc3SHBH8AAAEwCgYIKoZIzj0EAwIDSAAwRQIgSsIx2WWailIcH+omQNKf\n\
mEUvEJgBk1rfLe+J0DR3ZYoCIQCgQGBIqkCD+r8w5VP4nWGLGp0TAjOi0OCq6fi8\n\
8p5VwA==\n\
-----END CERTIFICATE-----\n";

    const TEST_LEAF_KEY_PEM: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgLOeiCPn5XT/HUgct\n\
JT/fPR6CiYaD7c9JszOrQ9SQ7OShRANCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0\n\
XJ+GE2IsGud30OukgIn/nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3\n\
-----END PRIVATE KEY-----\n";

    fn load_test_tls_configs() -> (Arc<rustls::ServerConfig>, Arc<ClientConfig>) {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let ca_certs: Vec<_> =
            rustls_pemfile::certs(&mut std::io::Cursor::new(TEST_CA_CERT_PEM.as_bytes()))
                .collect::<Result<_, _>>()
                .unwrap();
        let leaf_certs: Vec<_> =
            rustls_pemfile::certs(&mut std::io::Cursor::new(TEST_LEAF_CERT_PEM.as_bytes()))
                .collect::<Result<_, _>>()
                .unwrap();
        let key =
            rustls_pemfile::private_key(&mut std::io::Cursor::new(TEST_LEAF_KEY_PEM.as_bytes()))
                .unwrap()
                .unwrap();

        let mut server_cfg = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(leaf_certs, key)
            .unwrap();
        server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];

        let mut roots = RootCertStore::empty();
        for cert in ca_certs {
            roots.add(cert).unwrap();
        }
        let mut client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        (Arc::new(server_cfg), Arc::new(client_cfg))
    }

    async fn read_headers<S: hyper::rt::Read + Unpin>(io: &mut S) -> String {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            let n = std::future::poll_fn(|cx| {
                let mut rbuf = hyper::rt::ReadBuf::new(&mut byte[..]);
                match std::pin::Pin::new(&mut *io).poll_read(cx, rbuf.unfilled()) {
                    std::task::Poll::Pending => std::task::Poll::Pending,
                    std::task::Poll::Ready(Ok(())) => {
                        std::task::Poll::Ready(Ok(rbuf.filled().len()))
                    }
                    std::task::Poll::Ready(Err(e)) => std::task::Poll::Ready(Err(e)),
                }
            })
            .await
            .unwrap();
            assert!(n > 0, "unexpected EOF reading headers");
            buf.push(byte[0]);
        }
        String::from_utf8(buf).unwrap()
    }

    async fn serve_once(listener: &AsyncTcpListener, resp: &str) -> String {
        let (mut s, _) = listener.accept().await.unwrap();
        let req = read_headers(&mut s).await;
        s.write_all(resp.as_bytes()).await.unwrap();
        let _ = s.shutdown(Shutdown::Write);
        req
    }

    async fn send_direct(
        method: Method,
        url: String,
        headers: Vec<(String, String)>,
        body: Option<&str>,
    ) -> String {
        let r = execute_http_request_with_options(
            method,
            url,
            headers,
            body.map(str::to_string),
            Some(Duration::from_secs(5)),
            None,
            &direct_transport(),
        )
        .await
        .unwrap_or_else(|_| panic!("direct HTTP request failed"));
        r.body.text().await.unwrap()
    }

    /// Proxy identity compares hostnames case-insensitively with effective port + TLS flag.
    #[test]
    fn a_proxy_is_the_same_whatever_the_case_of_its_host() {
        let proxy = |addr: &str, use_tls| {
            Proxy(ProxyTarget {
                host: addr.into(),
                connect_addr: addr.into(),
                use_tls,
                basic_auth: None,
            })
        };
        assert!(proxy("PROXY.LOCAL:8080", false) == proxy("proxy.local:8080", false));
        assert!(proxy("proxy.local:8080", false) != proxy("proxy.local:8080", true));
        assert!(proxy("proxy.local:8080", false) != proxy("proxy.local:8081", false));
    }

    #[test]
    fn live_http_303_and_userinfo_auth_redirects() {
        let seen = run_on_bex_scheduler(2, async {
            let l1 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a1 = l1.local_addr().unwrap();
            let l2 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a2 = l2.local_addr().unwrap();

            let (captured_tx, captured) = tokio::sync::oneshot::channel();
            let _server = spawn_native(async move {
                let r303 = "HTTP/1.1 303 See Other\r\nLocation: /dest\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let r200_head = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n";
                let r200_ok = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                let r_same = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://bob:newpass@{a1}/same\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let r_cross = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{a2}/cross\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );

                let requests = vec![
                    serve_once(&l1, r303).await,
                    serve_once(&l1, r200_head).await,
                    serve_once(&l1, r303).await,
                    serve_once(&l1, r200_ok).await,
                    serve_once(&l1, &r_same).await,
                    serve_once(&l1, &r_cross).await,
                    serve_once(&l2, r200_ok).await,
                    serve_once(&l1, r200_ok).await,
                ];
                let _ = captured_tx.send(requests);
            });

            assert_eq!(
                send_direct(Method::HEAD, format!("http://{a1}/r303"), vec![], None).await,
                ""
            );
            assert_eq!(
                send_direct(
                    Method::POST,
                    format!("http://{a1}/r303"),
                    vec![("content-type".into(), "text/plain".into())],
                    Some("payload")
                )
                .await,
                "ok"
            );
            assert_eq!(
                send_direct(
                    Method::GET,
                    format!("http://alice:s%3Aecret@{a1}/start"),
                    vec![],
                    None
                )
                .await,
                "ok"
            );
            assert_eq!(
                send_direct(
                    Method::GET,
                    format!("http://alice:secret@{a1}/explicit"),
                    vec![("Authorization".into(), "Bearer custom".into())],
                    None
                )
                .await,
                "ok"
            );

            server_result(captured).await
        });

        assert_eq!(seen[0].lines().next(), Some("HEAD /r303 HTTP/1.1"));
        assert_eq!(seen[1].lines().next(), Some("HEAD /dest HTTP/1.1"));
        assert_eq!(seen[2].lines().next(), Some("POST /r303 HTTP/1.1"));
        assert_eq!(seen[3].lines().next(), Some("GET /dest HTTP/1.1"));
        assert!(
            seen[4]
                .to_ascii_lowercase()
                .contains("authorization: basic ywxpy2u6czply3jlda==")
        );
        assert!(
            seen[5]
                .to_ascii_lowercase()
                .contains("authorization: basic ym9iom5ld3bhc3m=")
        );
        assert!(!seen[6].to_ascii_lowercase().contains("authorization:"));
        assert!(
            seen[7]
                .to_ascii_lowercase()
                .contains("authorization: bearer custom")
        );
    }

    #[test]
    fn live_http_proxy_and_tls_connect_tunnel() {
        let (http_req, connect_req, origin_req) = run_on_bex_scheduler(2, async {
            let (server_tls, client_tls) = load_test_tls_configs();
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let (captured_tx, captured) = tokio::sync::oneshot::channel();
            let _proxy = spawn_native(async move {
                let req_http = serve_once(
                    &proxy_listener,
                    "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhttp-proxy",
                )
                .await;

                // HTTPS via https:// TLS proxy + 100 Continue + 200 CONNECT + origin TLS
                let (s_conn, _) = proxy_listener.accept().await.unwrap();
                let mut proxy_tls = TlsStream::accept(s_conn, Arc::clone(&server_tls))
                    .await
                    .unwrap();
                let req_connect = read_headers(&mut proxy_tls).await;
                proxy_tls
                    .write_all(
                        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 Connection Established\r\n\r\n",
                    )
                    .await
                    .unwrap();
                let mut origin_tls = TlsStream::accept(proxy_tls, server_tls).await.unwrap();
                let req_origin = read_headers(&mut origin_tls).await;
                origin_tls
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhttps-proxy")
                    .await
                    .unwrap();
                // Fails if the client, which has the whole response by now,
                // closed the connection first.
                let _ = origin_tls.shutdown().await;

                let _ = captured_tx.send((req_http, req_connect, req_origin));
            });

            let t = Some(Duration::from_secs(5));
            let r1 = execute_http_request_with_options(
                Method::GET,
                "http://origin.test:8080/hello?x=1#frag".into(),
                vec![],
                None,
                t,
                Some(Duration::from_secs(2)),
                &RequestTransportOptions::new(
                    ProxyMatcher::builder()
                        .http(format!("http://puser:ppass@{proxy_addr}"))
                        .build(),
                    None,
                ),
            )
            .await
            .unwrap_or_else(|_| panic!("HTTP via proxy failed"));
            assert_eq!(r1.body.text().await.unwrap(), "http-proxy");

            let r2 = execute_http_request_with_options(
                Method::GET,
                "https://localhost:443/secure".into(),
                vec![(
                    "Proxy-Authorization".into(),
                    "Basic c2VjcmV0OnByb3h5".into(),
                )],
                None,
                t,
                Some(Duration::from_secs(2)),
                &RequestTransportOptions::new(
                    ProxyMatcher::builder()
                        .https(format!("https://puser:ppass@{proxy_addr}"))
                        .build(),
                    Some(client_tls),
                ),
            )
            .await
            .unwrap_or_else(|_| panic!("HTTPS via TLS CONNECT proxy failed"));
            assert_eq!(r2.body.text().await.unwrap(), "https-proxy");

            server_result(captured).await
        });

        assert!(http_req.starts_with("GET http://origin.test:8080/hello?x=1 HTTP/1.1\r\n"));
        assert!(
            http_req
                .to_ascii_lowercase()
                .contains("proxy-authorization: basic chvzzxi6chbhc3m=")
        );
        assert!(connect_req.starts_with("CONNECT localhost:443 HTTP/1.1\r\n"));
        assert!(
            connect_req
                .to_ascii_lowercase()
                .contains("proxy-authorization: basic c2vjcmv0onbyb3h5")
        );
        assert!(origin_req.starts_with("GET /secure HTTP/1.1\r\n"));
        assert!(
            !origin_req
                .to_ascii_lowercase()
                .contains("proxy-authorization:")
        );
    }

    /// Requests with the same connect limit share keep-alive connections
    /// whatever their total limits; a different connect limit gets its own;
    /// a response body dropped unread does not wedge the pool.
    ///
    /// Not that sequential requests use ONE connection: the pool takes a
    /// connection back in a task of its own, and a request that starts before
    /// that task runs opens another.
    #[test]
    fn pooled_connections_are_shared_per_connect_limit() {
        let (first_limit, other_limit, after_drop) = run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            // Answers every request with the number of the connection it came on.
            let server = spawn_native(async move {
                for connection in 0usize.. {
                    let Ok((stream, _)) = listener.accept().await else {
                        return;
                    };
                    let conn = spawn_native(async move {
                        let service = hyper::service::service_fn(|_req| async move {
                            Ok::<_, std::convert::Infallible>(HttpResponse::new(Full::new(
                                HyperBytes::from(connection.to_string()),
                            )))
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(stream, service)
                            .await;
                    });
                    drop(conn);
                }
            });

            let transport = direct_transport();
            let url = format!("http://{addr}/");
            let send = |total: u64, connect: u64| {
                execute_http_request_with_options(
                    Method::GET,
                    url.clone(),
                    Vec::new(),
                    None,
                    Some(Duration::from_secs(total)),
                    Some(Duration::from_secs(connect)),
                    &transport,
                )
            };
            // The connections that served requests with this connect limit, each
            // with a total limit of its own, up to the first one used again.
            let until_reused = |connect: u64| {
                let send = &send;
                async move {
                    let mut used = HashSet::new();
                    for total in 5..105 {
                        let resp = send(total, connect)
                            .await
                            .unwrap_or_else(|_| panic!("pooled request failed"));
                        if !used.insert(resp.body.text().await.unwrap()) {
                            return Some(used);
                        }
                    }
                    None
                }
            };

            let first_limit = until_reused(2).await;
            let other_limit = until_reused(3).await;

            // Drop a live body unread, then the pool still reuses connections.
            drop(
                send(5, 2)
                    .await
                    .unwrap_or_else(|_| panic!("request failed")),
            );
            let after_drop = until_reused(2).await;

            server.cancel();
            (first_limit, other_limit, after_drop)
        });
        let first_limit = first_limit.expect("one connect limit shares connections");
        let other_limit = other_limit.expect("another connect limit shares connections");
        assert!(
            first_limit.is_disjoint(&other_limit),
            "a connect limit has connections of its own: {first_limit:?}, {other_limit:?}"
        );
        assert!(after_drop.is_some(), "an unread body wedged the pool");
    }

    #[test]
    fn live_shared_connect_timeout_across_tcp_connect_and_tls() {
        let (res, elapsed) = run_on_bex_scheduler(2, async {
            let (_server_tls, client_tls) = load_test_tls_configs();
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);
            let slow_proxy = spawn_native(async move {
                let _done = StopOnDrop(done_bg);
                let (mut s, _) = proxy_listener.accept().await.unwrap();
                let _ = read_headers(&mut s).await;
                bex2_async_io::sleep(Duration::from_millis(700)).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await;
                bex2_async_io::sleep(Duration::from_millis(1200)).await;
                let _ = s.shutdown(Shutdown::Both);
            });

            let start = Instant::now();
            let res = execute_http_request_with_options(
                Method::GET,
                "https://localhost:443/slow-tls".into(),
                vec![],
                None,
                None,
                Some(Duration::from_secs(1)),
                &RequestTransportOptions::new(
                    ProxyMatcher::builder()
                        .https(format!("http://{proxy_addr}"))
                        .build(),
                    Some(client_tls),
                ),
            )
            .await;
            let elapsed = start.elapsed();

            let wait_start = Instant::now();
            while !done.load(Ordering::Acquire) && wait_start.elapsed() < Duration::from_secs(2) {
                bex2_async_io::sleep(Duration::from_millis(2)).await;
            }
            slow_proxy.cancel();
            (res, elapsed)
        });

        assert!(matches!(
            res,
            Err(HttpRequestError::Timeout {
                timeout_type: "connect_timeout",
                ..
            })
        ));
        // A limit per step would end 1 second after the proxy answers, at 1.7.
        assert!(
            elapsed < Duration::from_millis(1600),
            "shared connect deadline exceeded: {elapsed:?}"
        );
    }

    #[test]
    fn an_address_that_used_up_its_share_is_a_connect_timeout() {
        let limit = Duration::from_secs(10);
        let timed_out = std::io::Error::from(std::io::ErrorKind::TimedOut);
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        let from = ConnectError::from_tcp;
        assert!(matches!(from(&timed_out, Some(limit)), ConnectError::TimedOut(l) if l == limit));
        assert!(matches!(from(&timed_out, None), ConnectError::Tcp(_)));
        assert!(matches!(from(&refused, Some(limit)), ConnectError::Tcp(_)));
    }

    /// A request whose total limit has already passed opens no connection.
    #[test]
    fn no_request_starts_after_the_total_limit() {
        let (message, accepted) = run_on_bex_scheduler(2, async {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let res = execute_http_request_with_options(
                Method::GET,
                format!("http://{addr}/"),
                Vec::new(),
                None,
                Some(Duration::ZERO),
                None,
                &direct_transport(),
            )
            .await;
            bex2_async_io::sleep(Duration::from_millis(50)).await;
            let Err(HttpRequestError::Timeout {
                message,
                timeout_type: "timeout",
                ..
            }) = res
            else {
                panic!("expected the total timeout")
            };
            (message, listener.accept().is_ok())
        });
        assert!(message.contains("timed out"), "{message}");
        assert!(!accepted, "a connection was opened");
    }

    /// An HTTP/2 request the server refuses unprocessed is sent up to twice
    /// more; any other reset is an error at once.
    #[test]
    fn refused_http2_requests_are_retried() {
        let seen = run_on_bex_scheduler(2, async {
            let mut seen = Vec::new();
            for (reason, refusals) in [
                (h2::Reason::REFUSED_STREAM, 2),
                (h2::Reason::REFUSED_STREAM, 3),
                (h2::Reason::INTERNAL_ERROR, 1),
            ] {
                let (server_tls, client_tls) = load_test_tls_configs();
                let mut server_tls = (*server_tls).clone();
                server_tls.alpn_protocols = vec![b"h2".to_vec()];
                let server_tls = Arc::new(server_tls);
                let mut client_tls = (*client_tls).clone();
                client_tls.alpn_protocols = vec![b"h2".to_vec()];

                let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let requests = Arc::new(AtomicUsize::new(0));
                let requests_bg = Arc::clone(&requests);
                let server = spawn_native(async move {
                    let (tcp, _) = listener.accept().await.unwrap();
                    let tls = TlsStream::accept(tcp, server_tls).await.unwrap();
                    let service = hyper::service::service_fn(move |_req| {
                        let nth = requests_bg.fetch_add(1, Ordering::AcqRel);
                        async move {
                            if nth < refusals {
                                Err(h2::Error::from(reason))
                            } else {
                                Ok(HttpResponse::new(Full::new(HyperBytes::from_static(b"ok"))))
                            }
                        }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(BexHyperExecutor::new())
                        .serve_connection(tls, service)
                        .await;
                });
                let res = execute_http_request_with_options(
                    Method::POST,
                    format!("https://localhost:{port}/"),
                    Vec::new(),
                    Some("body".into()),
                    Some(Duration::from_secs(5)),
                    None,
                    &RequestTransportOptions::new(
                        ProxyMatcher::builder().build(),
                        Some(Arc::new(client_tls)),
                    ),
                )
                .await;
                seen.push((res.is_ok(), requests.load(Ordering::Acquire)));
                server.cancel();
            }
            seen
        });
        assert_eq!(seen, [(true, 3), (false, 3), (false, 1)]);
    }

    /// A request that resumes after both limits passed names the one that
    /// passed first.
    #[test]
    fn the_timeout_that_passed_first_is_reported() {
        let seen = run_on_bex_scheduler(2, async {
            let mut seen = Vec::new();
            for (total, connect) in [(100, 150), (150, 100)] {
                // Accepts the connection but never answers the `CONNECT`.
                let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let proxy_addr = proxy.local_addr().unwrap();
                let transport = RequestTransportOptions::new(
                    ProxyMatcher::builder()
                        .https(format!("http://{proxy_addr}"))
                        .build(),
                    None,
                );
                let request = Box::pin(execute_http_request_with_options(
                    Method::GET,
                    "https://localhost:443/".into(),
                    vec![],
                    None,
                    Some(Duration::from_millis(total)),
                    Some(Duration::from_millis(connect)),
                    &transport,
                ));
                let wait = Box::pin(bex2_async_io::sleep(Duration::from_millis(30)));
                let futures::future::Either::Right(((), request)) =
                    futures::future::select(request, wait).await
                else {
                    panic!("the request ended early");
                };
                // Block the task itself, so it resumes after both limits.
                std::thread::sleep(Duration::from_millis(250));
                seen.push(match request.await {
                    Err(HttpRequestError::Timeout {
                        timeout_type,
                        duration,
                        ..
                    }) => (timeout_type, duration),
                    _ => panic!("expected a timeout"),
                });
            }
            seen
        });
        let limit = Some(Duration::from_millis(100));
        assert_eq!(seen, [("timeout", limit), ("connect_timeout", limit)]);
    }

    #[test]
    fn reading_a_streaming_body_never_changes_its_state() {
        let response = crate::http::_ResponseBody::new(BodyState::Streaming(StreamingBody::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&response.state);
        let stop_bg = Arc::clone(&stop);
        // Another thread keeps checking the body while `text` fails on it:
        // it must never see anything but `Streaming`.
        let watcher = std::thread::spawn(move || {
            let mut seen_other = false;
            while !stop_bg.load(Ordering::Acquire) {
                let s = state.lock().unwrap();
                seen_other |= !matches!(*s, BodyState::Streaming(_));
            }
            seen_other
        });
        for _ in 0..20_000 {
            let fut = std::pin::pin!(response.text());
            match fut.poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(Err(TextError::Io(io))) => {
                    assert!(io.message.contains("streaming"), "{}", io.message);
                }
                _ => panic!("reading a streaming body must fail at once"),
            }
        }
        stop.store(true, Ordering::Release);
        assert!(!watcher.join().unwrap(), "the body left `Streaming`");
    }

    fn describe_sse(res: &Result<Option<String>, HttpRequestError>) -> String {
        match res {
            Ok(None) => "None".to_string(),
            Ok(Some(batch)) => format!("Some({batch})"),
            Err(HttpRequestError::Io(m)) => format!("Io({m})"),
            Err(HttpRequestError::Timeout { message, .. }) => format!("Timeout({message})"),
        }
    }

    /// Serves one chunked response on `listener`: `head` is the status line
    /// and headers, then each of `chunks` after its delay. The connection
    /// stays open until `release` is set.
    fn serve_chunked(
        listener: AsyncTcpListener,
        head: &'static str,
        chunks: Vec<(Duration, Vec<u8>)>,
        release: Arc<AtomicBool>,
    ) -> bex2_async_io::NativeTaskHandle {
        spawn_native(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = read_headers(&mut s).await;
            s.write_all(head.as_bytes()).await.unwrap();
            for (delay, data) in chunks {
                bex2_async_io::sleep(delay).await;
                let mut framed = format!("{:x}\r\n", data.len()).into_bytes();
                framed.extend_from_slice(&data);
                framed.extend_from_slice(b"\r\n");
                s.write_all(&framed).await.unwrap();
            }
            while !release.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    const SSE_HEAD: &str = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Transfer-Encoding: chunked\r\n",
        "\r\n"
    );

    async fn open_test_sse(
        addr: std::net::SocketAddr,
        total_timeout: Option<Duration>,
    ) -> Arc<SseReader> {
        let resp = execute_http_request_with_options(
            Method::GET,
            format!("http://{addr}/events"),
            Vec::new(),
            None,
            total_timeout,
            Some(Duration::from_secs(2)),
            &direct_transport(),
        )
        .await
        .unwrap_or_else(|_| panic!("SSE request failed"));
        let state = std::mem::replace(&mut *resp.body.state.lock().unwrap(), BodyState::Consumed);
        assert!(matches!(state, BodyState::Live { .. }), "a live body");
        Arc::new(SseReader::new(state, &resp.headers))
    }

    /// Starts `count` concurrent `next` calls, each reporting its result.
    fn spawn_readers(
        inner: &Arc<SseReader>,
        count: usize,
    ) -> (
        Arc<Mutex<Vec<String>>>,
        Vec<bex2_async_io::NativeTaskHandle>,
    ) {
        let results = Arc::new(Mutex::new(Vec::new()));
        let tasks = (0..count)
            .map(|_| {
                let (inner, results) = (Arc::clone(inner), Arc::clone(&results));
                spawn_native(async move {
                    let res = describe_sse(&inner.next().await);
                    results.lock().unwrap().push(res);
                })
            })
            .collect();
        (results, tasks)
    }

    /// Waits up to 5 seconds for `count` results.
    async fn wait_for_results(results: &Mutex<Vec<String>>, count: usize) -> Vec<String> {
        let start = Instant::now();
        loop {
            let seen = results.lock().unwrap().clone();
            if seen.len() >= count || start.elapsed() > Duration::from_secs(5) {
                return seen;
            }
            bex2_async_io::sleep(Duration::from_millis(5)).await;
        }
    }

    #[test]
    fn sse_close_ends_every_waiting_next() {
        let results = run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let release = Arc::new(AtomicBool::new(false));
            let _server = serve_chunked(listener, SSE_HEAD, Vec::new(), Arc::clone(&release));

            // No timeout and a quiet stream: only `close` can end the wait.
            let inner = open_test_sse(addr, None).await;
            let (results, _tasks) = spawn_readers(&inner, 3);
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            assert!(results.lock().unwrap().is_empty());

            inner.close();
            let seen = wait_for_results(&results, 3).await;
            release.store(true, Ordering::Release);
            seen
        });
        assert_eq!(results, ["None"; 3]);
    }

    #[test]
    fn sse_concurrent_nexts_each_get_a_batch() {
        let mut results = run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let release = Arc::new(AtomicBool::new(false));
            let gap = Duration::from_millis(100);
            let _server = serve_chunked(
                listener,
                SSE_HEAD,
                vec![
                    (gap, b"data: one\n\n".to_vec()),
                    (gap, b"data: two\n\n".to_vec()),
                ],
                Arc::clone(&release),
            );
            let inner = open_test_sse(addr, None).await;
            let (results, _tasks) = spawn_readers(&inner, 2);
            let seen = wait_for_results(&results, 2).await;
            release.store(true, Ordering::Release);
            seen
        });
        results.sort();
        assert_eq!(results.len(), 2, "{results:?}");
        assert!(results[0].contains("\"one\""), "{results:?}");
        assert!(results[1].contains("\"two\""), "{results:?}");
    }

    #[test]
    fn sse_reads_no_new_frame_after_the_deadline() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let release = Arc::new(AtomicBool::new(false));
            let _server = serve_chunked(
                listener,
                SSE_HEAD,
                vec![
                    (Duration::ZERO, b"data: one\n\n".to_vec()),
                    (Duration::from_millis(30), b"data: two\n\n".to_vec()),
                ],
                Arc::clone(&release),
            );

            let limit = Duration::from_millis(250);
            let inner = open_test_sse(addr, Some(limit)).await;
            let deadline = Instant::now() + limit;
            let first = describe_sse(&inner.next().await);
            assert!(first.contains("\"one\""), "{first}");

            // "two" arrives well before the deadline but is not read until
            // after it.
            while Instant::now() < deadline + Duration::from_millis(20) {
                bex2_async_io::sleep(Duration::from_millis(10)).await;
            }
            // An event parsed before the deadline is still handed out.
            inner.push_parsed(crate::sse::SseEvent {
                event: "message".to_string(),
                data: "parsed".to_string(),
                id: None,
            });
            let parsed = describe_sse(&inner.next().await);
            assert!(parsed.contains("\"parsed\""), "{parsed}");
            let late = describe_sse(&inner.next().await);
            assert!(late.starts_with("Timeout("), "{late}");
            assert_eq!(describe_sse(&inner.next().await), "None");

            // A closed stream stays `null` past its deadline.
            inner.close();
            assert_eq!(describe_sse(&inner.next().await), "None");
            release.store(true, Ordering::Release);
        });
    }

    #[test]
    fn sse_error_preview_stops_at_the_limit() {
        run_on_bex_scheduler(2, async {
            for (chunked, want_truncated) in [(true, true), (false, false)] {
                let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let release = Arc::new(AtomicBool::new(false));
                let release_bg = Arc::clone(&release);
                // Exactly the limit, with the body left open.
                let _server = spawn_native(async move {
                    let (mut s, _) = listener.accept().await.unwrap();
                    let _ = read_headers(&mut s).await;
                    let mut out = if chunked {
                        format!(
                            "HTTP/1.1 500 Oops\r\nTransfer-Encoding: chunked\r\n\r\n{SSE_ERROR_BODY_LIMIT:x}\r\n"
                        )
                    } else {
                        format!(
                            "HTTP/1.1 500 Oops\r\nContent-Length: {SSE_ERROR_BODY_LIMIT}\r\n\r\n"
                        )
                    }
                    .into_bytes();
                    out.extend(std::iter::repeat_n(b'x', SSE_ERROR_BODY_LIMIT));
                    if chunked {
                        out.extend_from_slice(b"\r\n");
                    }
                    s.write_all(&out).await.unwrap();
                    while !release_bg.load(Ordering::Acquire) {
                        bex2_async_io::sleep(Duration::from_millis(5)).await;
                    }
                });

                let started = Instant::now();
                let request = ClientRequest {
                    method: "GET".to_string(),
                    url: format!("http://{addr}/events"),
                    headers: Vec::new(),
                    body: String::new(),
                    timeout: Some(Duration::from_secs(3)),
                    connect_timeout: Some(Duration::from_secs(2)),
                };
                let Err(HttpRequestError::Io(message)) =
                    open_sse(&direct_transport(), request).await
                else {
                    panic!("the preview failed after {:?}", started.elapsed());
                };
                assert!(started.elapsed() < Duration::from_secs(1));
                let quoted = message
                    .strip_prefix("SSE request failed with status 500: ")
                    .unwrap_or_else(|| panic!("{message}"));
                let bytes = quoted.trim_end_matches("... (truncated)");
                assert_eq!(bytes.len(), SSE_ERROR_BODY_LIMIT);
                assert_eq!(
                    bytes.len() < quoted.len(),
                    want_truncated,
                    "chunked: {chunked}"
                );
                release.store(true, Ordering::Release);
            }
        });
    }

    #[test]
    fn sse_native_decodes_chunked_aws_eventstream() {
        const EVENTSTREAM_HEAD: &str = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/vnd.amazon.eventstream\r\n",
            "Transfer-Encoding: chunked\r\n",
            "\r\n"
        );
        let f1 = crate::sse::encode_test_eventstream_frame(
            &[
                (":event-type", "contentBlockDelta"),
                (":content-type", "application/json"),
                (":message-type", "event"),
            ],
            br#"{"delta":{"text":"hello"}}"#,
        );
        let f2 = crate::sse::encode_test_eventstream_frame(
            &[(":event-type", "messageStop"), (":message-type", "event")],
            br#"{"stopReason":"end_turn"}"#,
        );
        let mut combined = f1.clone();
        combined.extend_from_slice(&f2);
        // Split right inside the first frame's prelude and mid-payload.
        let split1 = 7;
        let split2 = f1.len() + 10;

        let batches = run_on_bex_scheduler(2, async move {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let _server = spawn_native(async move {
                let (mut s, _) = listener.accept().await.unwrap();
                let _ = read_headers(&mut s).await;
                s.write_all(EVENTSTREAM_HEAD.as_bytes()).await.unwrap();
                for part in [
                    &combined[..split1],
                    &combined[split1..split2],
                    &combined[split2..],
                ] {
                    let mut framed = format!("{:x}\r\n", part.len()).into_bytes();
                    framed.extend_from_slice(part);
                    framed.extend_from_slice(b"\r\n");
                    s.write_all(&framed).await.unwrap();
                    bex2_async_io::sleep(Duration::from_millis(5)).await;
                }
                s.write_all(b"0\r\n\r\n").await.unwrap();
            });

            let inner = open_test_sse(addr, Some(Duration::from_secs(5))).await;
            let mut out = Vec::new();
            loop {
                match inner.next().await {
                    Ok(Some(batch)) => out.push(batch),
                    Ok(None) => break,
                    Err(err) => panic!("unexpected SSE error: {}", describe_sse(&Err(err))),
                }
            }
            out
        });

        let joined = batches.join("");
        assert!(
            joined.contains(r#""event":"contentBlockDelta""#),
            "missing delta event: {joined}"
        );
        assert!(
            joined.contains(r#"\"text\":\"hello\""#),
            "missing delta payload: {joined}"
        );
        assert!(
            joined.contains(r#""event":"messageStop""#),
            "missing stop event: {joined}"
        );
    }
}
