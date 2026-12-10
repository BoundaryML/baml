#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::http::_ResponseBody {
        type Marker = crate::bindings::http::_ResponseBody::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_SseState {
        type Marker = crate::bindings::http::_SseState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_ServerState {
        type Marker = crate::bindings::http::_ServerState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_TlsKeys {
        type Marker = crate::bindings::http::_TlsKeys::Instance;
    }
}

use std::{
    str::FromStr as _,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use ::http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request as HttpRequest, Response as HttpResponse,
    StatusCode, Uri,
    header::{AUTHORIZATION, COOKIE, HOST, LOCATION, PROXY_AUTHORIZATION},
};
use baml_native_rt::{Any, AsyncCx, AsyncGc, AsyncRoot, BigInt, Bigint, Bytes, Func, Map, Str};
use bex2_async_io::{
    AsyncTcpStream, BexHyperExecutor, BexHyperTimer, ConnectDeadline, TlsStream,
    proxy::{
        ProxyMatcher, basic_auth_from_url, establish_http_proxy_tunnel, format_host_port,
        resolve_proxy, sanitize_url,
    },
    server_name_from_host, spawn_native, timeout,
};
use bytes::Bytes as HyperBytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use rustls::{ClientConfig, RootCertStore};

use crate::bindings::{
    AsyncGcThrow, AsyncPanic, OwnedThrow,
    errors::{InvalidArgument, Io, Timeout},
    http::{
        _ResponseBody::{self as ResponseBodyBindings, BytesError, TextError},
        _ServerState,
        _SseState::NextError,
        _TlsKeys, FetchError, Request, Response, SendError, SendSseError, Server, ServerRequest,
        SseStream, TlsConfig,
    },
    time::Duration as BamlDuration,
};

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

pub struct Natives;

pub(crate) enum ResponseBodyState {
    Live(Incoming),
    Buffered(Vec<u8>),
    Consumed,
}

pub mod http {
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    use hyper::body::Incoming;

    use crate::ResponseBodyState;

    pub struct _ResponseBody {
        pub(crate) state: Arc<Mutex<ResponseBodyState>>,
        pub(crate) deadline: Option<Instant>,
    }

    impl _ResponseBody {
        pub(crate) fn from_live(body: Incoming, deadline: Option<Instant>) -> Self {
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Live(body))),
                deadline,
            }
        }

        pub(crate) fn from_buffered(bytes: Vec<u8>) -> Self {
            Self {
                state: Arc::new(Mutex::new(ResponseBodyState::Buffered(bytes))),
                deadline: None,
            }
        }
    }

    pub struct _SseState;
    pub struct _ServerState;
    pub struct _TlsKeys;
}

/// Converts signed little-endian two's-complement nanosecond bytes into an
/// optional timeout duration. Non-positive values mean "no timeout" (`None`).
fn optional_timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
    let &last = bytes.last()?;
    if (last & 0x80) != 0 {
        return None;
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Some(Duration::from_nanos(u64::MAX));
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    let val = u64::from_le_bytes(buf);
    (val > 0).then(|| Duration::from_nanos(val))
}

fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

fn collect_response_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    let mut grouped: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let key = name.as_str().to_lowercase();
        let val = value.to_str().unwrap_or("").to_string();
        if let Some(existing) = grouped.iter_mut().find(|(k, _)| k == &key) {
            existing.1.push_str(", ");
            existing.1.push_str(&val);
        } else {
            grouped.push((key, val));
        }
    }
    grouped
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

fn host_header_value(parsed: &url::Url, use_tls: bool) -> String {
    let host = parsed.host_str().unwrap_or("");
    let default_port = if use_tls { 443 } else { 80 };
    match parsed.port() {
        Some(port) if port != default_port => format!("{host}:{port}"),
        _ => host.to_string(),
    }
}

fn origin_key(u: &url::Url) -> (String, Option<String>, Option<u16>) {
    (
        u.scheme().to_string(),
        u.host_str().map(str::to_ascii_lowercase),
        u.port_or_known_default(),
    )
}

fn has_header(headers: &[(String, String)], target: &HeaderName) -> bool {
    headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case(target.as_str()))
}

fn find_header<'a>(headers: &'a [(String, String)], target: &HeaderName) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target.as_str()))
        .map(|(_, v)| v.as_str())
}

fn apply_redirect_semantics(
    status: StatusCode,
    method: &mut Method,
    body_bytes: &mut HyperBytes,
    headers: &mut Vec<(String, String)>,
    current_url: &url::Url,
    next_url: &url::Url,
) {
    // Strip sensitive headers (and Host) on cross-origin redirect.
    if origin_key(current_url) != origin_key(next_url) {
        headers.retain(|(k, _)| {
            !k.eq_ignore_ascii_case(AUTHORIZATION.as_str())
                && !k.eq_ignore_ascii_case(PROXY_AUTHORIZATION.as_str())
                && !k.eq_ignore_ascii_case(COOKIE.as_str())
                && !k.eq_ignore_ascii_case(HOST.as_str())
        });
    }

    // Follow RFC 9110 redirect method/body semantics:
    // - 303 See Other (§15.4.4): convert non-GET/non-HEAD to GET and drop body;
    //   preserve HEAD as HEAD and GET as GET (dropping any payload headers/body).
    // - 301/302 (§15.4.2, §15.4.3): convert POST to GET and drop body; preserve other methods.
    // - 307/308 (§15.4.8, §15.4.9): preserve method and body unchanged.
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

async fn run_with_connect_deadline<F, T, E>(
    connect_deadline: Option<(ConnectDeadline, &'static str)>,
    parsed: &url::Url,
    fut: F,
    map_err: impl FnOnce(E) -> HttpRequestError,
) -> Result<T, HttpRequestError>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    if let Some((cd, kind)) = connect_deadline {
        match cd.run(fut).await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(e)) => Err(map_err(e)),
            Err(_) => Err(HttpRequestError::Timeout {
                message: format!("HTTP request to '{parsed}' timed out"),
                duration: Some(cd.limit()),
                timeout_type: kind,
            }),
        }
    } else {
        fut.await.map_err(map_err)
    }
}

struct RequestTransportOptions {
    proxy_matcher: ProxyMatcher,
    tls_config: Option<Arc<ClientConfig>>,
}

struct RequestWireMode<'a> {
    use_tls: bool,
    is_h2: bool,
    via_http_proxy: bool,
    proxy_basic_auth: Option<&'a str>,
}

fn build_hyper_request(
    method: &Method,
    parsed: &url::Url,
    mode: &RequestWireMode<'_>,
    headers: &[(String, String)],
    body_bytes: HyperBytes,
) -> Result<HttpRequest<Full<HyperBytes>>, HttpRequestError> {
    let uri_str = if mode.is_h2 || mode.via_http_proxy {
        sanitize_url(parsed)
    } else {
        let mut s = parsed.path().to_string();
        if s.is_empty() {
            s.push('/');
        }
        if let Some(q) = parsed.query() {
            s.push('?');
            s.push_str(q);
        }
        s
    };
    let uri = Uri::from_str(&uri_str).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP URI for '{parsed}': {e}"))
    })?;

    let mut builder = HttpRequest::builder().method(method.clone()).uri(uri);
    let mut has_host = false;
    let mut has_proxy_auth = false;
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| HttpRequestError::Io(format!("Invalid HTTP header name '{k}': {e}")))?;
        if name == PROXY_AUTHORIZATION {
            if !mode.via_http_proxy {
                // Never forward Proxy-Authorization to origin servers.
                continue;
            }
            has_proxy_auth = true;
        }
        let val = HeaderValue::from_str(v).map_err(|e| {
            HttpRequestError::Io(format!("Invalid HTTP header value for '{k}': {e}"))
        })?;
        if name == HOST {
            has_host = true;
        }
        builder = builder.header(name, val);
    }
    if mode.via_http_proxy
        && !has_proxy_auth
        && let Some(proxy_auth) = mode.proxy_basic_auth
    {
        let hv = HeaderValue::from_str(proxy_auth).map_err(|e| {
            HttpRequestError::Io(format!("Invalid Proxy-Authorization header value: {e}"))
        })?;
        builder = builder.header(PROXY_AUTHORIZATION, hv);
    }
    if !mode.is_h2 && !has_host {
        let host_val = host_header_value(parsed, mode.use_tls);
        if let Ok(hv) = HeaderValue::from_str(&host_val) {
            builder = builder.header(HOST, hv);
        }
    }

    builder.body(Full::new(body_bytes)).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP request for '{parsed}': {e}"))
    })
}

async fn send_single_hop(
    method: &Method,
    parsed: &url::Url,
    headers: &[(String, String)],
    body_bytes: HyperBytes,
    connect_limit: Option<(Duration, &'static str)>,
    transport: &RequestTransportOptions,
) -> Result<HttpResponse<Incoming>, HttpRequestError> {
    let use_tls = match parsed.scheme() {
        "http" => false,
        "https" => true,
        other => {
            return Err(HttpRequestError::Io(format!(
                "HTTP request to '{parsed}' failed: unsupported URL scheme '{other}'"
            )));
        }
    };

    let host = parsed.host_str().ok_or_else(|| {
        HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: missing host"))
    })?;
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if use_tls { 443 } else { 80 });
    let target_addr = format_host_port(host, port);

    let proxy = resolve_proxy(parsed, &transport.proxy_matcher).map_err(|e| {
        HttpRequestError::Io(format!(
            "HTTP proxy configuration for '{parsed}' failed: {e}"
        ))
    })?;
    let tcp_addr = proxy
        .as_ref()
        .map_or(target_addr.as_str(), |p| p.connect_addr.as_str());

    let connect_deadline = connect_limit.map(|(limit, kind)| (ConnectDeadline::start(limit), kind));

    let tcp = run_with_connect_deadline(
        connect_deadline,
        parsed,
        AsyncTcpStream::connect(tcp_addr),
        |e| HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {e}")),
    )
    .await?;

    if use_tls {
        if let Some(proxy_cfg) = proxy.as_ref() {
            let proxy_auth =
                find_header(headers, &PROXY_AUTHORIZATION).or(proxy_cfg.basic_auth.as_deref());
            run_with_connect_deadline(
                connect_deadline,
                parsed,
                establish_http_proxy_tunnel(&tcp, &target_addr, proxy_auth),
                |e| HttpRequestError::Io(format!("HTTP proxy CONNECT to '{parsed}' failed: {e}")),
            )
            .await?;
        }

        let server_name = server_name_from_host(host).map_err(|e| {
            HttpRequestError::Io(format!("HTTP invalid TLS server name '{host}': {e}"))
        })?;
        let tls_cfg = transport
            .tls_config
            .as_ref()
            .map_or_else(tls_client_config, Arc::clone);
        let tls = run_with_connect_deadline(
            connect_deadline,
            parsed,
            TlsStream::connect(tcp, server_name, tls_cfg),
            |e| HttpRequestError::Io(format!("HTTP TLS handshake to '{parsed}' failed: {e}")),
        )
        .await?;

        let is_h2 = tls.alpn_protocol() == Some(b"h2");
        let mode = RequestWireMode {
            use_tls: true,
            is_h2,
            via_http_proxy: false,
            proxy_basic_auth: None,
        };
        let req = build_hyper_request(method, parsed, &mode, headers, body_bytes)?;
        if is_h2 {
            let (mut sender, conn) =
                hyper::client::conn::http2::Builder::new(BexHyperExecutor::new())
                    .timer(BexHyperTimer::new())
                    .handshake(tls)
                    .await
                    .map_err(|e| {
                        HttpRequestError::Io(format!("HTTP/2 handshake to '{parsed}' failed: {e}"))
                    })?;
            let _driver = spawn_native(async move {
                let _ = conn.await;
            });
            sender.send_request(req).await.map_err(|e| {
                HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {e}"))
            })
        } else {
            let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
                .handshake(tls)
                .await
                .map_err(|e| {
                    HttpRequestError::Io(format!("HTTP/1.1 handshake to '{parsed}' failed: {e}"))
                })?;
            let _driver = spawn_native(async move {
                let _ = conn.await;
            });
            sender.send_request(req).await.map_err(|e| {
                HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {e}"))
            })
        }
    } else {
        let mode = RequestWireMode {
            use_tls: false,
            is_h2: false,
            via_http_proxy: proxy.is_some(),
            proxy_basic_auth: proxy.as_ref().and_then(|p| p.basic_auth.as_deref()),
        };
        let req = build_hyper_request(method, parsed, &mode, headers, body_bytes)?;
        let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
            .handshake(tcp)
            .await
            .map_err(|e| {
                HttpRequestError::Io(format!("HTTP/1.1 handshake to '{parsed}' failed: {e}"))
            })?;
        let _driver = spawn_native(async move {
            let _ = conn.await;
        });
        sender
            .send_request(req)
            .await
            .map_err(|e| HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {e}")))
    }
}

async fn execute_http_request(
    method: Method,
    url_str: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let transport = RequestTransportOptions {
        proxy_matcher: ProxyMatcher::from_env(),
        tls_config: None,
    };
    execute_http_request_with_options(
        method,
        url_str,
        headers,
        body,
        total_timeout,
        connect_timeout,
        transport,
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
    transport: RequestTransportOptions,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let mut current_url = url::Url::parse(&url_str).map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP request for '{url_str}': {e}"))
    })?;

    let mut body_bytes = match body {
        Some(b) if !b.is_empty() => HyperBytes::from(b.into_bytes()),
        _ => HyperBytes::new(),
    };

    let deadline = total_timeout.map(|d| Instant::now() + d);

    let run_hops = async {
        for hop in 0..=MAX_REDIRECTS {
            // Synthesize Basic auth from URL userinfo unless an explicit Authorization
            // header is already present. Cross-origin redirects strip Authorization
            // before the next iteration.
            if !has_header(&headers, &AUTHORIZATION)
                && let Some(basic_auth) = basic_auth_from_url(&current_url)
            {
                headers.push((AUTHORIZATION.as_str().to_string(), basic_auth));
            }

            let remaining_total = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            let effective_connect = match (remaining_total, connect_timeout) {
                (Some(t), Some(c)) => {
                    if c < t {
                        Some((c, "connect_timeout"))
                    } else {
                        Some((t, "timeout"))
                    }
                }
                (Some(t), None) => Some((t, "timeout")),
                (None, Some(c)) => Some((c, "connect_timeout")),
                (None, None) => None,
            };

            let resp = send_single_hop(
                &method,
                &current_url,
                &headers,
                body_bytes.clone(),
                effective_connect,
                &transport,
            )
            .await?;

            let status = resp.status();
            let is_redirect = matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            );
            if is_redirect
                && let Some(loc_val) = resp.headers().get(LOCATION)
                && let Ok(loc_str) = loc_val.to_str()
            {
                if hop == MAX_REDIRECTS {
                    return Err(HttpRequestError::Io(format!(
                        "HTTP request to '{current_url}' exceeded maximum redirects ({MAX_REDIRECTS})"
                    )));
                }
                let next_url = current_url.join(loc_str).map_err(|e| {
                    HttpRequestError::Io(format!(
                        "HTTP redirect location '{loc_str}' from '{current_url}' is invalid: {e}"
                    ))
                })?;

                apply_redirect_semantics(
                    status,
                    &mut method,
                    &mut body_bytes,
                    &mut headers,
                    &current_url,
                    &next_url,
                );

                current_url = next_url;
                continue;
            }

            let status_code = i64::from(status.as_u16());
            let final_url = current_url.to_string();
            let resp_headers = collect_response_headers(resp.headers());
            let body_handle = crate::http::_ResponseBody::from_live(resp.into_body(), deadline);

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
            Err(_) => Err(HttpRequestError::Timeout {
                message: format!("HTTP request to '{url_str}' timed out"),
                duration: Some(limit),
                timeout_type: "timeout",
            }),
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
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let state = {
        let mut guard = state_arc.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *guard, ResponseBodyState::Consumed)
    };
    match state {
        ResponseBodyState::Buffered(bytes) => Ok((bytes, true)),
        ResponseBodyState::Consumed => Err(HttpRequestError::Io(
            "HTTP response body has already been consumed".to_string(),
        )),
        ResponseBodyState::Live(incoming) => {
            let collect_fut = incoming.collect();
            let collected = if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(HttpRequestError::Timeout {
                        message: "HTTP response body read timed out".to_string(),
                        duration: None,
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
                            duration: None,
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
        if req.method.is_empty() {
            return Err(SendError::InvalidArgument(cx.with_gc(|gc| {
                gc.alloc_async(InvalidArgument::Owned {
                    message: "baml.http.send: Request.method cannot be empty".to_string(),
                })
            })));
        }
        let Ok(method) = Method::from_str(&req.method) else {
            return Err(SendError::InvalidArgument(cx.with_gc(|gc| {
                gc.alloc_async(InvalidArgument::Owned {
                    message: format!("baml.http.send: invalid HTTP method `{}`", req.method),
                })
            })));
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

    #[allow(unused_variables)]
    async fn _send_sse<'s>(
        cx: &mut AsyncCx<'s>,
        request: AsyncRoot<'s, Request::Instance>,
        timeout_nanos: AsyncRoot<'s, Bigint>,
        connect_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, SseStream::Instance>, SendSseError<'s>> {
        todo!("implement baml.http._send_sse")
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

    #[allow(unused_variables)]
    async fn new_streaming<'s>(
        cx: &mut AsyncCx<'s>,
        status_code: i64,
        headers: AsyncRoot<'s, Map<Str, Str>>,
    ) -> Result<AsyncRoot<'s, Response::Instance>, AsyncPanic<'s>> {
        todo!("implement baml.http.Response.new_streaming")
    }
}

#[allow(unused_variables)]
impl crate::bindings::http::Server::Rust for Natives {
    async fn bind<'s>(
        cx: &mut AsyncCx<'s>,
        addr: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Server::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        todo!("implement baml.http.Server.bind")
    }

    async fn _serve<'s>(
        cx: &mut AsyncCx<'s>,
        state: AsyncRoot<'s, _ServerState::Instance>,
        handler: AsyncRoot<'s, Func<(ServerRequest::Instance,), Response::Instance>>,
        websocket: AsyncRoot<'s, Func<(ServerRequest::Instance,), Any>>,
        tls_keys: Option<AsyncRoot<'s, _TlsKeys::Instance>>,
        allow_tls1_2: bool,
        tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
        allow_http1: bool,
        allow_http2: bool,
        max_body_size: i64,
        max_connections: i64,
        header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<std::convert::Infallible, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        todo!("implement baml.http.Server._serve")
    }
}

#[allow(unused_variables)]
impl crate::bindings::http::TlsConfig::Rust for Natives {
    async fn _new<'s>(
        cx: &mut AsyncCx<'s>,
        cert_pem: AsyncRoot<'s, Bytes>,
        key_pem: AsyncRoot<'s, Bytes>,
        allow_tls1_2: bool,
        handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, TlsConfig::Instance>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
    {
        todo!("implement baml.http.TlsConfig._new")
    }
}

impl crate::bindings::http::_ResponseBody::Rust for crate::http::_ResponseBody {
    async fn text(&self) -> Result<String, TextError> {
        let state_arc = Arc::clone(&self.state);
        let deadline = self.deadline;
        let (bytes, is_buffered) =
            consume_response_bytes(state_arc, deadline)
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
        let (bytes, _) =
            consume_response_bytes(state_arc, deadline)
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

    #[allow(unused_variables)]
    async fn write(&self, data: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        todo!("implement baml.http._ResponseBody.write")
    }

    async fn end(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        todo!("implement baml.http._ResponseBody.end")
    }
}

#[allow(unused_variables)]
impl crate::bindings::http::_SseState::Rust for crate::http::_SseState {
    async fn next(&self) -> Result<Option<String>, NextError> {
        todo!("implement baml.http._SseState.next")
    }

    async fn close(&self) {
        todo!("implement baml.http._SseState.close")
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::items_after_statements, unsafe_code)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        future::Future,
        net::Shutdown,
        ptr,
        sync::{
            Condvar,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    use bex2_abi::{OSWorker, Runtime};
    use bex2_async_io::AsyncTcpListener;
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};

    use super::*;
    use crate::bindings::http::_ResponseBody::Rust as _;

    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    fn run_on_bex_scheduler<F, T>(workers: usize, fut: F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let _guard = TEST_SCHED_LOCK.lock().unwrap();
        let _ = bex2_netpoll::BexNetPoller::global();

        let done = Arc::new((Mutex::new(None::<T>), Condvar::new()));
        let done_bg = Arc::clone(&done);
        let stop_root = Arc::new(AtomicBool::new(false));
        let stop_root_bg = Arc::clone(&stop_root);

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), workers);
        let mut main_worker = OSWorker::new(Arc::clone(&rt));

        let _handle = sched.spawn_native_future(async move {
            let val = fut.await;
            {
                let (lock, cv) = &*done_bg;
                *lock.lock().unwrap() = Some(val);
                cv.notify_all();
            }
            stop_root_bg.store(true, Ordering::Release);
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

        let (lock, _) = &*done;
        lock.lock()
            .unwrap()
            .take()
            .expect("future completed before root exited")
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
            let resp = execute_http_request(
                Method::GET,
                url,
                vec![("x-client".to_string(), "test".to_string())],
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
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

            let resp = execute_http_request(
                Method::GET,
                format!("http://{addr}/start"),
                Vec::new(),
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
            )
            .await
            .unwrap_or_else(|_| panic!("HTTP redirect request failed"));
            assert_eq!(resp.status_code, 200);
            assert_eq!(resp.url, format!("http://{addr}/final"));
            assert_eq!(resp.body.text().await.unwrap(), "arrived");

            let timed_out = execute_http_request(
                Method::GET,
                format!("http://{addr}/slow"),
                Vec::new(),
                None,
                Some(Duration::from_millis(30)),
                None,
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
        let mut ca_reader = std::io::Cursor::new(TEST_CA_CERT_PEM.as_bytes());
        let ca_certs: Vec<_> = rustls_pemfile::certs(&mut ca_reader)
            .collect::<Result<_, _>>()
            .expect("parse test CA PEM");
        let mut leaf_reader = std::io::Cursor::new(TEST_LEAF_CERT_PEM.as_bytes());
        let leaf_certs: Vec<_> = rustls_pemfile::certs(&mut leaf_reader)
            .collect::<Result<_, _>>()
            .expect("parse test leaf PEM");
        let mut key_reader = std::io::Cursor::new(TEST_LEAF_KEY_PEM.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader)
            .expect("parse test key PEM")
            .expect("missing test key");

        let mut server_cfg = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("server TLS versions")
            .with_no_client_auth()
            .with_single_cert(leaf_certs, key)
            .expect("server TLS cert");
        server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];

        let mut roots = RootCertStore::empty();
        for cert in &ca_certs {
            roots.add(cert.clone()).expect("add test root CA cert");
        }
        let mut client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("client TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];

        (Arc::new(server_cfg), Arc::new(client_cfg))
    }

    async fn read_http_headers(stream: &AsyncTcpStream) -> String {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).await.unwrap();
            assert!(n > 0, "unexpected EOF while reading headers");
            buf.push(byte[0]);
        }
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn ipv6_bracketed_tls_server_name_parsing() {
        let parsed = url::Url::parse("https://[::1]:8443/v1/test").unwrap();
        assert_eq!(parsed.host_str(), Some("[::1]"));
        let sn = server_name_from_host(parsed.host_str().unwrap()).unwrap();
        assert_eq!(
            sn,
            rustls_pki_types::ServerName::IpAddress(
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST).into()
            )
        );
        let sn_v6 = server_name_from_host("[2001:db8::1]").unwrap();
        assert!(matches!(sn_v6, rustls_pki_types::ServerName::IpAddress(_)));
        let sn_dns = server_name_from_host("api.example.com").unwrap();
        assert!(matches!(sn_dns, rustls_pki_types::ServerName::DnsName(_)));
    }

    #[test]
    fn proxy_env_reads_upper_and_lower_case_vars() {
        const KEYS: [&str; 9] = [
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "NO_PROXY",
            "no_proxy",
            "REQUEST_METHOD",
        ];

        struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                for (k, v) in &self.0 {
                    match v {
                        Some(val) => unsafe { std::env::set_var(k, val) },
                        None => unsafe { std::env::remove_var(k) },
                    }
                }
            }
        }

        let _lock = TEST_SCHED_LOCK.lock().unwrap();
        let saved: Vec<_> = KEYS.iter().map(|&k| (k, std::env::var_os(k))).collect();
        let _guard = EnvGuard(saved);
        for k in KEYS {
            unsafe { std::env::remove_var(k) };
        }

        let http_url = url::Url::parse("http://example.com/a").unwrap();
        let https_url = url::Url::parse("https://example.com/a").unwrap();

        unsafe {
            std::env::set_var("HTTP_PROXY", "http://upper-http:8080");
            std::env::set_var("HTTPS_PROXY", "http://upper-https:8443");
            std::env::set_var("NO_PROXY", "upper.local");
        }
        let upper = ProxyMatcher::from_env();
        assert_eq!(
            resolve_proxy(&http_url, &upper)
                .unwrap()
                .unwrap()
                .connect_addr,
            "upper-http:8080"
        );
        assert_eq!(
            resolve_proxy(&https_url, &upper)
                .unwrap()
                .unwrap()
                .connect_addr,
            "upper-https:8443"
        );
        assert!(
            resolve_proxy(&url::Url::parse("http://upper.local/").unwrap(), &upper)
                .unwrap()
                .is_none()
        );

        for k in KEYS {
            unsafe { std::env::remove_var(k) };
        }
        unsafe {
            std::env::set_var("http_proxy", "http://lower-http:8080");
            std::env::set_var("https_proxy", "http://lower-https:8443");
            std::env::set_var("no_proxy", "lower.local");
        }
        let lower = ProxyMatcher::from_env();
        assert_eq!(
            resolve_proxy(&http_url, &lower)
                .unwrap()
                .unwrap()
                .connect_addr,
            "lower-http:8080"
        );
        assert_eq!(
            resolve_proxy(&https_url, &lower)
                .unwrap()
                .unwrap()
                .connect_addr,
            "lower-https:8443"
        );
        assert!(
            resolve_proxy(&url::Url::parse("https://lower.local/").unwrap(), &lower)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn redirect_method_and_header_semantics_rfc9110() {
        let orig = url::Url::parse("http://a.example/start").unwrap();
        let same = url::Url::parse("http://a.example/next").unwrap();
        let cross = url::Url::parse("http://b.example/next").unwrap();

        // 303 See Other preserves HEAD and strips body/content headers.
        let mut method = Method::HEAD;
        let mut body = HyperBytes::from_static(b"");
        let mut headers = vec![
            ("authorization".to_string(), "Bearer tok".to_string()),
            ("content-type".to_string(), "text/plain".to_string()),
        ];
        apply_redirect_semantics(
            StatusCode::SEE_OTHER,
            &mut method,
            &mut body,
            &mut headers,
            &orig,
            &same,
        );
        assert_eq!(method, Method::HEAD);
        assert!(body.is_empty());
        assert!(headers.iter().any(|(k, _)| k == "authorization"));
        assert!(!headers.iter().any(|(k, _)| k == "content-type"));

        // 303 See Other converts PUT -> GET and drops body; cross-origin strips sensitive headers.
        let mut method = Method::PUT;
        let mut body = HyperBytes::from_static(b"payload");
        let mut headers = vec![
            ("Authorization".to_string(), "Basic abc".to_string()),
            ("Proxy-Authorization".to_string(), "Basic def".to_string()),
            ("Cookie".to_string(), "sid=1".to_string()),
            ("Host".to_string(), "a.example".to_string()),
            ("Content-Length".to_string(), "7".to_string()),
            ("X-Keep".to_string(), "yes".to_string()),
        ];
        apply_redirect_semantics(
            StatusCode::SEE_OTHER,
            &mut method,
            &mut body,
            &mut headers,
            &orig,
            &cross,
        );
        assert_eq!(method, Method::GET);
        assert!(body.is_empty());
        assert_eq!(headers, vec![("X-Keep".to_string(), "yes".to_string())]);

        // 301/302 convert POST -> GET, preserve PUT/HEAD.
        for status in [StatusCode::MOVED_PERMANENTLY, StatusCode::FOUND] {
            let mut m_post = Method::POST;
            let mut b_post = HyperBytes::from_static(b"x");
            let mut h_post = vec![("content-type".to_string(), "application/json".to_string())];
            apply_redirect_semantics(status, &mut m_post, &mut b_post, &mut h_post, &orig, &same);
            assert_eq!(m_post, Method::GET);
            assert!(b_post.is_empty());
            assert!(h_post.is_empty());

            let mut m_put = Method::PUT;
            let mut b_put = HyperBytes::from_static(b"x");
            let mut h_put = vec![("content-type".to_string(), "application/json".to_string())];
            apply_redirect_semantics(status, &mut m_put, &mut b_put, &mut h_put, &orig, &same);
            assert_eq!(m_put, Method::PUT);
            assert_eq!(b_put, HyperBytes::from_static(b"x"));
            assert_eq!(h_put.len(), 1);
        }

        // 307/308 preserve POST and body unchanged.
        for status in [
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::PERMANENT_REDIRECT,
        ] {
            let mut m = Method::POST;
            let mut b = HyperBytes::from_static(b"keep-me");
            let mut h = vec![("content-type".to_string(), "text/plain".to_string())];
            apply_redirect_semantics(status, &mut m, &mut b, &mut h, &orig, &same);
            assert_eq!(m, Method::POST);
            assert_eq!(b, HyperBytes::from_static(b"keep-me"));
            assert_eq!(h.len(), 1);
        }
    }

    #[test]
    fn live_http_303_head_preserves_head_and_post_becomes_get() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let captured = Arc::new(Mutex::new(Vec::<String>::new()));
            let captured_bg = Arc::clone(&captured);
            let server_done = Arc::new(AtomicBool::new(false));
            let server_done_bg = Arc::clone(&server_done);

            let _server = spawn_native(async move {
                for _ in 0..2 {
                    // Hop 1: 303 See Other -> /dest
                    let (s1, _) = listener.accept().await.unwrap();
                    let req1 = read_http_headers(&s1).await;
                    captured_bg
                        .lock()
                        .unwrap()
                        .push(req1.lines().next().unwrap_or("").to_string());
                    let r1 = concat!(
                        "HTTP/1.1 303 See Other\r\n",
                        "Location: /dest\r\n",
                        "Content-Length: 0\r\n",
                        "Connection: close\r\n",
                        "\r\n"
                    );
                    s1.write_all(r1.as_bytes()).await.unwrap();
                    let _ = s1.shutdown(Shutdown::Write);

                    // Hop 2: 200 OK
                    let (s2, _) = listener.accept().await.unwrap();
                    let req2 = read_http_headers(&s2).await;
                    let first_line = req2.lines().next().unwrap_or("").to_string();
                    let is_head = first_line.starts_with("HEAD ");
                    captured_bg.lock().unwrap().push(first_line);
                    let r2 = if is_head {
                        concat!(
                            "HTTP/1.1 200 OK\r\n",
                            "Content-Length: 2\r\n",
                            "Connection: close\r\n",
                            "\r\n"
                        )
                    } else {
                        concat!(
                            "HTTP/1.1 200 OK\r\n",
                            "Content-Length: 2\r\n",
                            "Connection: close\r\n",
                            "\r\n",
                            "ok"
                        )
                    };
                    s2.write_all(r2.as_bytes()).await.unwrap();
                    let _ = s2.shutdown(Shutdown::Write);
                }
                server_done_bg.store(true, Ordering::Release);
            });

            // 1. HEAD -> 303 must stay HEAD.
            let head_resp = execute_http_request_with_options(
                Method::HEAD,
                format!("http://{addr}/r303"),
                Vec::new(),
                None,
                Some(Duration::from_secs(5)),
                None,
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("HEAD 303 request failed"));
            assert_eq!(head_resp.status_code, 200);
            assert_eq!(head_resp.body.text().await.unwrap(), "");

            // 2. POST -> 303 must become GET.
            let post_resp = execute_http_request_with_options(
                Method::POST,
                format!("http://{addr}/r303"),
                vec![("content-type".to_string(), "text/plain".to_string())],
                Some("payload".to_string()),
                Some(Duration::from_secs(5)),
                None,
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("POST 303 request failed"));
            assert_eq!(post_resp.status_code, 200);
            assert_eq!(post_resp.body.text().await.unwrap(), "ok");

            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
            let lines = captured.lock().unwrap().clone();
            assert_eq!(
                lines,
                vec![
                    "HEAD /r303 HTTP/1.1",
                    "HEAD /dest HTTP/1.1",
                    "POST /r303 HTTP/1.1",
                    "GET /dest HTTP/1.1",
                ]
            );
        });
    }

    #[test]
    fn live_http_url_userinfo_basic_auth_and_cross_origin_redirect_strip() {
        run_on_bex_scheduler(2, async {
            let l1 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a1 = l1.local_addr().unwrap();
            let l2 = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let a2 = l2.local_addr().unwrap();

            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let seen_bg = Arc::clone(&seen);
            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);

            let _server = spawn_native(async move {
                // Request 1: userinfo synthesized Basic auth -> cross-origin redirect to a2
                let (s1, _) = l1.accept().await.unwrap();
                let h1 = read_http_headers(&s1).await;
                seen_bg.lock().unwrap().push(h1);
                let r1 = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{a2}/after\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                s1.write_all(r1.as_bytes()).await.unwrap();
                let _ = s1.shutdown(Shutdown::Write);

                let (s2, _) = l2.accept().await.unwrap();
                let h2 = read_http_headers(&s2).await;
                seen_bg.lock().unwrap().push(h2);
                let r2 = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone";
                s2.write_all(r2.as_bytes()).await.unwrap();
                let _ = s2.shutdown(Shutdown::Write);

                // Request 2: explicit Authorization header beats URL userinfo
                let (s3, _) = l1.accept().await.unwrap();
                let h3 = read_http_headers(&s3).await;
                seen_bg.lock().unwrap().push(h3);
                let r3 = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                s3.write_all(r3.as_bytes()).await.unwrap();
                let _ = s3.shutdown(Shutdown::Write);

                done_bg.store(true, Ordering::Release);
            });

            // 1. URL userinfo with percent-encoded colon -> Basic YWxpY2U6czplY3JldA==
            let resp = execute_http_request_with_options(
                Method::GET,
                format!("http://alice:s%3Aecret@{a1}/start"),
                Vec::new(),
                None,
                Some(Duration::from_secs(5)),
                None,
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("userinfo request failed"));
            assert_eq!(resp.status_code, 200);
            assert_eq!(resp.body.text().await.unwrap(), "done");

            // 2. Explicit Authorization header must NOT be overridden by URL userinfo.
            let resp2 = execute_http_request_with_options(
                Method::GET,
                format!("http://alice:secret@{a1}/explicit"),
                vec![(
                    "Authorization".to_string(),
                    "Bearer custom-token".to_string(),
                )],
                None,
                Some(Duration::from_secs(5)),
                None,
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("explicit auth request failed"));
            assert_eq!(resp2.status_code, 200);
            assert_eq!(resp2.body.text().await.unwrap(), "ok");

            while !done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
            let reqs = seen.lock().unwrap().clone();
            assert_eq!(reqs.len(), 3);
            assert!(
                reqs[0]
                    .to_ascii_lowercase()
                    .contains("authorization: basic ywxpy2u6czply3jlda=="),
                "expected synthesized Basic auth on hop 1, got:\n{}",
                reqs[0]
            );
            assert!(
                !reqs[1].to_ascii_lowercase().contains("authorization:"),
                "expected Authorization stripped on cross-origin hop 2, got:\n{}",
                reqs[1]
            );
            assert!(
                reqs[2]
                    .to_ascii_lowercase()
                    .contains("authorization: bearer custom-token"),
                "expected explicit Authorization preserved, got:\n{}",
                reqs[2]
            );
        });
    }

    #[test]
    fn live_http_proxy_absolute_uri_and_https_connect_tunnel() {
        run_on_bex_scheduler(2, async {
            let (server_tls, client_tls) = load_test_tls_configs();
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let captured_http = Arc::new(Mutex::new(String::new()));
            let captured_http_bg = Arc::clone(&captured_http);
            let captured_connect = Arc::new(Mutex::new(String::new()));
            let captured_connect_bg = Arc::clone(&captured_connect);
            let captured_origin = Arc::new(Mutex::new(String::new()));
            let captured_origin_bg = Arc::clone(&captured_origin);
            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);

            let _proxy = spawn_native(async move {
                // Connection 1: plain HTTP through HTTP proxy (absolute-URI request-target)
                let (s_http, _) = proxy_listener.accept().await.unwrap();
                let req_http = read_http_headers(&s_http).await;
                *captured_http_bg.lock().unwrap() = req_http;
                let r_http = "HTTP/1.1 200 OK\r\nContent-Length: 14\r\nConnection: close\r\n\r\nvia-http-proxy";
                s_http.write_all(r_http.as_bytes()).await.unwrap();
                let _ = s_http.shutdown(Shutdown::Write);

                // Connection 2: HTTPS through HTTP CONNECT tunnel + TLS origin inside tunnel
                let (s_conn, _) = proxy_listener.accept().await.unwrap();
                let req_connect = read_http_headers(&s_conn).await;
                *captured_connect_bg.lock().unwrap() = req_connect;
                s_conn
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();

                let mut tls = TlsStream::accept(s_conn, server_tls).await.unwrap();
                let mut inner = Vec::with_capacity(512);
                let mut b = [0u8; 1];
                while !inner.ends_with(b"\r\n\r\n") {
                    let n = tls.read(&mut b).await.unwrap();
                    assert!(n > 0);
                    inner.push(b[0]);
                }
                *captured_origin_bg.lock().unwrap() = String::from_utf8(inner).unwrap();
                let r_https = "HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\nvia-https-connect";
                tls.write_all(r_https.as_bytes()).await.unwrap();
                tls.shutdown().await.unwrap();

                done_bg.store(true, Ordering::Release);
            });

            let proxy_url = format!("http://puser:ppass@{proxy_addr}");

            // 1. Plain HTTP via proxy -> absolute-URI request-target, Proxy-Authorization present.
            let resp_http = execute_http_request_with_options(
                Method::GET,
                "http://origin.test:8080/hello?x=1#frag".to_string(),
                Vec::new(),
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().http(&proxy_url).build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("HTTP via proxy failed"));
            assert_eq!(resp_http.status_code, 200);
            assert_eq!(resp_http.body.text().await.unwrap(), "via-http-proxy");

            // 2. HTTPS via CONNECT tunnel -> CONNECT carries Proxy-Authorization, origin does NOT.
            let resp_https = execute_http_request_with_options(
                Method::GET,
                "https://localhost:443/secure".to_string(),
                vec![(
                    "Proxy-Authorization".to_string(),
                    "Basic c2VjcmV0OnByb3h5".to_string(),
                )],
                None,
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(2)),
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().https(&proxy_url).build(),
                    tls_config: Some(client_tls),
                },
            )
            .await
            .unwrap_or_else(|_| panic!("HTTPS via CONNECT proxy failed"));
            assert_eq!(resp_https.status_code, 200);
            assert_eq!(resp_https.body.text().await.unwrap(), "via-https-connect");

            while !done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }

            let http_req = captured_http.lock().unwrap().clone();
            assert!(
                http_req.starts_with("GET http://origin.test:8080/hello?x=1 HTTP/1.1\r\n"),
                "expected absolute-URI request-target, got:\n{http_req}"
            );
            assert!(
                http_req
                    .to_ascii_lowercase()
                    .contains("proxy-authorization: basic chvzzxi6chbhc3m="),
                "expected Proxy-Authorization from proxy URL, got:\n{http_req}"
            );

            let connect_req = captured_connect.lock().unwrap().clone();
            assert!(
                connect_req.starts_with("CONNECT localhost:443 HTTP/1.1\r\n"),
                "expected CONNECT request, got:\n{connect_req}"
            );
            assert!(
                connect_req
                    .to_ascii_lowercase()
                    .contains("proxy-authorization: basic c2vjcmv0onbyb3h5"),
                "expected Proxy-Authorization on CONNECT, got:\n{connect_req}"
            );

            let origin_req = captured_origin.lock().unwrap().clone();
            assert!(
                origin_req.starts_with("GET /secure HTTP/1.1\r\n"),
                "expected origin-form request inside tunnel, got:\n{origin_req}"
            );
            assert!(
                !origin_req
                    .to_ascii_lowercase()
                    .contains("proxy-authorization:"),
                "Proxy-Authorization must be stripped from origin request, got:\n{origin_req}"
            );
        });
    }

    #[test]
    fn live_shared_connect_timeout_across_tcp_connect_and_tls() {
        run_on_bex_scheduler(2, async {
            let (_server_tls, client_tls) = load_test_tls_configs();
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);
            let _slow_proxy = spawn_native(async move {
                let (s, _) = proxy_listener.accept().await.unwrap();
                let _ = read_http_headers(&s).await;
                // Consume 70ms of the 100ms connect deadline during proxy CONNECT...
                bex2_async_io::sleep(Duration::from_millis(70)).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await;
                // ...then stall TLS handshake for 200ms. If TLS reset the 100ms timer,
                // the request would take ~170ms; with a shared deadline it fails at ~100ms.
                bex2_async_io::sleep(Duration::from_millis(200)).await;
                let _ = s.shutdown(Shutdown::Both);
                done_bg.store(true, Ordering::Release);
            });

            let start = Instant::now();
            let res = execute_http_request_with_options(
                Method::GET,
                "https://localhost:443/slow-tls".to_string(),
                Vec::new(),
                None,
                None,
                Some(Duration::from_millis(100)),
                RequestTransportOptions {
                    proxy_matcher: ProxyMatcher::builder()
                        .https(format!("http://{proxy_addr}"))
                        .build(),
                    tls_config: Some(client_tls),
                },
            )
            .await;
            let elapsed = start.elapsed();

            assert!(
                matches!(
                    res,
                    Err(HttpRequestError::Timeout {
                        timeout_type: "connect_timeout",
                        ..
                    })
                ),
                "expected connect_timeout error"
            );
            assert!(
                elapsed < Duration::from_millis(160),
                "shared connect deadline exceeded: elapsed={elapsed:?} (expected ~100ms, not per-phase reset)"
            );

            while !done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(2)).await;
            }
        });
    }
}
