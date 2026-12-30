//! `baml.http` on the host's `fetch` (`baml_native_rt::host::http_start` +
//! pull-based `http_pull`).
//!
//! Exported on wasm; compiled into native test builds (`fetch_tests.rs` and
//! `fetch_adversarial_tests.rs`). Shares URL/header/method validation and the
//! WHATWG `SseParser` with `native.rs`.

#![allow(clippy::used_underscore_items)]

use std::{
    fmt::Write as _,
    future::poll_fn,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
    time::Duration,
};

#[cfg(all(test, not(target_family = "wasm")))]
use ::http::Method;
use baml_native_rt::host::{self, HostOp, Message, Status};
#[cfg(any(target_family = "wasm", test))]
#[allow(unused_imports)]
use baml_native_rt::{Any, AsyncCx, AsyncGc, AsyncRoot, Bigint, Bytes, Func, Map, Str};

use crate::collect_response_headers;
#[cfg(test)]
pub(crate) use crate::sse::SseParser;
pub(crate) use crate::sse::{SseEvent, StreamDecoder, encode_sse_batch, write_json_str};
#[cfg(any(target_family = "wasm", test))]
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
    duration_to_owned, optional_timeout_from_le_bytes,
};

/// RFC 9110 HTTP token byte (`tchar`).
const fn is_http_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Validates an HTTP method token without pulling the `::http` crate into wasm32.
fn parse_fetch_method(method: &str) -> Result<&str, String> {
    if method.is_empty() {
        return Err(crate::messages::NO_METHOD.to_string());
    }
    if !method.bytes().all(is_http_tchar) {
        return Err(format!(
            "Invalid HTTP method '{method}': invalid HTTP method"
        ));
    }
    Ok(method)
}

/// Validates HTTP header names and values per RFC 9110 without pulling `::http`.
fn validate_fetch_headers(headers: &[(String, String)]) -> Result<(), String> {
    for (k, v) in headers {
        if k.is_empty() || !k.bytes().all(is_http_tchar) {
            return Err(format!(
                "Invalid HTTP header name '{k}': invalid HTTP header name"
            ));
        }
        if !v
            .bytes()
            .all(|b| b == b'\t' || (0x20..=0x7E).contains(&b) || b >= 0x80)
        {
            return Err(format!(
                "Invalid HTTP header value for '{k}': failed to parse header value"
            ));
        }
    }
    Ok(())
}

/// Lightweight zero-dependency HTTP URL validator for the host `fetch()` backend.
///
/// Validates scheme (`http` / `https`), authority (`//host[:port]`), and rejects
/// whitespace / ASCII control characters without pulling the `url` / `idna` /
/// ICU Unicode tables (~230 KiB) into `libstd_http.a`; the host engine's
/// built-in WHATWG `fetch()` parser performs full URL normalization.
fn validate_fetch_url(url_str: &str) -> Result<String, String> {
    let trimmed = url_str.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err(format!(
            "Failed to build HTTP request for '{url_str}': invalid URL"
        ));
    }
    let Some(colon) = trimmed.find(':') else {
        return Err(format!(
            "Failed to build HTTP request for '{url_str}': relative URL without a base"
        ));
    };
    let scheme_raw = &trimmed[..colon];
    if scheme_raw.is_empty()
        || !scheme_raw
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
        || !scheme_raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return Err(format!(
            "Failed to build HTTP request for '{url_str}': invalid URL scheme"
        ));
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "HTTP request to '{trimmed}' failed: unsupported URL scheme '{scheme}'"
        ));
    }
    let rest = &trimmed[colon + 1..];
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return Err(format!(
            "Failed to build HTTP request for '{url_str}': missing '//' authority prefix"
        ));
    };
    let auth_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..auth_end];
    // Strip optional userinfo (`user:pass@`).
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if hostport.is_empty() {
        return Err(format!(
            "Failed to build HTTP request for '{url_str}': empty host"
        ));
    }
    if let Some(bracket_rest) = hostport.strip_prefix('[') {
        let Some(close) = bracket_rest.find(']') else {
            return Err(format!(
                "Failed to build HTTP request for '{url_str}': invalid IPv6 address"
            ));
        };
        if close == 0 {
            return Err(format!(
                "Failed to build HTTP request for '{url_str}': empty IPv6 host"
            ));
        }
        let after_bracket = &bracket_rest[close + 1..];
        if !after_bracket.is_empty() {
            let Some(port) = after_bracket.strip_prefix(':') else {
                return Err(format!(
                    "Failed to build HTTP request for '{url_str}': invalid host/port"
                ));
            };
            if !port.is_empty() && port.parse::<u16>().is_err() {
                return Err(format!(
                    "Failed to build HTTP request for '{url_str}': invalid port number"
                ));
            }
        }
    } else if let Some((host, port)) = hostport.rsplit_once(':') {
        if host.is_empty() {
            return Err(format!(
                "Failed to build HTTP request for '{url_str}': empty host"
            ));
        }
        if !port.is_empty() && port.parse::<u16>().is_err() {
            return Err(format!(
                "Failed to build HTTP request for '{url_str}': invalid port number"
            ));
        }
    }
    Ok(trimmed.to_owned())
}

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
    /// Never constructed: `Server.serve` raises `HostUnavailable`.
    pub struct _Upgraded;
}

pub(crate) enum BodyState {
    Live {
        op: HostOp,
        total_timeout: Option<Duration>,
    },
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

#[cfg(any(target_family = "wasm", test))]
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
    let mut json = String::with_capacity(64 + url.len() + headers.len() * 32);
    json.push_str(r#"{"method":"#);
    write_json_str(&mut json, method);
    json.push_str(r#","url":"#);
    write_json_str(&mut json, url);
    json.push_str(r#","headers":["#);
    for (i, (k, v)) in headers.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push('[');
        write_json_str(&mut json, k);
        json.push(',');
        write_json_str(&mut json, v);
        json.push(']');
    }
    json.push_str(r#"],"timeout_ms":"#);
    match total_timeout {
        Some(d) => {
            let _ = write!(json, "{}", duration_ms(d));
        }
        None => json.push_str("null"),
    }
    json.push_str(r#","connect_timeout_ms":"#);
    match connect_timeout {
        Some(d) => {
            let _ = write!(json, "{}", duration_ms(d));
        }
        None => json.push_str("null"),
    }
    json.push('}');
    let jb = json.as_bytes();
    let mut out = Vec::with_capacity(4 + jb.len() + body.len());
    out.extend_from_slice(&u32::try_from(jb.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(jb);
    out.extend_from_slice(body);
    out
}

/// A decoded response head: `{"status": 200, "url": "...", "headers": [[name, value], ...]}`.
pub(crate) struct ResponseHead {
    pub(crate) status: i64,
    pub(crate) url: Option<String>,
    pub(crate) headers: Vec<(String, String)>,
}

struct HeadParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl HeadParser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_str(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Err("expected string".into());
        }
        self.pos += 1;
        let mut out = String::new();
        let mut start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| "invalid UTF-8")?,
                );
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| "invalid UTF-8")?,
                );
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err("EOF in string escape".into());
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate".into());
                            }
                            let cp = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            out.push(char::from_u32(cp).ok_or("invalid surrogate")?);
                        } else {
                            out.push(char::from_u32(u32::from(code)).ok_or("invalid unicode")?);
                        }
                    }
                    _ => return Err("invalid string escape".into()),
                }
                start = self.pos;
            } else {
                self.pos += 1;
            }
        }
        Err("unterminated string".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let Some(s) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err("EOF in \\u escape".into());
        };
        let mut v = 0u16;
        for &b in s {
            let d = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a' + 10),
                b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => return Err("invalid hex digit".into()),
            };
            v = (v << 4) | d;
        }
        self.pos += 4;
        Ok(v)
    }

    fn skip_value(&mut self, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err("nesting depth exceeded".into());
        }
        self.skip_ws();
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_str()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    let _ = self.parse_str()?;
                    self.skip_ws();
                    if self.peek() != Some(b':') {
                        return Err("expected `:`".into());
                    }
                    self.pos += 1;
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected `,` or `}`".into()),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected `,` or `]`".into()),
                    }
                }
            }
            Some(_) => {
                while let Some(b) = self.peek() {
                    if matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                        break;
                    }
                    self.pos += 1;
                }
                Ok(())
            }
            None => Err("unexpected EOF".into()),
        }
    }

    fn parse_i64(&mut self) -> Result<i64, String> {
        self.skip_ws();
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "invalid UTF-8")?;
        s.parse::<i64>().map_err(|_| "invalid integer".into())
    }
}

pub(crate) fn decode_response_head(bytes: &[u8]) -> Result<ResponseHead, String> {
    let mut p = HeadParser { bytes, pos: 0 };
    p.skip_ws();
    if p.peek() != Some(b'{') {
        return Err("invalid response head: expected JSON object".into());
    }
    p.pos += 1;
    let mut status: Option<i64> = None;
    let mut url: Option<String> = None;
    let mut headers = Vec::new();
    p.skip_ws();
    if p.peek() != Some(b'}') {
        loop {
            let key = p
                .parse_str()
                .map_err(|e| format!("invalid response head: {e}"))?;
            p.skip_ws();
            if p.peek() != Some(b':') {
                return Err("invalid response head: expected `:`".into());
            }
            p.pos += 1;
            p.skip_ws();
            match key.as_str() {
                "status" => {
                    if let Ok(n) = p.parse_i64() {
                        status = Some(n);
                    } else {
                        p.skip_value(0)
                            .map_err(|e| format!("invalid response head: {e}"))?;
                    }
                }
                "url" => {
                    if p.peek() == Some(b'"') {
                        let s = p
                            .parse_str()
                            .map_err(|e| format!("invalid response head: {e}"))?;
                        if !s.is_empty() {
                            url = Some(s);
                        }
                    } else {
                        p.skip_value(0)
                            .map_err(|e| format!("invalid response head: {e}"))?;
                    }
                }
                "headers" => {
                    if p.peek() != Some(b'[') {
                        return Err("invalid response head: `headers` is not an array".into());
                    }
                    p.pos += 1;
                    p.skip_ws();
                    if p.peek() != Some(b']') {
                        loop {
                            p.skip_ws();
                            if p.peek() != Some(b'[') {
                                return Err(
                                    "invalid response head: a header is not a [name, value] pair"
                                        .into(),
                                );
                            }
                            p.pos += 1;
                            let k = p.parse_str().map_err(|_| {
                                "invalid response head: a header is not a [name, value] pair"
                                    .to_string()
                            })?;
                            p.skip_ws();
                            if p.peek() != Some(b',') {
                                return Err(
                                    "invalid response head: a header is not a [name, value] pair"
                                        .into(),
                                );
                            }
                            p.pos += 1;
                            let v = p.parse_str().map_err(|_| {
                                "invalid response head: a header is not a [name, value] pair"
                                    .to_string()
                            })?;
                            p.skip_ws();
                            if p.peek() != Some(b']') {
                                return Err(
                                    "invalid response head: a header is not a [name, value] pair"
                                        .into(),
                                );
                            }
                            p.pos += 1;
                            headers.push((k, v));
                            p.skip_ws();
                            match p.peek() {
                                Some(b',') => p.pos += 1,
                                Some(b']') => {
                                    p.pos += 1;
                                    break;
                                }
                                _ => {
                                    return Err(
                                        "invalid response head: malformed `headers` array".into()
                                    );
                                }
                            }
                        }
                    } else {
                        p.pos += 1;
                    }
                }
                _ => p
                    .skip_value(0)
                    .map_err(|e| format!("invalid response head: {e}"))?,
            }
            p.skip_ws();
            match p.peek() {
                Some(b',') => p.pos += 1,
                Some(b'}') => {
                    p.pos += 1;
                    break;
                }
                _ => return Err("invalid response head: expected `,` or `}`".into()),
            }
        }
    } else {
        p.pos += 1;
    }
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err("invalid response head: trailing characters".into());
    }
    let status = status
        .filter(|s| (100..=999).contains(s))
        .ok_or("invalid response head: missing or invalid `status`")?;
    Ok(ResponseHead {
        status,
        url,
        headers,
    })
}

/// Sends a request through the host and waits for the response head. The
/// body stays on the host until pulled via `http_pull`.
/// Sends an HTTP request through the JS host `fetch` bridge.
///
/// # Wasm `connect_timeout` semantics
/// Web `fetch()` cannot separately measure TCP/TLS handshake time versus
/// response-header latency. `connect_timeout` is forwarded in the wire header
/// for custom hosts that can enforce it, while standard JS hosts (`loader.mjs`
/// / Cloudflare Workers / browsers) enforce only `total_timeout` rather than
/// repurposing `connect_timeout` as a response-header deadline.
pub(crate) async fn execute_http_request(
    method: impl AsRef<str>,
    url_str: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    total_timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let parsed = validate_fetch_url(&url_str).map_err(HttpRequestError::Io)?;
    validate_fetch_headers(&headers).map_err(HttpRequestError::Io)?;

    let request = encode_request(
        method.as_ref(),
        &parsed,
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
                url: head.url.unwrap_or(parsed),
                body: BodyState::Live { op, total_timeout },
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

fn body_message_error(msg: &Message, total_timeout: Option<Duration>) -> Option<HttpRequestError> {
    match msg.status {
        Status::Error => Some(HttpRequestError::Io(format!(
            "Failed to read HTTP response body: {}",
            msg.text()
        ))),
        Status::Timeout => Some(HttpRequestError::Timeout {
            message: "HTTP response body read timed out".to_string(),
            duration: total_timeout,
            timeout_type: "timeout",
        }),
        Status::Data | Status::End => None,
    }
}

/// Reads the whole body, issuing pull credits so the host streams bounded chunks.
/// Returns the bytes and whether they were buffered (`Response.new`) rather than received.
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
            crate::messages::BODY_CONSUMED.to_string(),
        )),
        BodyState::Live {
            mut op,
            total_timeout,
        } => {
            let mut body = Vec::new();
            loop {
                host::http_pull(op.id(), 1);
                let Some(msg) = op.next_message().await else {
                    break;
                };
                if let Some(err) = body_message_error(&msg, total_timeout) {
                    return Err(err);
                }
                // Checked as it grows, so an endless body is not read to its end.
                crate::check_fits(body.len() + msg.data.len()).map_err(HttpRequestError::Io)?;
                body.extend_from_slice(&msg.data);
                if msg.status == Status::End {
                    break;
                }
            }
            Ok((body, false))
        }
    }
}

/// Reads at most `max_bytes` from a response body for error diagnostics, then
/// drops the host stream immediately so oversized error payloads are never
/// buffered in linear memory.
pub(crate) async fn consume_response_preview(
    body_state: BodyState,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    match body_state {
        BodyState::Buffered(mut bytes) => {
            let truncated = bytes.len() > max_bytes;
            bytes.truncate(max_bytes);
            Ok((bytes, truncated))
        }
        BodyState::Consumed => Err(HttpRequestError::Io(
            crate::messages::BODY_CONSUMED.to_string(),
        )),
        BodyState::Live {
            mut op,
            total_timeout,
        } => {
            let mut body = Vec::new();
            let mut truncated = false;
            loop {
                host::http_pull(op.id(), 1);
                let Some(msg) = op.next_message().await else {
                    break;
                };
                if let Some(err) = body_message_error(&msg, total_timeout) {
                    return Err(err);
                }
                let remaining = max_bytes.saturating_sub(body.len());
                if msg.data.len() > remaining {
                    body.extend_from_slice(&msg.data[..remaining]);
                    truncated = true;
                    break;
                }
                body.extend_from_slice(&msg.data);
                if msg.status == Status::End {
                    break;
                }
                if body.len() == max_bytes {
                    // One more pull only if we haven't seen End yet, or stop immediately
                    // to avoid pulling an extra chunk past the diagnostic budget.
                    truncated = true;
                    break;
                }
            }
            drop(op);
            Ok((body, truncated))
        }
    }
}

// ── Server-sent events ──────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SsePhase {
    /// Live host stream still open (not yet at EOF).
    Live { pulled: bool, has_more: bool },
    /// Host reached EOF (or buffered body), still draining paused batches.
    DrainingEof,
    /// All events parsed; `next()` returns `pending`, then `error`, then `None`.
    Done,
    /// Explicitly closed by caller; `next()` immediately returns `None`.
    Closed,
}

/// State behind `_SseState`.
pub(crate) struct SseInner {
    op: Option<HostOp>,
    total_timeout: Option<Duration>,
    phase: SsePhase,
    parser: StreamDecoder,
    pending: Vec<SseEvent>,
    error: Option<HttpRequestError>,
}

impl SseInner {
    pub(crate) fn new(body: BodyState, content_type: Option<&str>) -> Self {
        match body {
            BodyState::Live { op, total_timeout } => Self {
                op: Some(op),
                total_timeout,
                phase: SsePhase::Live {
                    pulled: false,
                    has_more: false,
                },
                parser: StreamDecoder::for_content_type(content_type),
                pending: Vec::new(),
                error: None,
            },
            BodyState::Buffered(bytes) => {
                let mut parser = StreamDecoder::for_content_type(content_type);
                let res = parser.feed_chunk(&bytes, true);
                let has_more = res.has_more && res.error.is_none();
                if !has_more {
                    parser.reset();
                }
                Self {
                    op: None,
                    total_timeout: None,
                    phase: if has_more {
                        SsePhase::DrainingEof
                    } else {
                        SsePhase::Done
                    },
                    parser,
                    pending: res.events,
                    error: res.error.map(HttpRequestError::Io),
                }
            }
            BodyState::Consumed => Self {
                op: None,
                total_timeout: None,
                phase: SsePhase::Done,
                parser: StreamDecoder::for_content_type(None),
                pending: Vec::new(),
                error: None,
            },
        }
    }

    fn apply_parse_result(&mut self, res: crate::sse::SseFeedResult, eof: bool) {
        self.pending.extend(res.events);
        if let Some(err_msg) = res.error {
            // Drop the host stream op and release parser allocations on overflow
            // while keeping any valid preceding events in `self.pending`.
            self.parser.reset();
            self.error = Some(HttpRequestError::Io(err_msg));
            self.phase = SsePhase::Done;
            self.op = None;
            return;
        }
        if eof {
            self.op = None;
            if res.has_more {
                self.phase = SsePhase::DrainingEof;
            } else {
                self.parser.reset();
                self.phase = SsePhase::Done;
            }
        } else {
            self.phase = SsePhase::Live {
                pulled: false,
                has_more: res.has_more,
            };
        }
    }

    fn absorb(&mut self, msg: Option<Message>) {
        match msg {
            Some(msg) => {
                if let Some(err) = body_message_error(&msg, self.total_timeout) {
                    // Do NOT call `self.parser.finish()` on error: a truncated
                    // partial line must not be dispatched as a spurious event,
                    // and release parser allocations immediately.
                    self.parser.reset();
                    self.error = Some(err);
                    self.phase = SsePhase::Done;
                    self.op = None;
                    return;
                }
                let is_end = msg.status == Status::End;
                let res = self.parser.feed_chunk(&msg.data, is_end);
                self.apply_parse_result(res, is_end);
            }
            None => {
                let res = self.parser.finish();
                self.apply_parse_result(res, true);
            }
        }
    }

    fn pump_parser(&mut self) {
        let eof = self.phase == SsePhase::DrainingEof;
        let res = self.parser.drain_batch(eof);
        self.apply_parse_result(res, eof);
    }

    /// Ends the stream and tells the host to abort the request.
    /// Dropping `self.op` wakes any parked concurrent `next()` waiters via `HostOp::drop`.
    pub(crate) fn close(&mut self) {
        self.phase = SsePhase::Closed;
        self.parser.reset();
        self.pending.clear();
        self.error = None;
        self.op = None;
    }
}

/// Waits for the next batch of events. `Ok(None)` once the stream is done
/// or closed; events received before an error are returned before it.
pub(crate) async fn next_sse_batch(
    inner: &Arc<Mutex<SseInner>>,
) -> Result<Option<String>, HttpRequestError> {
    poll_fn(|cx| {
        let mut state = inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.phase == SsePhase::Closed {
                return Poll::Ready(Ok(None));
            }
            if !state.pending.is_empty() {
                let batch = encode_sse_batch(&std::mem::take(&mut state.pending));
                return Poll::Ready(
                    crate::check_fits(batch.len())
                        .map_err(HttpRequestError::Io)
                        .map(|()| Some(batch)),
                );
            }
            if matches!(
                state.phase,
                SsePhase::Live { has_more: true, .. } | SsePhase::DrainingEof
            ) {
                state.pump_parser();
                continue;
            }
            if let Some(err) = state.error.take() {
                return Poll::Ready(Err(err));
            }
            let SsePhase::Live { pulled, .. } = state.phase else {
                return Poll::Ready(Ok(None));
            };
            let Some(op_id) = state.op.as_ref().map(HostOp::id) else {
                state.phase = SsePhase::Done;
                continue;
            };
            if !pulled {
                state.phase = SsePhase::Live {
                    pulled: true,
                    has_more: false,
                };
                host::http_pull(op_id, 1);
            }
            let Some(op) = state.op.as_mut() else {
                state.phase = SsePhase::Done;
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

#[cfg(any(target_family = "wasm", test))]
mod gc_glue {
    use std::{
        sync::{Arc, Mutex, PoisonError},
        time::Duration,
    };

    use super::{
        _ServerState, _TlsKeys, Any, AsyncCx, AsyncGc, AsyncGcThrow, AsyncPanic, AsyncRoot, Bigint,
        Bytes, BytesError, CompletedHttpResponse, FetchError, Func, HttpRequestError,
        InvalidArgument, Io, Map, Natives, NextError, OwnedThrow, Request, Response,
        ResponseBodyBindings, SendError, SendSseError, Server, ServerRequest, SseInner,
        SseStateBindings, SseStream, Str, TextError, Timeout, TlsConfig, consume_response_bytes,
        consume_response_preview, duration_to_owned, execute_http_request, host_unavailable, http,
        next_sse_batch, optional_timeout_from_le_bytes, parse_fetch_method,
    };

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
        let content_type = crate::sse::content_type_header(&resp.headers).map(str::to_owned);
        let state = http::_SseState {
            inner: Arc::new(Mutex::new(SseInner::new(
                resp.body,
                content_type.as_deref(),
            ))),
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
            let connect =
                optional_timeout_from_le_bytes(&gc.bigint_le_bytes(connect_timeout_nanos));
            (req, total, connect)
        })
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
            let res =
                execute_http_request("GET", url, Vec::new(), None, total_timeout, connect_timeout)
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
            let method = match parse_fetch_method(&req.method) {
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
            let method = match parse_fetch_method(&req.method) {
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
        method: impl AsRef<str>,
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
        let body = match consume_response_preview(resp.body, crate::messages::SSE_ERROR_BODY_LIMIT)
            .await
        {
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
                    http::_ResponseBody::from_buffered(body_bytes),
                );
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
            _run_websocket: AsyncRoot<
                's,
                Func<
                    (
                        crate::bindings::http::_Upgraded::Instance,
                        Func<(crate::bindings::ws::WebSocket::Instance,), ()>,
                    ),
                    (),
                >,
            >,
            _tls_keys: Option<AsyncRoot<'s, _TlsKeys::Instance>>,
            _allow_tls1_2: bool,
            _tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
            _allow_http1: bool,
            _allow_http2: bool,
            _max_body_size: i64,
            _max_connections: i64,
            _header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
        ) -> Result<std::convert::Infallible, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>>
        {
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
                let text = String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                // Each invalid byte became three.
                crate::check_fits(text.len())
                    .map_err(|message| TextError::Io(Io::Owned { message }))?;
                Ok(text)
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
}

#[cfg(test)]
pub(crate) use gc_glue::open_sse;

#[cfg(all(test, not(target_family = "wasm")))]
static FAKE_HOST_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "fetch_tests.rs"]
mod tests;

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "fetch_adversarial_tests.rs"]
mod adversarial_tests;
