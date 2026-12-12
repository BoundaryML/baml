//! `baml.ws` on the host's `WebSocket` (`baml_native_rt::host::ws_*`).
//!
//! Exported on wasm; compiled into native test builds, which drive it with an
//! in-process host (`web_tests.rs`). The host owns the connection and queues
//! the events that arrive before the program asks for them; this module
//! validates arguments, encodes the open request, decodes events, and maps
//! host failures to the BAML errors the operating-system backend (`os.rs`)
//! raises, with the same messages where the host allows.
//!
//! `WASM_BACKEND.md` ("WebSocket") specifies the imports and byte formats.

#![allow(clippy::unused_async_trait_impl)]

use std::{
    future::poll_fn,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use baml_native_rt::host::{self, HostOp, Message, Status, WsSocket};
use http::{
    HeaderName, HeaderValue,
    header::{AUTHORIZATION, PROXY_AUTHORIZATION},
};

/// This backend's implementation of the `baml.ws` natives.
pub struct Natives;

pub mod ws {
    /// An open (or closed) WebSocket. Dropping it releases the host socket.
    pub struct WebSocket {
        pub(crate) inner: super::Socket,
    }
}

/// First byte of a `ws_recv` completion payload: a text message (UTF-8).
pub(crate) const EVENT_TEXT: u8 = 1;
/// First byte of a `ws_recv` completion payload: a binary message.
pub(crate) const EVENT_BINARY: u8 = 2;
/// First byte of a `ws_recv` completion payload: the connection closed. Then
/// the code (`u16` LE), `was_clean` (one byte, 0 or 1), and the reason.
pub(crate) const EVENT_CLOSE: u8 = 3;

/// Message of `send` on a connection that is closing or closed, as native.
const SEND_CLOSED: &str = "WebSocket send failed: the connection is closed";

/// Message of `next` when the connection dropped without a closing
/// handshake. Native raises tungstenite's `ResetWithoutClosingHandshake`,
/// which reads the same.
const RESET_WITHOUT_CLOSE: &str = "WebSocket receive failed: WebSocket protocol error: Connection reset without closing handshake";

/// Why `connect` failed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsConnectError {
    Io(String),
    Timeout {
        message: String,
        duration: Duration,
    },
    /// The host has no WebSocket client.
    Unavailable,
}

/// What `next` returns.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsEvent {
    Text(String),
    Binary(Vec<u8>),
    Close { code: u16, reason: String },
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// `Basic <base64>` from percent-decoded URL userinfo, as the native client
/// sends it, or `None` without userinfo.
fn basic_auth_from_url(parsed: &url::Url) -> Option<String> {
    let (raw_user, raw_pass) = (parsed.username(), parsed.password());
    if raw_user.is_empty() && raw_pass.is_none() {
        return None;
    }
    let mut creds = percent_decode(raw_user);
    creds.push(b':');
    creds.extend(raw_pass.map(percent_decode).unwrap_or_default());
    // Native decodes lossily to UTF-8 before encoding.
    let creds = String::from_utf8_lossy(&creds).into_owned();
    Some(format!("Basic {}", base64(creds.as_bytes())))
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(&h), Some(&l)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            // Two hex digits fit in a byte.
            out.push(u8::try_from(h * 16 + l).unwrap_or(0));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> shift) & 0x3F) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Validates the URL and headers as the native client does and encodes the
/// `ws_open` request: `{"url", "headers": [[name, value], ...], "timeout_ms"}`.
/// The URL loses its userinfo (sent as `Authorization: Basic` unless the
/// caller set `Authorization`) and fragment; `Proxy-Authorization` is
/// dropped, since there is no proxy to send it to.
pub(crate) fn encode_open_request(
    url_str: &str,
    headers: &[(String, String)],
    timeout: Option<Duration>,
) -> Result<Vec<u8>, String> {
    let parsed =
        url::Url::parse(url_str).map_err(|e| format!("invalid WebSocket URL '{url_str}': {e}"))?;
    match parsed.scheme() {
        "ws" | "wss" => {}
        other => {
            return Err(format!(
                "invalid WebSocket URL '{url_str}': unsupported scheme '{other}'"
            ));
        }
    }
    if parsed.host_str().is_none() {
        return Err(format!("invalid WebSocket URL '{url_str}': missing host"));
    }

    // Native inserts each header into a header map: a later name that
    // differs only in case replaces an earlier one.
    let mut out: Vec<(HeaderName, String)> = Vec::new();
    let mut has_authorization = false;
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| format!("invalid WebSocket header name '{name}': {error}"))?;
        HeaderValue::from_str(value)
            .map_err(|error| format!("invalid WebSocket header value for '{name}': {error}"))?;
        if name == PROXY_AUTHORIZATION {
            continue;
        }
        if name == AUTHORIZATION {
            has_authorization = true;
        }
        out.retain(|(n, _)| *n != name);
        out.push((name, value.clone()));
    }
    if !has_authorization && let Some(basic) = basic_auth_from_url(&parsed) {
        out.push((AUTHORIZATION, basic));
    }

    let mut clean = parsed;
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_fragment(None);

    let request = serde_json::json!({
        "url": clean.as_str(),
        "headers": out.iter().map(|(n, v)| [n.as_str(), v.as_str()]).collect::<Vec<_>>(),
        "timeout_ms": timeout.map(duration_ms),
    });
    Ok(serde_json::to_vec(&request).unwrap_or_default())
}

fn socket_handle(data: &[u8]) -> Option<WsSocket> {
    let bytes: [u8; 4] = data.try_into().ok()?;
    Some(u32::from_le_bytes(bytes)).filter(|&h| h != 0)
}

/// A `ws_open` operation. If it is dropped after the host reported the
/// socket but before `connect` took it (the connecting task was cancelled),
/// the socket is released.
struct PendingOpen {
    op: Option<HostOp>,
}

impl Drop for PendingOpen {
    fn drop(&mut self) {
        let Some(mut op) = self.op.take() else {
            return;
        };
        if let Poll::Ready(Some(Message {
            status: Status::End,
            data,
        })) = op.poll_message(&mut Context::from_waker(Waker::noop()))
            && let Some(handle) = socket_handle(&data)
        {
            host::ws_release(handle);
        }
        // Dropping an unfinished operation calls `ws_cancel`.
    }
}

/// Opens a connection through the host.
pub(crate) async fn connect(
    url: String,
    headers: Vec<(String, String)>,
    timeout: Option<Duration>,
) -> Result<ws::WebSocket, WsConnectError> {
    let request = encode_open_request(&url, &headers, timeout).map_err(WsConnectError::Io)?;
    let Some(op) = host::ws_open(&request) else {
        return Err(WsConnectError::Unavailable);
    };
    drop(request);
    let mut pending = PendingOpen { op: Some(op) };
    let msg = poll_fn(|cx| match pending.op.as_mut() {
        Some(op) => op.poll_message(cx),
        None => Poll::Ready(None),
    })
    .await;
    // The final message was taken, so dropping the operation does nothing.
    pending.op = None;
    let failed = |reason: &str| WsConnectError::Io(format!("WebSocket connect failed: {reason}"));
    match msg {
        Some(Message {
            status: Status::End,
            data,
        }) => match socket_handle(&data) {
            Some(handle) => Ok(ws::WebSocket {
                inner: Socket::new(handle),
            }),
            None => Err(failed("the host returned an invalid socket handle")),
        },
        Some(
            msg @ Message {
                status: Status::Error,
                ..
            },
        ) => Err(failed(&msg.text())),
        Some(Message {
            status: Status::Timeout,
            ..
        }) => Err(WsConnectError::Timeout {
            message: format!("Connecting WebSocket to '{url}' timed out"),
            // The host only enforces a limit it was given.
            duration: timeout.unwrap_or_default(),
        }),
        Some(Message {
            status: Status::Data,
            ..
        })
        | None => Err(failed(
            "the host ended the connection attempt without a result",
        )),
    }
}

/// A host event decoded from a `ws_recv` completion.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostEvent {
    Text(String),
    Binary(Vec<u8>),
    Close {
        code: u16,
        reason: String,
        was_clean: bool,
    },
}

pub(crate) fn decode_event(mut data: Vec<u8>) -> Result<HostEvent, String> {
    match data.first().copied() {
        Some(EVENT_TEXT) => {
            data.remove(0);
            Ok(HostEvent::Text(match String::from_utf8(data) {
                Ok(text) => text,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }))
        }
        Some(EVENT_BINARY) => {
            data.remove(0);
            Ok(HostEvent::Binary(data))
        }
        Some(EVENT_CLOSE) if data.len() >= 4 => Ok(HostEvent::Close {
            code: u16::from_le_bytes([data[1], data[2]]),
            was_clean: data[3] != 0,
            reason: String::from_utf8_lossy(&data[4..]).into_owned(),
        }),
        Some(kind) => Err(format!("the host sent an invalid event (kind {kind})")),
        None => Err("the host sent an empty event".to_string()),
    }
}

struct SocketState {
    /// The outstanding `ws_recv`, shared by every waiting `next` call. It
    /// lives here rather than in a `next` future, so an event the host
    /// delivered is not lost when that future is dropped.
    recv: Option<HostOp>,
    /// How the connection ended (code and reason); `next` returns it from
    /// then on.
    close: Option<(u16, String)>,
    /// `close` was called, or the connection ended: sends fail.
    closing: bool,
}

/// The program's side of a host socket.
pub(crate) struct Socket {
    handle: WsSocket,
    state: Mutex<SocketState>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        let recv = self
            .state
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .recv
            .take();
        // An unfinished receive is cancelled first, then the socket released.
        drop(recv);
        host::ws_release(self.handle);
    }
}

/// Close codes an endpoint may send (RFC 6455 §7.4), as tungstenite's
/// `CloseCode::is_allowed` accepts them.
pub(crate) fn sendable_close_code(code: i64) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    matches!(code, 1000..=1003 | 1007..=1013 | 3000..=4999).then_some(code)
}

/// Validates `close` arguments; the error is the `InvalidArgument` message.
pub(crate) fn check_close_args(code: i64, reason: &str) -> Result<u16, String> {
    let Some(close_code) = sendable_close_code(code) else {
        return Err(format!("{code} is not a valid WebSocket close code"));
    };
    // RFC 6455 §5.5: close frame payload max 125 bytes (2 for status code, 123 for reason).
    if reason.len() > 123 {
        return Err(format!(
            "WebSocket close reason is {} bytes; a close frame carries at most 123",
            reason.len()
        ));
    }
    Ok(close_code)
}

impl SocketState {
    /// Records how the connection ended.
    fn end(&mut self, code: u16, reason: String) {
        self.close = Some((code, reason));
        self.closing = true;
    }
}

impl Socket {
    pub(crate) fn new(handle: WsSocket) -> Self {
        Self {
            handle,
            state: Mutex::new(SocketState {
                recv: None,
                close: None,
                closing: false,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SocketState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends one message. The host queues it (`WebSocket.send`); the error
    /// is the `Io` message.
    pub(crate) fn send(&self, binary: bool, data: &[u8]) -> Result<(), String> {
        {
            let state = self.lock();
            if state.closing || state.close.is_some() {
                return Err(SEND_CLOSED.to_string());
            }
        }
        if host::ws_send(self.handle, binary, data) {
            Ok(())
        } else {
            Err(SEND_CLOSED.to_string())
        }
    }

    /// Starts the closing handshake. A second call, or a call after the
    /// connection ended, does nothing.
    pub(crate) fn close(&self, code: i64, reason: &str) -> Result<(), String> {
        let code = check_close_args(code, reason)?;
        {
            let mut state = self.lock();
            if state.closing || state.close.is_some() {
                return Ok(());
            }
            state.closing = true;
        }
        host::ws_close(self.handle, code, reason);
        Ok(())
    }

    /// The next event. After the connection ended, the same `CloseEvent`
    /// every time; the error is the `Io` message.
    pub(crate) async fn next(&self) -> Result<WsEvent, String> {
        poll_fn(|cx| self.poll_next(cx)).await
    }

    fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Result<WsEvent, String>> {
        let mut state = self.lock();
        if let Some((code, reason)) = &state.close {
            return Poll::Ready(Ok(WsEvent::Close {
                code: *code,
                reason: reason.clone(),
            }));
        }
        let handle = self.handle;
        let op = state.recv.get_or_insert_with(|| host::ws_recv(handle));
        let msg = match op.poll_message(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(msg) => msg,
        };
        state.recv = None;
        let result = match msg {
            Some(Message {
                status: Status::End,
                data,
            }) => match decode_event(data) {
                Ok(HostEvent::Text(text)) => Ok(WsEvent::Text(text)),
                Ok(HostEvent::Binary(bytes)) => Ok(WsEvent::Binary(bytes)),
                Ok(HostEvent::Close {
                    code,
                    reason,
                    was_clean,
                }) => {
                    state.end(code, reason.clone());
                    // A connection that dropped without a closing handshake
                    // raises once, as native does, then reports 1006.
                    if !was_clean && code == 1006 {
                        Err(RESET_WITHOUT_CLOSE.to_string())
                    } else {
                        Ok(WsEvent::Close { code, reason })
                    }
                }
                Err(e) => {
                    state.end(1006, String::new());
                    Err(format!("WebSocket receive failed: {e}"))
                }
            },
            Some(
                msg @ Message {
                    status: Status::Error | Status::Timeout,
                    ..
                },
            ) => {
                state.end(1006, String::new());
                Err(format!("WebSocket receive failed: {}", msg.text()))
            }
            Some(Message {
                status: Status::Data,
                ..
            })
            | None => {
                state.end(1006, String::new());
                Err("WebSocket receive failed: the host ended the receive without an event".into())
            }
        };
        Poll::Ready(result)
    }
}

#[cfg(target_family = "wasm")]
mod natives {
    use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt, ValueKind};

    use super::{Natives, WsConnectError, WsEvent, connect};
    use crate::{
        bindings::{
            AsyncGcThrow, OwnedPanic, OwnedThrow,
            errors::{InvalidArgument, Io, Timeout},
            panics::HostUnavailable,
            ws::ConnectError,
        },
        close_event, duration_to_owned, optional_timeout_from_le_bytes,
    };

    impl crate::bindings::ws::Rust for Natives {
        async fn _connect(
            url: String,
            headers: Vec<(String, String)>,
            timeout_nanos: BigInt,
        ) -> Result<crate::ws::WebSocket, ConnectError> {
            let limit = optional_timeout_from_le_bytes(&timeout_nanos.0);
            match connect(url, headers, limit).await {
                Ok(ws) => Ok(ws),
                Err(WsConnectError::Io(message)) => Err(ConnectError::Io(Io::Owned { message })),
                Err(WsConnectError::Timeout { message, duration }) => {
                    Err(ConnectError::Timeout(Timeout::Owned {
                        message,
                        duration: Some(duration_to_owned(duration)),
                        timeout_type: "timeout".to_string(),
                    }))
                }
                Err(WsConnectError::Unavailable) => Err(ConnectError::Panic(
                    OwnedPanic::HostUnavailable(HostUnavailable::Owned {
                        resource: "websocket".to_string(),
                        message: "baml.ws.connect needs a WebSocket implementation, and this host \
                                  has none"
                            .to_string(),
                    }),
                )),
            }
        }
    }

    impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
        async fn send<'s>(
            &self,
            cx: &mut AsyncCx<'s>,
            data: AsyncRoot<'s, Any>,
        ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
            // The host copies the message, so it is sent straight from the heap.
            let res = cx.with_gc(|gc| match gc.borrow(&data).kind() {
                ValueKind::Str(s) => self.inner.send(false, s.as_bytes()),
                ValueKind::Bytes(bytes) => self.inner.send(true, &bytes),
                _ => Err("WebSocket send failed: data must be string or uint8array".to_string()),
            });
            res.map_err(|message| {
                AsyncGcThrow::Error(cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })))
            })
        }

        async fn next<'s>(
            &self,
            cx: &mut AsyncCx<'s>,
        ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
            match self.inner.next().await {
                Ok(WsEvent::Text(text)) => Ok(cx.with_gc(|gc| gc.alloc_async(text).into_any())),
                Ok(WsEvent::Binary(bytes)) => Ok(cx.with_gc(|gc| gc.alloc_async(bytes).into_any())),
                Ok(WsEvent::Close { code, reason }) => {
                    let close = close_event(code, reason);
                    Ok(cx.with_gc(|gc| gc.alloc_async(close).into_any()))
                }
                Err(message) => Err(AsyncGcThrow::Error(
                    cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                )),
            }
        }

        async fn close(
            &self,
            code: i64,
            reason: String,
        ) -> Result<(), OwnedThrow<InvalidArgument::Owned>> {
            self.inner
                .close(code, &reason)
                .map_err(|message| OwnedThrow::Error(InvalidArgument::Owned { message }))
        }
    }
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
