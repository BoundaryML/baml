//! `baml.ws` on the host's `WebSocket` (`baml_native_rt::host::ws_*`).
//!
//! Exported on wasm; compiled into native test builds (`web_tests.rs`).
//! Shares URL, userinfo, header, and close-code validation with `os.rs`.

#![allow(clippy::unused_async_trait_impl)]

use std::{
    future::poll_fn,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use baml_native_rt::host::{self, HostOp, Message, Status, WsSocket};

use crate::MAX_MESSAGE_BYTES;
#[cfg(test)]
pub(crate) use crate::{base64_encode as base64, percent_decode, sendable_close_code};
pub(crate) use crate::{check_close_args, validate_ws_headers, validate_ws_url};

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
/// First byte of a `ws_recv` completion payload: the host dropped a message
/// over `max_message_bytes` and closed the connection. Then its size (`u32` LE).
pub(crate) const EVENT_TOO_LONG: u8 = 4;

const SEND_CLOSED: &str = "WebSocket send failed: the connection is closed";
const RESET_WITHOUT_CLOSE: &str = "WebSocket receive failed: WebSocket protocol error: Connection reset without closing handshake";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsConnectError {
    Io(String),
    Timeout { message: String, duration: Duration },
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsEvent {
    Text(String),
    Binary(Vec<u8>),
    Close { code: u16, reason: String },
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// Validates the URL and headers using the shared helpers and encodes the
/// `ws_open` request: `{"url", "headers": [[name, value], ...], "timeout_ms",
/// "max_message_bytes"}`.
#[cfg(test)]
pub(crate) fn encode_open_request(
    url_str: &str,
    headers: &[(String, String)],
    timeout: Option<Duration>,
) -> Result<Vec<u8>, String> {
    encode_open_request_with_clean_url(url_str, headers, timeout).map(|(req, _)| req)
}

fn encode_open_request_with_clean_url(
    url_str: &str,
    headers: &[(String, String)],
    timeout: Option<Duration>,
) -> Result<(Vec<u8>, String), String> {
    let (parsed, _, _) = validate_ws_url(url_str)?;
    let validated = validate_ws_headers(headers, &parsed)?;

    // Reject plaintext `ws://` endpoints whenever credentials are present
    // (including Basic auth derived from URL userinfo or sensitive headers),
    // preventing cleartext credential transmission (CWE-319) on Node/Undici.
    let has_credentials = !parsed.username().is_empty()
        || parsed.password().is_some()
        || validated.headers.iter().any(|(n, _)| {
            matches!(
                n.as_str(),
                "authorization" | "proxy-authorization" | "cookie"
            )
        });
    if parsed.scheme() == "ws" && has_credentials {
        return Err(
            "Refusing to send credentials over plaintext ws:// WebSocket; use wss://".to_string(),
        );
    }

    let clean_url = crate::redact_ws_url(&parsed);

    let header_pairs: Vec<[&str; 2]> = validated
        .headers
        .iter()
        .filter_map(|(n, v)| Some([n.as_str(), v.to_str().ok()?]))
        .collect();

    let request = serde_json::json!({
        "url": clean_url,
        "headers": header_pairs,
        "timeout_ms": timeout.map(duration_ms),
        "max_message_bytes": MAX_MESSAGE_BYTES,
    });
    Ok((serde_json::to_vec(&request).unwrap_or_default(), clean_url))
}

fn socket_handle(data: &[u8]) -> Option<WsSocket> {
    let bytes: [u8; 4] = data.try_into().ok()?;
    Some(u32::from_le_bytes(bytes)).filter(|&h| h != 0)
}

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
    }
}

pub(crate) async fn connect(
    url: String,
    headers: Vec<(String, String)>,
    timeout: Option<Duration>,
) -> Result<ws::WebSocket, WsConnectError> {
    let (request, clean_url) =
        encode_open_request_with_clean_url(&url, &headers, timeout).map_err(WsConnectError::Io)?;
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
            message: format!("Connecting WebSocket to '{clean_url}' timed out"),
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

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostEvent {
    Text(String),
    Binary(Vec<u8>),
    Close {
        code: u16,
        reason: String,
        was_clean: bool,
    },
    TooLong(usize),
}

pub(crate) fn decode_event(mut data: Vec<u8>) -> Result<HostEvent, String> {
    match data.first().copied() {
        Some(EVENT_TEXT | EVENT_BINARY) if data.len() - 1 > MAX_MESSAGE_BYTES => {
            Ok(HostEvent::TooLong(data.len() - 1))
        }
        Some(EVENT_TOO_LONG) if data.len() == 5 => {
            Ok(HostEvent::TooLong(
                u32::from_le_bytes([data[1], data[2], data[3], data[4]]) as usize,
            ))
        }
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

/// The error the native client raises for a message over the limit.
fn message_too_long(size: usize) -> String {
    format!(
        "WebSocket receive failed: Space limit exceeded: Message too long: \
         {size} > {MAX_MESSAGE_BYTES}"
    )
}

struct SocketState {
    recv: Option<HostOp>,
    close: Option<(u16, String)>,
    closing: bool,
}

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
        drop(recv);
        host::ws_release(self.handle);
    }
}

impl SocketState {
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
            }) => {
                match decode_event(data) {
                    Ok(HostEvent::Text(text)) if host::payload_fits(text.len()) => {
                        Ok(WsEvent::Text(text))
                    }
                    Ok(HostEvent::Binary(bytes)) if host::payload_fits(bytes.len()) => {
                        Ok(WsEvent::Binary(bytes))
                    }
                    Ok(HostEvent::Text(_) | HostEvent::Binary(_)) => {
                        state.end(1006, String::new());
                        Err("WebSocket receive failed: the message does not fit in the heap; raise \
                         the `maxHeapBytes` option"
                        .to_string())
                    }
                    Ok(HostEvent::TooLong(size)) => {
                        state.end(1006, String::new());
                        Err(message_too_long(size))
                    }
                    Ok(HostEvent::Close {
                        code,
                        reason,
                        was_clean,
                    }) => {
                        state.end(code, reason.clone());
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
                }
            }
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
            AsyncGcThrow, AsyncPanic, OwnedPanic, OwnedThrow,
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

        /// `baml.http.Server` does not run in the browser, so nothing here
        /// makes the connections this takes.
        async fn _accept_upgraded<'s>(
            cx: &mut AsyncCx<'s>,
            _conn: AsyncRoot<'s, crate::bindings::http::_Upgraded::Instance>,
        ) -> Result<AsyncRoot<'s, crate::bindings::ws::WebSocket::Instance>, AsyncPanic<'s>>
        {
            Err(AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
                gc.alloc_async(HostUnavailable::Owned {
                    resource: "websocket".to_string(),
                    message: "baml.http.Server is not available in the WebAssembly runtime"
                        .to_string(),
                })
            })))
        }
    }

    impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
        async fn send<'s>(
            &self,
            cx: &mut AsyncCx<'s>,
            data: AsyncRoot<'s, Any>,
        ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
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
