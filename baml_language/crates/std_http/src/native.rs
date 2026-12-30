//! `baml.http` on the operating system: hyper over `bex2_async_io` TCP and
//! rustls.

#![allow(clippy::used_underscore_items)]

use std::{
    collections::HashMap,
    ffi::OsString,
    future::poll_fn,
    pin::Pin,
    str::FromStr as _,
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
    task::{Context, Poll},
    time::{Duration, Instant},
};

use ::http::{
    HeaderName, HeaderValue, Method, Request as HttpRequest, Response as HttpResponse, StatusCode,
    Uri,
    header::{ACCEPT, AUTHORIZATION, COOKIE, HOST, LOCATION, PROXY_AUTHORIZATION, REFERER},
};
use baml_native_rt::{Any, AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Func, Map, Str};
use bex2_async_io::{
    AsyncTcpStream, BexHyperExecutor, BexHyperTimer, ConnectDeadline, MaybeTlsStream, TlsStream,
    proxy::{
        ProxyMatcher, ProxyTarget, basic_auth_from_url, establish_http_proxy_tunnel,
        format_host_port, resolve_proxy, sanitize_url,
    },
    server_name_from_host, timeout,
};
use bytes::Bytes as HyperBytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Body as _, Incoming};
use hyper_util::client::legacy::{
    Client,
    connect::{Connected, Connection},
};
use rustls::{ClientConfig, RootCertStore};
use tokio_util::sync::CancellationToken;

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
    },
    collect_response_headers, duration_to_owned,
    messages::SSE_ERROR_BODY_LIMIT,
    optional_timeout_from_le_bytes,
    sse::{SseEvent, StreamDecoder},
};

/// Validates and parses an HTTP method for `baml.http.{op}`.
fn parse_http_method(method: &str) -> Result<Method, String> {
    if method.is_empty() {
        return Err(crate::messages::NO_METHOD.to_string());
    }
    Method::from_str(method).map_err(|e| format!("Invalid HTTP method '{method}': {e}"))
}

/// `url` without its username and password, as `Response.url` and every error
/// message show it. They end up in logs.
fn without_credentials(url: &url::Url) -> url::Url {
    let mut shown = url.clone();
    let _ = shown.set_username("");
    let _ = shown.set_password(None);
    shown
}

/// Parses an HTTP URL and validates that its scheme is `http` or `https`.
fn validate_http_url(url_str: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(url_str).map_err(|e| {
        // It did not parse, so anything before an `@` may be a password.
        let shown = url_str.rsplit_once('@').map_or(url_str, |(_, rest)| rest);
        format!("Failed to build HTTP request for '{shown}': {e}")
    })?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!(
            "HTTP request to '{}' failed: unsupported URL scheme '{other}'",
            without_credentials(&parsed)
        )),
    }
}

/// Policy for proxy-only headers (`Proxy-Authorization`) during validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyHeaderPolicy {
    /// Drop `Proxy-Authorization` before validating its value (origin-bound requests).
    Strip,
    /// Validate and preserve `Proxy-Authorization` (forward-proxy requests).
    Preserve,
}

/// Validates HTTP header names and values, applying `proxy_policy` to
/// `Proxy-Authorization` before parsing its value.
fn validate_http_headers(
    headers: &[(String, String)],
    proxy_policy: ProxyHeaderPolicy,
) -> Result<Vec<(HeaderName, HeaderValue)>, String> {
    let mut out = Vec::with_capacity(headers.len());
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| format!("Invalid HTTP header name '{k}': {e}"))?;
        if name == PROXY_AUTHORIZATION && proxy_policy == ProxyHeaderPolicy::Strip {
            continue;
        }
        let val = HeaderValue::from_str(v)
            .map_err(|e| format!("Invalid HTTP header value for '{k}': {e}"))?;
        out.push((name, val));
    }
    Ok(out)
}

const MAX_REDIRECTS: usize = 10;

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

pub struct Natives;

pub(crate) enum ResponseBodyState {
    Live(Incoming),
    /// A response body streamed from a native host sysop override (`HostDelegated`).
    Host(crate::fetch::BodyState),
    Buffered(Vec<u8>),
    /// A server response built with `Response.new_streaming`.
    Streaming(StreamingBody),
    Consumed,
}

pub(crate) enum SseBackend {
    Native(Arc<Mutex<SseInner>>),
    Host(Arc<Mutex<crate::fetch::SseInner>>),
}

/// Backs a [`ResponseBodyState::Streaming`] body, as `StreamingBody` backs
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

pub mod http {
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    use hyper::body::Incoming;

    use super::ResponseBodyState;

    pub struct _ResponseBody {
        pub(crate) state: Arc<Mutex<ResponseBodyState>>,
        pub(crate) deadline: Option<Instant>,
        pub(crate) total_timeout: Option<std::time::Duration>,
    }

    impl _ResponseBody {
        pub(crate) fn from_live(
            body: Incoming,
            deadline: Option<Instant>,
            total_timeout: Option<std::time::Duration>,
        ) -> Self {
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Live(body))),
                deadline,
                total_timeout,
            }
        }

        pub(crate) fn from_host(body: crate::fetch::BodyState) -> Self {
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Host(body))),
                deadline: None,
                total_timeout: None,
            }
        }

        pub(crate) fn from_buffered(bytes: Vec<u8>) -> Self {
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Buffered(bytes))),
                deadline: None,
                total_timeout: None,
            }
        }
    }

    pub struct _SseState {
        pub(crate) inner: super::SseBackend,
    }

    pub struct _ServerState {
        pub(crate) inner: super::server::ServerStateInner,
    }

    pub struct _TlsKeys {
        pub(crate) keys: super::server::TlsKeys,
    }

    pub use super::server::_Upgraded;

    impl _ResponseBody {
        /// The body of `Response.new_streaming`. A body dropped without `end`
        /// drops its sender, which ends the response.
        pub(crate) fn streaming() -> Self {
            let (sender, receiver) = tokio::sync::mpsc::channel(1);
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Streaming(
                    super::StreamingBody {
                        sender: Some(sender),
                        receiver: Some(receiver),
                    },
                ))),
                deadline: None,
                total_timeout: None,
            }
        }
    }
}

struct CompletedHttpResponse {
    status_code: i64,
    headers: Vec<(String, String)>,
    url: String,
    body: crate::http::_ResponseBody,
}

enum HttpRequestError {
    Io(String),
    Timeout {
        message: String,
        duration: Option<Duration>,
        timeout_type: &'static str,
    },
}

fn from_fetch_error(err: crate::fetch::HttpRequestError) -> HttpRequestError {
    match err {
        crate::fetch::HttpRequestError::Io(message) => HttpRequestError::Io(message),
        crate::fetch::HttpRequestError::Timeout {
            message,
            duration,
            timeout_type,
        } => HttpRequestError::Timeout {
            message,
            duration,
            timeout_type,
        },
    }
}

fn origin_key(u: &url::Url) -> (String, Option<String>, Option<u16>) {
    (
        u.scheme().to_string(),
        u.host_str().map(str::to_ascii_lowercase),
        u.port_or_known_default(),
    )
}

fn find_header<'a>(headers: &'a [(String, String)], target: &HeaderName) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target.as_str()))
        .map(|(_, v)| v.as_str())
}

fn proxy_key(proxy: Option<&ProxyTarget>) -> Option<(bool, String)> {
    proxy.map(|p| (p.use_tls, p.connect_addr.to_ascii_lowercase()))
}

fn proxy_tls_config(custom: Option<&Arc<ClientConfig>>) -> Arc<ClientConfig> {
    let base = custom.map_or_else(tls_client_config, Arc::clone);
    let mut cfg = (*base).clone();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.trim_end_matches('.').eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip
            .to_ipv4_mapped()
            .map_or(ip.is_loopback(), |v4| v4.is_loopback()),
        None => false,
    }
}

/// Returns true for loopback hosts and unspecified addresses (`0.0.0.0`, `[::]`,
/// `[::ffff:0.0.0.0]`) that can route to local listeners.
fn is_local_listener_host(url: &url::Url) -> bool {
    if is_loopback_host(url) {
        return true;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip
            .to_ipv4_mapped()
            .map_or(ip.is_unspecified(), |v4| v4.is_unspecified()),
        _ => false,
    }
}

fn is_link_local_metadata_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => {
            let o = ip.octets();
            o == [169, 254, 169, 254] || o == [169, 254, 170, 2] || o == [169, 254, 170, 23]
        }
        Some(url::Host::Ipv6(ip)) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                let o = v4.octets();
                return o == [169, 254, 169, 254]
                    || o == [169, 254, 170, 2]
                    || o == [169, 254, 170, 23];
            }
            ip == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0023)
                || ip == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
        _ => false,
    }
}

/// Returns true for headers carrying credentials that must never be forwarded
/// across origins on redirects (matching the Wasm `loader.mjs` classifier):
/// `Authorization`, `Cookie`, and any header with a `-`/`_`-delimited segment
/// equal to `auth`, `token`, `key`, `secret`, or `cookie` (case-insensitive).
fn is_cross_origin_credential_header(name: &str) -> bool {
    if name.eq_ignore_ascii_case(AUTHORIZATION.as_str())
        || name.eq_ignore_ascii_case(COOKIE.as_str())
    {
        return true;
    }
    name.split(['-', '_']).any(|seg| {
        seg.eq_ignore_ascii_case("auth")
            || seg.eq_ignore_ascii_case("token")
            || seg.eq_ignore_ascii_case("key")
            || seg.eq_ignore_ascii_case("secret")
            || seg.eq_ignore_ascii_case("cookie")
    })
}

/// The `Referer` of a request `from` redirected to `to`. None from a secure
/// page to an insecure one (RFC 9110 §10.1.3). Another origin only learns the
/// origin, since the path and query can hold secrets: browsers' default, where
/// reqwest sends the whole URL.
fn redirect_referer(from: &url::Url, to: &url::Url) -> Option<String> {
    if from.scheme() == "https" && to.scheme() != "https" {
        None
    } else if from.origin() == to.origin() {
        Some(sanitize_url(from))
    } else {
        Some(format!("{}/", from.origin().ascii_serialization()))
    }
}

fn check_redirect_policy(
    current_url: &url::Url,
    next_url: &url::Url,
    shown: &str,
) -> Result<(), HttpRequestError> {
    if current_url.scheme() == "https" && next_url.scheme() == "http" {
        return Err(HttpRequestError::Io(format!(
            "HTTP request to '{shown}' refused HTTPS-to-HTTP redirect"
        )));
    }
    if current_url.scheme() == "http"
        && next_url.scheme() == "http"
        && is_link_local_metadata_host(current_url)
        && !(is_loopback_host(next_url) || is_link_local_metadata_host(next_url))
    {
        return Err(HttpRequestError::Io(format!(
            "HTTP request to '{shown}' refused redirect from link-local metadata endpoint to non-allowlisted HTTP host"
        )));
    }
    if current_url.scheme() == "http"
        && next_url.scheme() == "http"
        && is_local_listener_host(current_url)
        && origin_key(current_url) != origin_key(next_url)
        && !is_loopback_host(next_url)
    {
        return Err(HttpRequestError::Io(format!(
            "HTTP request to '{shown}' refused loopback-HTTP redirect to non-loopback HTTP host"
        )));
    }
    Ok(())
}

fn apply_redirect_semantics(
    status: StatusCode,
    method: &mut Method,
    body_bytes: &mut HyperBytes,
    headers: &mut Vec<(String, String)>,
    current_url: &url::Url,
    next_url: &url::Url,
    same_proxy: bool,
) {
    let cross_origin = origin_key(current_url) != origin_key(next_url);
    if cross_origin || !same_proxy {
        headers.retain(|(k, _)| {
            if cross_origin
                && (k.eq_ignore_ascii_case(HOST.as_str()) || is_cross_origin_credential_header(k))
            {
                return false;
            }
            if !same_proxy && k.eq_ignore_ascii_case(PROXY_AUTHORIZATION.as_str()) {
                return false;
            }
            true
        });
    }

    // RFC 9110 redirect method/body semantics:
    // - 303 (§15.4.4): non-GET/non-HEAD -> GET; preserve HEAD/GET; drop body/payload headers.
    // - 301/302 (§15.4.2-3): POST -> GET and drop body; preserve other methods.
    // - 307/308 (§15.4.8-9): preserve method and body unchanged.
    let drop_body = if status == StatusCode::SEE_OTHER {
        if *method != Method::GET && *method != Method::HEAD {
            *method = Method::GET;
        }
        true
    } else if (status == StatusCode::MOVED_PERMANENTLY || status == StatusCode::FOUND)
        && *method == Method::POST
    {
        *method = Method::GET;
        true
    } else {
        false
    };

    if drop_body {
        *body_bytes = HyperBytes::new();
        headers.retain(|(k, _)| {
            !k.eq_ignore_ascii_case("content-length")
                && !k.eq_ignore_ascii_case("content-type")
                && !k.eq_ignore_ascii_case("content-encoding")
                && !k.eq_ignore_ascii_case("content-language")
                && !k.eq_ignore_ascii_case("content-location")
                && !k.eq_ignore_ascii_case("transfer-encoding")
        });
    }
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
struct RequestTransportOptions {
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
fn default_transport() -> Arc<RequestTransportOptions> {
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
/// asked for the connection renders it with its own (see [`Self::to_request_error`]).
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

    fn to_request_error(&self, parsed: &url::Url) -> HttpRequestError {
        let shown = without_credentials(parsed);
        HttpRequestError::Io(match self {
            Self::Tcp(e) => format!("HTTP request to '{shown}' failed: {e}"),
            Self::ProxyConfig(e) => format!("HTTP proxy configuration for '{shown}' failed: {e}"),
            Self::ProxyServerName { host, error } => {
                format!("HTTP invalid proxy TLS server name '{host}': {error}")
            }
            Self::ProxyTls(e) => format!("HTTP proxy TLS handshake to '{shown}' failed: {e}"),
            Self::ProxyConnect(e) => format!("HTTP proxy CONNECT to '{shown}' failed: {e}"),
            Self::ServerName { host, error } => {
                format!("HTTP invalid TLS server name '{host}': {error}")
            }
            Self::Tls(e) => format!("HTTP TLS handshake to '{shown}' failed: {e}"),
            Self::TimedOut(limit) => {
                return HttpRequestError::Timeout {
                    message: format!("HTTP request to '{shown}' timed out"),
                    duration: Some(*limit),
                    timeout_type: "connect_timeout",
                };
            }
        })
    }
}

/// Maps a pooled client's error to the request's: a connect failure keeps
/// its own wording, anything else is the underlying hyper error.
fn client_error(parsed: &url::Url, err: &hyper_util::client::legacy::Error) -> HttpRequestError {
    let shown = without_credentials(parsed);
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = source {
        if let Some(connect) = e.downcast_ref::<ConnectError>() {
            return connect.to_request_error(parsed);
        }
        if let Some(hyper_err) = e.downcast_ref::<hyper::Error>() {
            return HttpRequestError::Io(format!("HTTP request to '{shown}' failed: {hyper_err}"));
        }
        source = e.source();
    }
    HttpRequestError::Io(format!("HTTP request to '{shown}' failed: {err}"))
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

/// Builds the request for one hop. The URI is absolute: the pooled client
/// picks the connection from it, then writes origin form to an origin and
/// absolute form to a forward proxy, and adds `Host` on HTTP/1.1.
fn build_hyper_request(
    method: &Method,
    parsed: &url::Url,
    forward_proxy: Option<&ProxyTarget>,
    headers: &[(String, String)],
    body_bytes: HyperBytes,
) -> Result<HttpRequest<Full<HyperBytes>>, HttpRequestError> {
    let shown = without_credentials(parsed);
    let uri = Uri::from_str(&sanitize_url(parsed)).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP URI for '{shown}': {e}"))
    })?;

    let mut builder = HttpRequest::builder().method(method.clone()).uri(uri);
    let mut has_accept = false;
    let mut has_auth = false;
    let mut has_proxy_auth = false;
    let proxy_policy = if forward_proxy.is_some() {
        ProxyHeaderPolicy::Preserve
    } else {
        ProxyHeaderPolicy::Strip
    };
    for (name, val) in validate_http_headers(headers, proxy_policy).map_err(HttpRequestError::Io)? {
        if name == PROXY_AUTHORIZATION {
            has_proxy_auth = true;
        }
        if name == AUTHORIZATION {
            has_auth = true;
        }
        if name == ACCEPT {
            has_accept = true;
        }
        builder = builder.header(name, val);
    }
    if !has_accept {
        // Some servers refuse a request without one; reqwest sends it too.
        builder = builder.header(ACCEPT, HeaderValue::from_static("*/*"));
    }
    if !has_auth && let Some(auth) = basic_auth_from_url(parsed) {
        let hv = HeaderValue::from_str(&auth).map_err(|e| {
            HttpRequestError::Io(format!("Invalid Authorization header value: {e}"))
        })?;
        builder = builder.header(AUTHORIZATION, hv);
    }
    if !has_proxy_auth && let Some(proxy_auth) = forward_proxy.and_then(|p| p.basic_auth.as_deref())
    {
        let hv = HeaderValue::from_str(proxy_auth).map_err(|e| {
            HttpRequestError::Io(format!("Invalid Proxy-Authorization header value: {e}"))
        })?;
        builder = builder.header(PROXY_AUTHORIZATION, hv);
    }

    builder.body(Full::new(body_bytes)).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP request for '{shown}': {e}"))
    })
}

async fn send_single_hop(
    method: &Method,
    parsed: &url::Url,
    proxy: Option<&ProxyTarget>,
    headers: &[(String, String)],
    body_bytes: HyperBytes,
    connect_timeout: Option<Duration>,
    transport: &RequestTransportOptions,
) -> Result<HttpResponse<Incoming>, HttpRequestError> {
    let shown = without_credentials(parsed);
    let use_tls = match parsed.scheme() {
        "http" => false,
        "https" => true,
        other => {
            return Err(HttpRequestError::Io(format!(
                "HTTP request to '{shown}' failed: unsupported URL scheme '{other}'"
            )));
        }
    };
    if parsed.host_str().is_none() {
        return Err(HttpRequestError::Io(format!(
            "HTTP request to '{shown}' failed: missing host"
        )));
    }

    // `http` through a proxy is forwarded, so proxy credentials ride on the
    // request; `https` is tunneled, so they ride on the `CONNECT`.
    let (forward_proxy, tunnel_proxy_auth) = match proxy {
        Some(p) if !use_tls => (Some(p), None),
        Some(_) => (
            None,
            find_header(headers, &PROXY_AUTHORIZATION).map(str::to_owned),
        ),
        None => (None, None),
    };
    let req = build_hyper_request(method, parsed, forward_proxy, headers, body_bytes)?;
    let client = transport.client(ClientKey {
        connect_timeout,
        tunnel_proxy_auth,
    });
    for _ in 0..MAX_REFUSAL_RETRIES {
        match client.request(req.clone()).await {
            Err(e) if refused_unprocessed(&e) => {}
            result => return result.map_err(|e| client_error(parsed, &e)),
        }
    }
    client
        .request(req)
        .await
        .map_err(|e| client_error(parsed, &e))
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

async fn execute_http_request(
    method: Method,
    url_str: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    execute_http_request_with_options(
        method,
        url_str,
        headers,
        body,
        total_timeout,
        connect_timeout,
        &default_transport(),
    )
    .await
}

async fn execute_http_request_with_options(
    mut method: Method,
    url_str: String,
    mut headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    transport: &RequestTransportOptions,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    match baml_native_rt::sysop::policy(baml_native_rt::sysop::HTTP) {
        baml_native_rt::sysop::Policy::Native => {}
        baml_native_rt::sysop::Policy::HostDelegated => {
            let resp = crate::fetch::execute_http_request(
                method.as_str(),
                url_str,
                headers,
                body,
                total_timeout,
                connect_timeout,
            )
            .await
            .map_err(from_fetch_error)?;
            return Ok(CompletedHttpResponse {
                status_code: resp.status_code,
                headers: resp.headers,
                url: resp.url,
                body: crate::http::_ResponseBody::from_host(resp.body),
            });
        }
        baml_native_rt::sysop::Policy::Denied => {
            return Err(HttpRequestError::Io(
                "sysop 'http' is disabled by host policy".to_string(),
            ));
        }
    }
    let mut current_url = validate_http_url(&url_str).map_err(HttpRequestError::Io)?;
    let requested = without_credentials(&current_url);

    let mut body_bytes = match body {
        Some(b) if !b.is_empty() => HyperBytes::from(b.into_bytes()),
        _ => HyperBytes::new(),
    };

    let deadline = total_timeout.map(|d| Instant::now() + d);
    let total_timed_out = || HttpRequestError::Timeout {
        message: format!("HTTP request to '{requested}' timed out"),
        duration: total_timeout,
        timeout_type: "timeout",
    };

    let run_hops = async {
        let mut current_proxy =
            resolve_proxy(&current_url, &transport.proxy_matcher).map_err(|e| {
                HttpRequestError::Io(format!(
                    "HTTP proxy configuration for '{requested}' failed: {e}"
                ))
            })?;

        for hop in 0..=MAX_REDIRECTS {
            let shown = without_credentials(&current_url);
            // The total limit bounds the whole exchange below; the connect
            // limit is the pooled client's, so it only covers new connections.
            let hop_started = Instant::now();
            // `timeout` polls this before its timer, so a task that resumes
            // late would otherwise still start the next request.
            if deadline.is_some_and(|deadline| deadline <= hop_started) {
                return Err(total_timed_out());
            }
            let resp = send_single_hop(
                &method,
                &current_url,
                current_proxy.as_ref(),
                &headers,
                body_bytes.clone(),
                connect_timeout,
                transport,
            )
            .await
            .map_err(|err| match (&err, connect_timeout, deadline) {
                // Both limits had passed by the time this task ran: report
                // the one that passed first.
                (
                    HttpRequestError::Timeout {
                        timeout_type: "connect_timeout",
                        ..
                    },
                    Some(connect),
                    Some(deadline),
                ) if deadline <= hop_started + connect => total_timed_out(),
                _ => err,
            })?;

            let status = resp.status();
            let is_redirect = matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            );
            // A redirect to a URL that does not parse is returned as it is.
            if is_redirect
                && let Some(loc_val) = resp.headers().get(LOCATION)
                && let Ok(loc_str) = loc_val.to_str()
                && let Ok(next_url) = current_url.join(loc_str)
            {
                if hop == MAX_REDIRECTS {
                    return Err(HttpRequestError::Io(format!(
                        "HTTP request to '{shown}' exceeded maximum redirects ({MAX_REDIRECTS})"
                    )));
                }
                let next_proxy =
                    resolve_proxy(&next_url, &transport.proxy_matcher).map_err(|e| {
                        HttpRequestError::Io(format!(
                            "HTTP proxy configuration for '{}' failed: {e}",
                            without_credentials(&next_url)
                        ))
                    })?;
                let same_proxy =
                    proxy_key(current_proxy.as_ref()) == proxy_key(next_proxy.as_ref());

                apply_redirect_semantics(
                    status,
                    &mut method,
                    &mut body_bytes,
                    &mut headers,
                    &current_url,
                    &next_url,
                    same_proxy,
                );
                check_redirect_policy(&current_url, &next_url, shown.as_str())?;

                // The page that redirected, in place of the caller's own.
                headers.retain(|(k, _)| !k.eq_ignore_ascii_case(REFERER.as_str()));
                if let Some(referer) = redirect_referer(&current_url, &next_url) {
                    headers.push((REFERER.to_string(), referer));
                }
                current_url = next_url;
                current_proxy = next_proxy;
                continue;
            }

            let status_code = i64::from(status.as_u16());
            let final_url = shown.to_string();
            let resp_headers = collect_response_headers(
                resp.headers()
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.to_str().unwrap_or(""))),
            );
            let body_handle =
                crate::http::_ResponseBody::from_live(resp.into_body(), deadline, total_timeout);

            return Ok(CompletedHttpResponse {
                status_code,
                headers: resp_headers,
                url: final_url,
                body: body_handle,
            });
        }
        unreachable!("redirect loop terminates within MAX_REDIRECTS")
    };

    if let Some(limit) = total_timeout {
        match timeout(limit, run_hops).await {
            Ok(res) => res,
            Err(_) => Err(total_timed_out()),
        }
    } else {
        run_hops.await
    }
}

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
    let r_body = ResponseBodyBindings::instance(gc, resp.body);
    let local = Response::alloc(gc, resp.status_code, r_headers, r_url, r_body);
    gc.promote(local)
}

async fn consume_response_bytes(
    state_arc: Arc<Mutex<ResponseBodyState>>,
    deadline: Option<Instant>,
    total_timeout: Option<Duration>,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let state = {
        let mut guard = state_arc.lock().unwrap_or_else(PoisonError::into_inner);
        // A streaming body stays as it is: `write`, `end` and the server
        // taking it must never see it in another state.
        if matches!(*guard, ResponseBodyState::Streaming(_)) {
            return Err(HttpRequestError::Io(
                "a streaming response body cannot be read with bytes()/text(); \
                 it is written with write()/end()"
                    .to_string(),
            ));
        }
        std::mem::replace(&mut *guard, ResponseBodyState::Consumed)
    };
    match state {
        ResponseBodyState::Buffered(bytes) => Ok((bytes, true)),
        // `Streaming` returned above, under the lock.
        ResponseBodyState::Consumed | ResponseBodyState::Streaming(_) => Err(HttpRequestError::Io(
            crate::messages::BODY_CONSUMED.to_string(),
        )),
        ResponseBodyState::Host(body_state) => {
            crate::fetch::consume_response_bytes(Arc::new(Mutex::new(body_state)))
                .await
                .map_err(from_fetch_error)
        }
        ResponseBodyState::Live(incoming) => {
            let collect_fut = incoming.collect();
            let collected = if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(HttpRequestError::Timeout {
                        message: "HTTP response body read timed out".to_string(),
                        duration: total_timeout,
                        timeout_type: "timeout",
                    });
                }
                match timeout(remaining, collect_fut).await {
                    Ok(Ok(b)) => b,
                    Ok(Err(e)) => {
                        return Err(HttpRequestError::Io(format!(
                            "Failed to read HTTP response body: {e}"
                        )));
                    }
                    Err(_) => {
                        return Err(HttpRequestError::Timeout {
                            message: "HTTP response body read timed out".to_string(),
                            duration: total_timeout,
                            timeout_type: "timeout",
                        });
                    }
                }
            } else {
                collect_fut.await.map_err(|e| {
                    HttpRequestError::Io(format!("Failed to read HTTP response body: {e}"))
                })?
            };
            Ok((collected.to_bytes().to_vec(), false))
        }
    }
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
            let total_timeout = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&timeout_nanos));
            let connect_timeout =
                optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&connect_timeout_nanos));
            (url, total_timeout, connect_timeout)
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
            }) => Err(FetchError::Timeout(gc.alloc_async(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }))),
        })
    }

    async fn _send<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, SendError<'s>> {
        let (req, total_timeout, connect_timeout) = cx.with_gc(|gc| {
            let req: Request::Owned = gc.to_owned(&request);
            let total_timeout = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&timeout_nanos));
            let connect_timeout =
                optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&connect_timeout_nanos));
            (req, total_timeout, connect_timeout)
        });
        let method = match parse_http_method(&req.method) {
            Ok(method) => method,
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
            }) => Err(SendError::Timeout(gc.alloc_async(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }))),
        })
    }

    async fn _send_sse<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, SseStream::Instance>, SendSseError<'s>> {
        let (req, total_timeout, connect_timeout) = cx.with_gc(|gc| {
            let req: Request::Owned = gc.to_owned(&request);
            let total_timeout = optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&timeout_nanos));
            let connect_timeout =
                optional_timeout_from_le_bytes(&gc.bigint_le_bytes(&connect_timeout_nanos));
            (req, total_timeout, connect_timeout)
        });
        let method = match parse_http_method(&req.method) {
            Ok(method) => method,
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
            Ok(resp) => Ok(alloc_sse_stream(gc, &resp, total_timeout)),
            Err(HttpRequestError::Io(message)) => {
                Err(SendSseError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(SendSseError::Timeout(gc.alloc_async(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }))),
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
            let body_bytes = gc.bytes(&body).to_vec();
            let r_headers = gc.local(&headers);
            let r_url = gc.alloc_str("");
            let r_body = ResponseBodyBindings::instance(
                gc,
                crate::http::_ResponseBody::from_buffered(body_bytes),
            );
            let local = Response::alloc(gc, status_code, r_headers, r_url, r_body);
            gc.promote(local)
        }))
    }

    async fn new_streaming<'s>(
        cx: &mut AsyncCx<'s>,
        status_code: i64,
        headers: AsyncRoot<'s, Map<Str, Str>>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        Ok(cx.with_gc(|gc| {
            let r_headers = gc.local(&headers);
            let r_url = gc.alloc_str("");
            let r_body =
                ResponseBodyBindings::instance(gc, crate::http::_ResponseBody::streaming());
            let local = Response::alloc(gc, status_code, r_headers, r_url, r_body);
            gc.promote(local)
        }))
    }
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
        state: AsyncRoot<'s, _ServerState::Instance>,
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
        tls_keys: Option<AsyncRoot<'s, _TlsKeys::Instance>>,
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

impl crate::bindings::http::_ResponseBody::Rust for crate::http::_ResponseBody {
    async fn text(&self) -> Result<String, TextError> {
        let state_arc = Arc::clone(&self.state);
        let deadline = self.deadline;
        let total_timeout = self.total_timeout;
        let (bytes, is_buffered) = consume_response_bytes(state_arc, deadline, total_timeout)
            .await
            .map_err(|err| match err {
                HttpRequestError::Io(message) => TextError::Io(Io::Owned { message }),
                HttpRequestError::Timeout {
                    message,
                    duration,
                    timeout_type,
                } => TextError::Timeout(Timeout::Owned {
                    message,
                    duration: duration.map(duration_to_owned),
                    timeout_type: timeout_type.to_string(),
                }),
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
        let state_arc = Arc::clone(&self.state);
        let deadline = self.deadline;
        let total_timeout = self.total_timeout;
        let (bytes, _) = consume_response_bytes(state_arc, deadline, total_timeout)
            .await
            .map_err(|err| match err {
                HttpRequestError::Io(message) => BytesError::Io(Io::Owned { message }),
                HttpRequestError::Timeout {
                    message,
                    duration,
                    timeout_type,
                } => BytesError::Timeout(Timeout::Owned {
                    message,
                    duration: duration.map(duration_to_owned),
                    timeout_type: timeout_type.to_string(),
                }),
            })?;
        Ok(bytes)
    }

    /// As the VM's `write_chunk`: waits, through the one-chunk channel, until
    /// the connection took the previous chunk.
    async fn write(&self, data: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        let io = |message: &str| {
            OwnedThrow::Error(Io::Owned {
                message: message.to_string(),
            })
        };
        // Cloned out, so the `send` that waits does not hold the lock.
        let sender = match &*self.state.lock().unwrap_or_else(PoisonError::into_inner) {
            ResponseBodyState::Streaming(body) => body.sender.clone(),
            _ => {
                return Err(io(
                    "Response.write requires a response built with Response.new_streaming",
                ));
            }
        };
        let Some(sender) = sender else {
            return Err(io("streaming response has already been ended"));
        };
        sender
            .send(HyperBytes::from(data))
            .await
            .map_err(|_| io("streaming response could not be written: the client has hung up"))
    }

    /// As the VM's `end_stream`: drops the stored sender, so the stream ends
    /// once no `write` is in flight. A no-op on any other body.
    async fn end(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        if let ResponseBodyState::Streaming(body) =
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner)
        {
            body.sender = None;
        }
        Ok(())
    }
}

impl crate::bindings::http::_SseState::Rust for crate::http::_SseState {
    async fn next(&self) -> Result<Option<String>, NextError> {
        let res = match &self.inner {
            SseBackend::Native(inner) => next_sse_batch(inner).await,
            SseBackend::Host(inner) => crate::fetch::next_sse_batch(inner)
                .await
                .map_err(from_fetch_error),
        };
        res.map_err(|err| match err {
            HttpRequestError::Io(message) => NextError::Io(Io::Owned { message }),
            HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            } => NextError::Timeout(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }),
        })
    }

    async fn close(&self) {
        match &self.inner {
            SseBackend::Native(inner) => {
                let closed = {
                    let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.close();
                    guard.closed.clone()
                };
                // Dropping the body is not guaranteed to wake a `next` parked on it.
                closed.cancel();
            }
            SseBackend::Host(inner) => {
                inner.lock().unwrap_or_else(PoisonError::into_inner).close();
            }
        }
    }
}

// ── Server-sent events ──────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SsePhase {
    /// The body is still open. `has_more`: the parser paused a full batch.
    Live { has_more: bool },
    /// The body ended; the parser still holds paused batches.
    DrainingEof,
    /// Every event was handed out; `next` returns the error, if any, then `None`.
    Done,
    /// `close` was called; `next` returns `None`.
    Closed,
}

/// State behind `_SseState`.
pub(crate) struct SseInner {
    body: Option<Incoming>,
    deadline: Option<Instant>,
    total_timeout: Option<Duration>,
    phase: SsePhase,
    parser: StreamDecoder,
    pending: Vec<SseEvent>,
    error: Option<HttpRequestError>,
    /// Held by the `next` that reads the body. hyper's body wakes only the
    /// last task that polled it, so concurrent calls take turns.
    reader: Arc<tokio::sync::Mutex<()>>,
    /// Cancelled by `close`, which ends every waiting `next`.
    closed: CancellationToken,
}

impl SseInner {
    fn new(
        body: Incoming,
        content_type: Option<&str>,
        deadline: Option<Instant>,
        total_timeout: Option<Duration>,
    ) -> Self {
        Self {
            body: Some(body),
            deadline,
            total_timeout,
            phase: SsePhase::Live { has_more: false },
            parser: StreamDecoder::for_content_type(content_type),
            pending: Vec::new(),
            error: None,
            reader: Arc::default(),
            closed: CancellationToken::new(),
        }
    }

    fn apply_parse_result(&mut self, res: crate::sse::SseFeedResult, eof: bool) {
        self.pending.extend(res.events);
        if let Some(message) = res.error {
            self.fail(HttpRequestError::Io(message));
            return;
        }
        if eof {
            self.body = None;
            if res.has_more {
                self.phase = SsePhase::DrainingEof;
            } else {
                self.parser.reset();
                self.phase = SsePhase::Done;
            }
        } else {
            self.phase = SsePhase::Live {
                has_more: res.has_more,
            };
        }
    }

    /// Ends the stream with `err`, keeping events already parsed. A partial
    /// line is dropped, not dispatched as an event.
    fn fail(&mut self, err: HttpRequestError) {
        self.parser.reset();
        self.error = Some(err);
        self.phase = SsePhase::Done;
        self.body = None;
    }

    /// Closes the stream. The caller cancels `closed` once the lock is
    /// released, to end the calls already waiting.
    fn close(&mut self) {
        self.phase = SsePhase::Closed;
        self.parser.reset();
        self.pending.clear();
        self.error = None;
        self.body = None;
    }

    /// Ends the stream with the total timeout: later calls return `null`.
    fn expire(&mut self) -> HttpRequestError {
        self.parser.reset();
        self.body = None;
        self.phase = SsePhase::Done;
        HttpRequestError::Timeout {
            message: "SSE stream read timed out".to_string(),
            duration: self.total_timeout,
            timeout_type: "timeout",
        }
    }

    fn poll_batch(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Result<Option<String>, HttpRequestError>> {
        loop {
            if self.phase == SsePhase::Closed {
                return Poll::Ready(Ok(None));
            }
            if !self.pending.is_empty() {
                let batch = std::mem::take(&mut self.pending);
                return Poll::Ready(Ok(Some(crate::sse::encode_sse_batch(&batch))));
            }
            if matches!(
                self.phase,
                SsePhase::Live { has_more: true } | SsePhase::DrainingEof
            ) {
                let eof = self.phase == SsePhase::DrainingEof;
                let res = self.parser.drain_batch(eof);
                self.apply_parse_result(res, eof);
                continue;
            }
            if let Some(err) = self.error.take() {
                return Poll::Ready(Err(err));
            }
            if self.phase == SsePhase::Done {
                return Poll::Ready(Ok(None));
            }
            let Some(body) = self.body.as_mut() else {
                self.phase = SsePhase::Done;
                continue;
            };
            // Past the deadline no new frame is read, even one that already
            // arrived; events parsed before it are still handed out above.
            if self.deadline.is_some_and(|d| Instant::now() >= d) {
                return Poll::Ready(Err(self.expire()));
            }
            match Pin::new(body).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(frame))) => {
                    // Trailers carry no events.
                    if let Ok(data) = frame.into_data() {
                        let res = self.parser.feed_chunk(&data, false);
                        self.apply_parse_result(res, false);
                    }
                }
                Poll::Ready(Some(Err(e))) => {
                    self.fail(HttpRequestError::Io(format!(
                        "Failed to read SSE stream: {e}"
                    )));
                }
                Poll::Ready(None) => {
                    let res = self.parser.finish();
                    self.apply_parse_result(res, true);
                }
            }
        }
    }
}

/// Waits for the next batch of events, as the JSON array `SseStream.next()`
/// returns. `Ok(None)` once the stream is done or closed; events received
/// before an error are returned before it.
async fn next_sse_batch(inner: &Arc<Mutex<SseInner>>) -> Result<Option<String>, HttpRequestError> {
    let (deadline, reader, closed) = {
        let s = inner.lock().unwrap_or_else(PoisonError::into_inner);
        (s.deadline, Arc::clone(&s.reader), s.closed.clone())
    };
    let batch = async {
        let read = async {
            let _turn = reader.lock().await;
            poll_fn(|cx| {
                inner
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .poll_batch(cx)
            })
            .await
        };
        closed.run_until_cancelled(read).await.unwrap_or(Ok(None))
    };
    let Some(deadline) = deadline else {
        return batch.await;
    };
    // `poll_batch` checks the deadline itself before reading the body, so a
    // batch that finishes as the timer fires is never a newly read event.
    let remaining = deadline.saturating_duration_since(Instant::now());
    match timeout(remaining, batch).await {
        Ok(res) => res,
        Err(_) => {
            let mut s = inner.lock().unwrap_or_else(PoisonError::into_inner);
            if s.phase == SsePhase::Closed {
                return Ok(None);
            }
            Err(s.expire())
        }
    }
}

/// Sends the request for an event stream. A non-2xx response is an `Io`
/// error quoting the start of the response body.
async fn open_sse(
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
    let body = match read_body_preview(&resp.body, SSE_ERROR_BODY_LIMIT).await {
        Ok((bytes, truncated)) => {
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            if truncated {
                text.push_str("... (truncated)");
            }
            text
        }
        Err(err @ HttpRequestError::Timeout { .. }) => return Err(err),
        Err(HttpRequestError::Io(_)) => "<could not read body>".to_string(),
    };
    Err(HttpRequestError::Io(crate::messages::sse_status_error(
        status, &body,
    )))
}

/// Reads at most `limit` bytes of a live body, within its deadline. Returns
/// whether the body was longer.
async fn read_body_preview(
    body: &crate::http::_ResponseBody,
    limit: usize,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let state = std::mem::replace(
        &mut *body.state.lock().unwrap_or_else(PoisonError::into_inner),
        ResponseBodyState::Consumed,
    );
    let mut incoming = match state {
        ResponseBodyState::Live(incoming) => incoming,
        ResponseBodyState::Host(body_state) => {
            return crate::fetch::consume_response_preview(body_state, limit)
                .await
                .map_err(from_fetch_error);
        }
        _ => return Ok((Vec::new(), false)),
    };
    let read = async {
        let mut out = Vec::new();
        while let Some(frame) = incoming.frame().await {
            let frame = frame.map_err(|e| {
                HttpRequestError::Io(format!("Failed to read HTTP response body: {e}"))
            })?;
            if let Ok(data) = frame.into_data() {
                let room = limit - out.len();
                if data.len() > room {
                    out.extend_from_slice(&data[..room]);
                    return Ok((out, true));
                }
                out.extend_from_slice(&data);
                if out.len() == limit {
                    // The budget is full: stop without waiting for another
                    // frame, which an open body may never send.
                    return Ok((out, !incoming.is_end_stream()));
                }
            }
        }
        Ok((out, false))
    };
    match body.deadline {
        None => read.await,
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            timeout(remaining, read).await.unwrap_or_else(|_| {
                Err(HttpRequestError::Timeout {
                    message: "HTTP response body read timed out".to_string(),
                    duration: body.total_timeout,
                    timeout_type: "timeout",
                })
            })
        }
    }
}

fn alloc_sse_stream<'s>(
    gc: &mut AsyncGc<'s, '_>,
    resp: &CompletedHttpResponse,
    total_timeout: Option<Duration>,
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
    let deadline = resp.body.deadline;
    let body_state = std::mem::replace(
        &mut *resp
            .body
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        ResponseBodyState::Consumed,
    );
    let content_type = crate::sse::content_type_header(&resp.headers);
    let inner = match body_state {
        ResponseBodyState::Live(incoming) => SseBackend::Native(Arc::new(Mutex::new(
            SseInner::new(incoming, content_type, deadline, total_timeout),
        ))),
        ResponseBodyState::Host(host_body) => SseBackend::Host(Arc::new(Mutex::new(
            crate::fetch::SseInner::new(host_body, content_type),
        ))),
        // `open_sse` only returns live or host bodies; an empty stream otherwise.
        _ => SseBackend::Native(Arc::new(Mutex::new(SseInner {
            body: None,
            deadline: None,
            total_timeout: None,
            phase: SsePhase::Done,
            parser: StreamDecoder::for_content_type(None),
            pending: Vec::new(),
            error: None,
            reader: Arc::default(),
            closed: CancellationToken::new(),
        }))),
    };
    let state = crate::http::_SseState { inner };
    let r_state = SseStateBindings::instance(gc, state);
    let local = SseStream::alloc(gc, r_url, resp.status_code, r_headers, r_state);
    gc.promote(local)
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

    use bex2_abi::{OSWorker, Runtime};
    use bex2_async_io::{AsyncTcpListener, spawn_native};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};

    use super::*;
    use crate::bindings::http::_ResponseBody::Rust as _;

    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn proxy_authorization_value_skipped_when_not_via_proxy() {
        let headers = vec![
            (
                "Proxy-Authorization".to_string(),
                "Basic bad\r\nval".to_string(),
            ),
            ("X-Custom".to_string(), "ok".to_string()),
        ];
        // Origin-bound requests drop Proxy-Authorization before validating its value.
        let stripped = validate_http_headers(&headers, ProxyHeaderPolicy::Strip)
            .expect("origin-bound request should skip Proxy-Authorization value validation");
        assert_eq!(stripped.len(), 1);
        assert_eq!(stripped[0].0.as_str(), "x-custom");

        // Forward-proxy requests still validate Proxy-Authorization values.
        let err = validate_http_headers(&headers, ProxyHeaderPolicy::Preserve)
            .expect_err("forward-proxy request must reject invalid Proxy-Authorization value");
        assert!(err.contains("Proxy-Authorization"));

        // Non-proxy headers are still validated under Strip.
        let bad_other = vec![("X-Bad".to_string(), "line1\nline2".to_string())];
        assert!(validate_http_headers(&bad_other, ProxyHeaderPolicy::Strip).is_err());
    }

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

    /// Takes the body a server sends for `response`, as `serve` does.
    fn serve_body(response: &crate::http::_ResponseBody) -> Option<server::ServerBody> {
        match &mut *response.state.lock().unwrap() {
            ResponseBodyState::Streaming(body) => body.receiver.take().map(server::streaming_body),
            _ => panic!("a streaming body"),
        }
    }

    #[test]
    fn streaming_body_hands_over_chunks_in_order_then_ends() {
        run_on_bex_scheduler(2, async {
            let response = crate::http::_ResponseBody::streaming();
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
            let hung_up = crate::http::_ResponseBody::streaming();
            drop(serve_body(&hung_up).unwrap());
            let Err(OwnedThrow::Error(err)) = hung_up.write(b"x".to_vec()).await else {
                panic!("a write after the client hung up fails");
            };
            assert!(err.message.contains("hung up"), "{}", err.message);

            // `end` is a no-op on any other body; `write` fails on it.
            let buffered = crate::http::_ResponseBody::from_buffered(Vec::new());
            assert!(buffered.end().await.is_ok());
            assert!(buffered.write(Vec::new()).await.is_err());
        });
    }

    #[test]
    fn dropped_streaming_response_body_ends_its_stream() {
        run_on_bex_scheduler(2, async {
            let response = crate::http::_ResponseBody::streaming();
            let mut body = serve_body(&response).unwrap();
            drop(response);
            assert!(body.frame().await.is_none());
        });
    }

    #[test]
    fn buffered_response_body_text_and_bytes() {
        run_on_bex_scheduler(2, async {
            let body = crate::http::_ResponseBody::from_buffered(b"hello http".to_vec());
            assert_eq!(body.text().await.unwrap(), "hello http");
            // Second read fails because body was consumed.
            assert!(matches!(body.bytes().await, Err(BytesError::Io(_))));

            let invalid_utf8 = crate::http::_ResponseBody::from_buffered(vec![0xff, 0xfe]);
            assert!(matches!(invalid_utf8.text().await, Err(TextError::Io(_))));
        });
    }

    #[test]
    fn live_http_loopback_request_and_body_read() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server_done = Arc::new(AtomicBool::new(false));
            let server_done_bg = Arc::clone(&server_done);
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
                server_done_bg.store(true, Ordering::Release);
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
            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
        });
    }

    #[test]
    fn live_http_redirect_and_timeout() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server_done = Arc::new(AtomicBool::new(false));
            let server_done_bg = Arc::clone(&server_done);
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

                // Hop 3: stall forever to verify timeout!
                let (s3, _) = listener.accept().await.unwrap();
                let _ = s3.read(&mut buf).await;
                bex2_async_io::sleep(Duration::from_millis(120)).await;
                let _ = s3.shutdown(Shutdown::Both);
                server_done_bg.store(true, Ordering::Release);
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

            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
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

    #[test]
    fn redirect_method_and_header_semantics_rfc9110() {
        let orig = url::Url::parse("http://a.example/start").unwrap();
        let same = url::Url::parse("http://a.example/next").unwrap();
        let cross = url::Url::parse("http://b.example/next").unwrap();
        let apply =
            |status, mut m: Method, b: &'static [u8], hdrs: &[(&str, &str)], next, same_proxy| {
                let mut body = HyperBytes::from_static(b);
                let mut headers: Vec<_> = hdrs
                    .iter()
                    .map(|&(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                apply_redirect_semantics(
                    status,
                    &mut m,
                    &mut body,
                    &mut headers,
                    &orig,
                    next,
                    same_proxy,
                );
                (m, body, headers)
            };

        // 303 HEAD stays HEAD & drops payload headers; cross-origin keeps Proxy-Authorization iff same proxy.
        let (m, _, h) = apply(
            StatusCode::SEE_OTHER,
            Method::HEAD,
            b"",
            &[
                ("Authorization", "Bearer t"),
                ("Proxy-Authorization", "Basic p"),
                ("Content-Type", "text/plain"),
            ],
            &same,
            true,
        );
        assert_eq!((m, h.len()), (Method::HEAD, 2));

        let (m, b, h) = apply(
            StatusCode::SEE_OTHER,
            Method::PUT,
            b"payload",
            &[
                ("Authorization", "Basic a"),
                ("Proxy-Authorization", "Basic p"),
                ("Cookie", "sid=1"),
                ("Host", "a.example"),
                ("Content-Length", "7"),
                ("X-Keep", "yes"),
            ],
            &cross,
            true,
        );
        assert_eq!(m, Method::GET);
        assert!(b.is_empty());
        assert_eq!(
            h,
            vec![
                ("Proxy-Authorization".into(), "Basic p".into()),
                ("X-Keep".into(), "yes".into())
            ]
        );

        // Proxy identity compares hostnames case-insensitively with effective port + TLS flag.
        let p_upper = ProxyTarget {
            host: "PROXY.LOCAL".into(),
            connect_addr: "PROXY.LOCAL:8080".into(),
            use_tls: false,
            basic_auth: None,
        };
        let p_lower = ProxyTarget {
            host: "proxy.local".into(),
            connect_addr: "proxy.local:8080".into(),
            use_tls: false,
            basic_auth: None,
        };
        assert_eq!(proxy_key(Some(&p_upper)), proxy_key(Some(&p_lower)));

        // Proxy change strips Proxy-Authorization even on same-origin redirect.
        let (_, _, h) = apply(
            StatusCode::FOUND,
            Method::GET,
            b"",
            &[("Proxy-Authorization", "Basic p"), ("X-Keep", "yes")],
            &same,
            false,
        );
        assert_eq!(h, vec![("X-Keep".into(), "yes".into())]);

        // 301/302: POST->GET (drops body), PUT preserved; 307/308: POST + body preserved.
        for status in [StatusCode::MOVED_PERMANENTLY, StatusCode::FOUND] {
            let (m, b, h) = apply(
                status,
                Method::POST,
                b"x",
                &[("content-type", "application/json")],
                &same,
                true,
            );
            assert!(m == Method::GET && b.is_empty() && h.is_empty());
            let (m, b, _) = apply(status, Method::PUT, b"x", &[], &same, true);
            assert_eq!((m, b), (Method::PUT, HyperBytes::from_static(b"x")));
        }
        for status in [
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::PERMANENT_REDIRECT,
        ] {
            let (m, b, _) = apply(status, Method::POST, b"k", &[], &same, true);
            assert_eq!((m, b), (Method::POST, HyperBytes::from_static(b"k")));
        }
    }

    #[test]
    fn live_http_303_and_userinfo_auth_redirects() {
        let seen = run_on_bex_scheduler(2, async {
            let l1 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a1 = l1.local_addr().unwrap();
            let l2 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a2 = l2.local_addr().unwrap();

            let reqs = Arc::new(Mutex::new(Vec::new()));
            let reqs_bg = Arc::clone(&reqs);
            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);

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

                let captured = vec![
                    serve_once(&l1, r303).await,
                    serve_once(&l1, r200_head).await,
                    serve_once(&l1, r303).await,
                    serve_once(&l1, r200_ok).await,
                    serve_once(&l1, &r_same).await,
                    serve_once(&l1, &r_cross).await,
                    serve_once(&l2, r200_ok).await,
                    serve_once(&l1, r200_ok).await,
                ];
                *reqs_bg.lock().unwrap() = captured;
                done_bg.store(true, Ordering::Release);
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

            while !done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
            reqs.lock().unwrap().clone()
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

            // If the proxy task panics it drops `captured_tx`, which ends the
            // wait for `captured` below.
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

            timeout(Duration::from_secs(5), captured)
                .await
                .expect("the proxy task stalled")
                .expect("the proxy task panicked")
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

    /// The VM's client sends the whole URL across origins, so the BAML suites,
    /// which run on both, only cover a redirect within one.
    #[test]
    fn referer_hides_the_path_from_other_origins() {
        let url = |s: &str| url::Url::parse(s).unwrap();
        assert_eq!(
            redirect_referer(&url("https://a.test/x"), &url("http://a.test/")),
            None
        );
        assert_eq!(
            redirect_referer(&url("https://a.test/x?token=1"), &url("https://b.test/")).as_deref(),
            Some("https://a.test/")
        );
        assert_eq!(
            redirect_referer(&url("https://a.test/x?q=1#f"), &url("https://a.test/y")).as_deref(),
            Some("https://a.test/x?q=1")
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
        let response = crate::http::_ResponseBody::streaming();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&response.state);
        let stop_bg = Arc::clone(&stop);
        // Another thread keeps checking the body while `text` fails on it:
        // it must never see anything but `Streaming`.
        let watcher = std::thread::spawn(move || {
            let mut seen_other = false;
            while !stop_bg.load(Ordering::Acquire) {
                let s = state.lock().unwrap();
                seen_other |= !matches!(*s, ResponseBodyState::Streaming(_));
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
    ) -> Arc<Mutex<SseInner>> {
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
        let deadline = resp.body.deadline;
        let state = std::mem::replace(
            &mut *resp.body.state.lock().unwrap(),
            ResponseBodyState::Consumed,
        );
        let ResponseBodyState::Live(body) = state else {
            panic!("a live body");
        };
        let content_type = crate::sse::content_type_header(&resp.headers);
        Arc::new(Mutex::new(SseInner::new(
            body,
            content_type,
            deadline,
            total_timeout,
        )))
    }

    /// Starts `count` concurrent `next` calls, each reporting its result.
    fn spawn_readers(
        inner: &Arc<Mutex<SseInner>>,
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
                    let res = describe_sse(&next_sse_batch(&inner).await);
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
        use crate::bindings::http::_SseState::Rust as _;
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

            crate::http::_SseState {
                inner: SseBackend::Native(inner),
            }
            .close()
            .await;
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

            let inner = open_test_sse(addr, Some(Duration::from_millis(250))).await;
            let first = describe_sse(&next_sse_batch(&inner).await);
            assert!(first.contains("\"one\""), "{first}");

            // "two" arrives well before the deadline but is not read until
            // after it.
            let deadline = inner.lock().unwrap().deadline.unwrap();
            while Instant::now() < deadline + Duration::from_millis(20) {
                bex2_async_io::sleep(Duration::from_millis(10)).await;
            }
            // An event parsed before the deadline is still handed out.
            inner.lock().unwrap().pending.push(SseEvent {
                event: "message".to_string(),
                data: "parsed".to_string(),
                id: None,
            });
            let parsed = describe_sse(&next_sse_batch(&inner).await);
            assert!(parsed.contains("\"parsed\""), "{parsed}");
            let late = describe_sse(&next_sse_batch(&inner).await);
            assert!(late.starts_with("Timeout("), "{late}");
            assert_eq!(describe_sse(&next_sse_batch(&inner).await), "None");

            // A closed stream stays `null` past its deadline.
            inner.lock().unwrap().close();
            assert_eq!(describe_sse(&next_sse_batch(&inner).await), "None");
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

                let resp = execute_http_request_with_options(
                    Method::GET,
                    format!("http://{addr}/events"),
                    Vec::new(),
                    None,
                    Some(Duration::from_secs(3)),
                    Some(Duration::from_secs(2)),
                    &direct_transport(),
                )
                .await
                .unwrap_or_else(|_| panic!("request failed"));
                assert_eq!(resp.status_code, 500);
                let started = Instant::now();
                let res = read_body_preview(&resp.body, SSE_ERROR_BODY_LIMIT).await;
                let Ok((bytes, truncated)) = res else {
                    panic!("the preview failed after {:?}", started.elapsed());
                };
                assert!(started.elapsed() < Duration::from_secs(1));
                assert_eq!(bytes.len(), SSE_ERROR_BODY_LIMIT);
                assert_eq!(truncated, want_truncated, "chunked: {chunked}");
                release.store(true, Ordering::Release);
            }
        });
    }

    #[test]
    fn redirect_policy_allows_same_origin_unspecified_local_listeners() {
        for base in [
            "http://0.0.0.0:8000/start",
            "http://[::]:8000/start",
            "http://[::ffff:0.0.0.0]:8000/start",
        ] {
            let current = url::Url::parse(base).unwrap();
            let same_origin = current.join("/final").unwrap();
            assert!(
                check_redirect_policy(&current, &same_origin, base).is_ok(),
                "expected same-origin redirect from {base} to succeed"
            );

            let loopback = url::Url::parse("http://127.0.0.1:8000/final").unwrap();
            assert!(
                check_redirect_policy(&current, &loopback, base).is_ok(),
                "expected redirect from {base} to loopback to succeed"
            );

            let external = url::Url::parse("http://example.com/final").unwrap();
            assert!(
                check_redirect_policy(&current, &external, base).is_err(),
                "expected redirect from {base} to external HTTP host to be refused"
            );
        }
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
                match next_sse_batch(&inner).await {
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
