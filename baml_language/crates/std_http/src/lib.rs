#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
mod glue;

use std::{
    str::FromStr as _,
    sync::{Arc, OnceLock},
    time::Duration,
};

use baml_native_rt::{
    __glue, Any, AsyncScope, BigInt, Bigint, Bytes, Func, Map, RawVal, Root, Str,
};

use crate::bindings::{
    GcThrow, OwnedThrow, Panic,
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

static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn http_client() -> &'static reqwest::Client {
    HTTP_CLIENT.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let _enter = bex2_io_core::runtime_handle().enter();
        reqwest::Client::builder()
            .build()
            .expect("std_http: failed to initialize reqwest::Client")
    })
}

pub struct Natives;

pub(crate) enum ResponseBodyState {
    Live(reqwest::Response),
    Buffered(Vec<u8>),
    Consumed,
}

pub mod http {
    use std::sync::Arc;

    use crate::ResponseBodyState;

    pub struct _ResponseBody {
        pub(crate) state: Arc<tokio::sync::Mutex<ResponseBodyState>>,
        pub(crate) deadline: Option<tokio::time::Instant>,
    }

    impl _ResponseBody {
        pub(crate) fn from_live(
            resp: reqwest::Response,
            deadline: Option<tokio::time::Instant>,
        ) -> Self {
            Self {
                state: Arc::new(tokio::sync::Mutex::new(ResponseBodyState::Live(resp))),
                deadline,
            }
        }

        pub(crate) fn from_buffered(bytes: Vec<u8>) -> Self {
            Self {
                state: Arc::new(tokio::sync::Mutex::new(ResponseBodyState::Buffered(bytes))),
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

fn collect_response_headers(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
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

async fn execute_http_request(
    method: reqwest::Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let client = http_client();
    let mut builder = client.request(method, &url);
    for (k, v) in headers {
        builder = builder.header(&k, &v);
    }
    if let Some(b) = body
        && !b.is_empty()
    {
        builder = builder.body(b);
    }
    let request = builder.build().map_err(|e| {
        HttpRequestError::Io(format!("Failed to build HTTP request for '{url}': {e}"))
    })?;

    let deadline = timeout.map(|d| tokio::time::Instant::now() + d);
    let effective_open_timeout = match (timeout, connect_timeout) {
        (Some(t), Some(c)) => Some((t.min(c), if c < t { "connect_timeout" } else { "timeout" })),
        (Some(t), None) => Some((t, "timeout")),
        (None, Some(c)) => Some((c, "connect_timeout")),
        (None, None) => None,
    };

    let response = if let Some((limit, kind)) = effective_open_timeout {
        match tokio::time::timeout(limit, client.execute(request)).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => {
                if e.is_timeout() {
                    return Err(HttpRequestError::Timeout {
                        message: format!("HTTP request to '{url}' timed out: {e}"),
                        duration: Some(limit),
                        timeout_type: kind,
                    });
                }
                return Err(HttpRequestError::Io(format!(
                    "HTTP request to '{url}' failed: {e}"
                )));
            }
            Err(_) => {
                return Err(HttpRequestError::Timeout {
                    message: format!("HTTP request to '{url}' timed out"),
                    duration: Some(limit),
                    timeout_type: kind,
                });
            }
        }
    } else {
        client
            .execute(request)
            .await
            .map_err(|e| HttpRequestError::Io(format!("HTTP request to '{url}' failed: {e}")))?
    };

    let status_code = i64::from(response.status().as_u16());
    let final_url = response.url().to_string();
    let resp_headers = collect_response_headers(response.headers());
    let body_handle = crate::http::_ResponseBody::from_live(response, deadline);

    Ok(CompletedHttpResponse {
        status_code,
        headers: resp_headers,
        url: final_url,
        body: body_handle,
    })
}

fn alloc_http_response<'s>(
    cx: &mut AsyncScope<'s>,
    resp: CompletedHttpResponse,
) -> Root<'s, Response::Instance> {
    let mut k_roots = Vec::with_capacity(resp.headers.len());
    let mut v_roots = Vec::with_capacity(resp.headers.len());
    for (k, v) in &resp.headers {
        k_roots.push(cx.alloc_str(k));
        v_roots.push(cx.alloc_str(v));
    }
    let raw_keys: Vec<RawVal> = k_roots.iter().map(|r| cx.raw_value(r)).collect();
    let raw_vals: Vec<RawVal> = v_roots.iter().map(|r| cx.raw_value(r)).collect();
    let r_headers: Root<'s, Map<Str, Str>> = cx.alloc_map(&raw_keys, &raw_vals);
    let r_url = cx.alloc_str(&resp.url);
    let r_body = ResponseBodyBindings::instance(cx, resp.body);
    Response::alloc(cx, resp.status_code, r_headers, r_url, r_body)
}

async fn consume_response_bytes(
    state_arc: Arc<tokio::sync::Mutex<ResponseBodyState>>,
    deadline: Option<tokio::time::Instant>,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let mut guard = state_arc.lock().await;
    let state = std::mem::replace(&mut *guard, ResponseBodyState::Consumed);
    match state {
        ResponseBodyState::Buffered(bytes) => Ok((bytes, true)),
        ResponseBodyState::Consumed => Err(HttpRequestError::Io(
            "HTTP response body has already been consumed".to_string(),
        )),
        ResponseBodyState::Live(resp) => {
            let raw_bytes = if let Some(deadline) = deadline {
                match tokio::time::timeout_at(deadline, resp.bytes()).await {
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
                resp.bytes().await.map_err(|e| {
                    HttpRequestError::Io(format!("Failed to read HTTP response body: {e}"))
                })?
            };
            Ok((raw_bytes.to_vec(), false))
        }
    }
}

impl crate::bindings::http::Rust for Natives {
    async fn _fetch<'s>(
        cx: &mut AsyncScope<'s>,
        url: Root<'s, Str>,
        timeout_nanos: Root<'s, Bigint>,
        connect_timeout_nanos: Root<'s, Bigint>,
    ) -> Result<Root<'s, Response::Instance>, FetchError<'s>> {
        let url = cx.str_as_str(&url).to_owned();
        let timeout = optional_timeout_from_le_bytes(&__glue::read_bigint_le_bytes(
            cx.raw_value(&timeout_nanos),
        ));
        let connect_timeout = optional_timeout_from_le_bytes(&__glue::read_bigint_le_bytes(
            cx.raw_value(&connect_timeout_nanos),
        ));

        let res = bex2_io_core::spawn(execute_http_request(
            reqwest::Method::GET,
            url,
            Vec::new(),
            None,
            timeout,
            connect_timeout,
        ))
        .await;

        match res {
            Ok(resp) => Ok(alloc_http_response(cx, resp)),
            Err(HttpRequestError::Io(message)) => {
                Err(FetchError::Io(cx.root_owned(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(FetchError::Timeout(cx.root_owned(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }))),
        }
    }

    async fn _send<'s>(
        cx: &mut AsyncScope<'s>,
        request: Root<'s, Request::Instance>,
        timeout_nanos: Root<'s, Bigint>,
        connect_timeout_nanos: Root<'s, Bigint>,
    ) -> Result<Root<'s, Response::Instance>, SendError<'s>> {
        let req: Request::Owned = cx.from_raw_owned(cx.raw_value(&request));
        if req.method.is_empty() {
            return Err(SendError::InvalidArgument(cx.root_owned(
                InvalidArgument::Owned {
                    message: "baml.http.send: Request.method cannot be empty".to_string(),
                },
            )));
        }
        let Ok(method) = reqwest::Method::from_str(&req.method) else {
            return Err(SendError::InvalidArgument(cx.root_owned(
                InvalidArgument::Owned {
                    message: format!("baml.http.send: invalid HTTP method `{}`", req.method),
                },
            )));
        };
        let timeout = optional_timeout_from_le_bytes(&__glue::read_bigint_le_bytes(
            cx.raw_value(&timeout_nanos),
        ));
        let connect_timeout = optional_timeout_from_le_bytes(&__glue::read_bigint_le_bytes(
            cx.raw_value(&connect_timeout_nanos),
        ));

        let res = bex2_io_core::spawn(execute_http_request(
            method,
            req.url,
            req.headers,
            Some(req.body),
            timeout,
            connect_timeout,
        ))
        .await;

        match res {
            Ok(resp) => Ok(alloc_http_response(cx, resp)),
            Err(HttpRequestError::Io(message)) => {
                Err(SendError::Io(cx.root_owned(Io::Owned { message })))
            }
            Err(HttpRequestError::Timeout {
                message,
                duration,
                timeout_type,
            }) => Err(SendError::Timeout(cx.root_owned(Timeout::Owned {
                message,
                duration: duration.map(duration_to_owned),
                timeout_type: timeout_type.to_string(),
            }))),
        }
    }

    #[allow(unused_variables)]
    async fn _send_sse<'s>(
        cx: &mut AsyncScope<'s>,
        request: Root<'s, Request::Instance>,
        timeout_nanos: Root<'s, Bigint>,
        connect_timeout_nanos: Root<'s, Bigint>,
    ) -> Result<Root<'s, SseStream::Instance>, SendSseError<'s>> {
        todo!("implement baml.http._send_sse")
    }
}

impl crate::bindings::http::Response::Rust for Natives {
    fn new<'s>(
        cx: &mut AsyncScope<'s>,
        status_code: i64,
        headers: Root<'s, Map<Str, Str>>,
        body: Root<'s, Bytes>,
    ) -> impl std::future::Future<Output = Result<Root<'s, Response::Instance>, Panic<'s>>> + Send
    {
        let body_bytes = cx.bytes_as_slice(&body).to_vec();
        let r_url = cx.alloc_str("");
        let r_body = ResponseBodyBindings::instance(
            cx,
            crate::http::_ResponseBody::from_buffered(body_bytes),
        );
        std::future::ready(Ok(Response::alloc(cx, status_code, headers, r_url, r_body)))
    }

    #[allow(unused_variables)]
    async fn new_streaming<'s>(
        cx: &mut AsyncScope<'s>,
        status_code: i64,
        headers: Root<'s, Map<Str, Str>>,
    ) -> Result<Root<'s, Response::Instance>, Panic<'s>> {
        todo!("implement baml.http.Response.new_streaming")
    }
}

#[allow(unused_variables)]
impl crate::bindings::http::Server::Rust for Natives {
    async fn bind<'s>(
        cx: &mut AsyncScope<'s>,
        addr: Root<'s, Str>,
    ) -> Result<Root<'s, Server::Instance>, GcThrow<'s, Root<'s, Io::Instance>>> {
        todo!("implement baml.http.Server.bind")
    }

    async fn _serve<'s>(
        cx: &mut AsyncScope<'s>,
        state: Root<'s, _ServerState::Instance>,
        handler: Root<'s, Func<(ServerRequest::Instance,), Response::Instance>>,
        websocket: Root<'s, Func<(ServerRequest::Instance,), Any>>,
        tls_keys: Option<Root<'s, _TlsKeys::Instance>>,
        allow_tls1_2: bool,
        tls_handshake_timeout_nanos: Root<'s, Bigint>,
        allow_http1: bool,
        allow_http2: bool,
        max_body_size: i64,
        max_connections: i64,
        header_read_timeout_nanos: Root<'s, Bigint>,
    ) -> Result<std::convert::Infallible, GcThrow<'s, Root<'s, Io::Instance>>> {
        todo!("implement baml.http.Server._serve")
    }
}

#[allow(unused_variables)]
impl crate::bindings::http::TlsConfig::Rust for Natives {
    async fn _new<'s>(
        cx: &mut AsyncScope<'s>,
        cert_pem: Root<'s, Bytes>,
        key_pem: Root<'s, Bytes>,
        allow_tls1_2: bool,
        handshake_timeout_nanos: Root<'s, Bigint>,
    ) -> Result<Root<'s, TlsConfig::Instance>, GcThrow<'s, Root<'s, Io::Instance>>> {
        todo!("implement baml.http.TlsConfig._new")
    }
}

impl crate::bindings::http::_ResponseBody::Rust for crate::http::_ResponseBody {
    async fn text(&self) -> Result<String, TextError> {
        let state_arc = Arc::clone(&self.state);
        let deadline = self.deadline;
        bex2_io_core::spawn(async move {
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
        })
        .await
    }

    async fn bytes(&self) -> Result<Vec<u8>, BytesError> {
        let state_arc = Arc::clone(&self.state);
        let deadline = self.deadline;
        bex2_io_core::spawn(async move {
            let (bytes, _) = consume_response_bytes(state_arc, deadline)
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
        })
        .await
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

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::bindings::http::_ResponseBody::Rust as _;

    #[test]
    fn buffered_response_body_text_and_bytes() {
        bex2_io_core::runtime_handle().block_on(async {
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
        bex2_io_core::runtime_handle().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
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
                stream.shutdown().await.unwrap();
            });

            let url = format!("http://{addr}/ping");
            let resp = execute_http_request(
                reqwest::Method::GET,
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
            server.await.unwrap();
        });
    }
}
