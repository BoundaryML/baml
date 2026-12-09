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
    AsyncTcpStream, BexHyperExecutor, BexHyperTimer, TlsStream, spawn_native, timeout,
};
use bytes::Bytes as HyperBytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::ServerName;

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

fn build_hyper_request(
    method: &Method,
    parsed: &url::Url,
    use_tls: bool,
    is_h2: bool,
    headers: &[(String, String)],
    body_bytes: HyperBytes,
) -> Result<HttpRequest<Full<HyperBytes>>, HttpRequestError> {
    let uri_str = if is_h2 {
        parsed.as_str().to_string()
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
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| HttpRequestError::Io(format!("Invalid HTTP header name '{k}': {e}")))?;
        let val = HeaderValue::from_str(v).map_err(|e| {
            HttpRequestError::Io(format!("Invalid HTTP header value for '{k}': {e}"))
        })?;
        if name == HOST {
            has_host = true;
        }
        builder = builder.header(name, val);
    }
    if !is_h2 && !has_host {
        let host_val = host_header_value(parsed, use_tls);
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
    let addr = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };

    let connect_fut = AsyncTcpStream::connect(&addr);
    let tcp = if let Some((limit, kind)) = connect_limit {
        match timeout(limit, connect_fut).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                return Err(HttpRequestError::Io(format!(
                    "HTTP request to '{parsed}' failed: {e}"
                )));
            }
            Err(_) => {
                return Err(HttpRequestError::Timeout {
                    message: format!("HTTP request to '{parsed}' timed out"),
                    duration: Some(limit),
                    timeout_type: kind,
                });
            }
        }
    } else {
        connect_fut
            .await
            .map_err(|e| HttpRequestError::Io(format!("HTTP request to '{parsed}' failed: {e}")))?
    };

    if use_tls {
        let server_name = ServerName::try_from(host.to_string()).map_err(|e| {
            HttpRequestError::Io(format!("HTTP invalid TLS server name '{host}': {e}"))
        })?;
        let tls_fut = TlsStream::connect(tcp, server_name, tls_client_config());
        let tls = if let Some((limit, kind)) = connect_limit {
            match timeout(limit, tls_fut).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    return Err(HttpRequestError::Io(format!(
                        "HTTP TLS handshake to '{parsed}' failed: {e}"
                    )));
                }
                Err(_) => {
                    return Err(HttpRequestError::Timeout {
                        message: format!("HTTP request to '{parsed}' timed out"),
                        duration: Some(limit),
                        timeout_type: kind,
                    });
                }
            }
        } else {
            tls_fut.await.map_err(|e| {
                HttpRequestError::Io(format!("HTTP TLS handshake to '{parsed}' failed: {e}"))
            })?
        };

        let is_h2 = tls.alpn_protocol() == Some(b"h2");
        let req = build_hyper_request(method, parsed, true, is_h2, headers, body_bytes)?;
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
        let req = build_hyper_request(method, parsed, false, false, headers, body_bytes)?;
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
    mut method: Method,
    url_str: String,
    mut headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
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

                // Strip sensitive headers on cross-origin redirect.
                if origin_key(&current_url) != origin_key(&next_url) {
                    headers.retain(|(k, _)| {
                        !k.eq_ignore_ascii_case(AUTHORIZATION.as_str())
                            && !k.eq_ignore_ascii_case(PROXY_AUTHORIZATION.as_str())
                            && !k.eq_ignore_ascii_case(COOKIE.as_str())
                    });
                }

                // Follow RFC 9110 redirect method/body semantics.
                if status == StatusCode::SEE_OTHER
                    || ((status == StatusCode::MOVED_PERMANENTLY || status == StatusCode::FOUND)
                        && method == Method::POST)
                {
                    method = Method::GET;
                    body_bytes = HyperBytes::new();
                    headers.retain(|(k, _)| {
                        !k.eq_ignore_ascii_case("content-length")
                            && !k.eq_ignore_ascii_case("content-type")
                    });
                }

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
}
