//! `baml.ws` on the host's `WebSocket` (`baml_native_rt::host::ws_*`).

use std::{
    fmt::Write as _,
    future::poll_fn,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use baml_native_rt::host::{self, HostOp, Message, Status, WsSocket};
use std_net_policy::{duration_ms, write_json_str};

use crate::{Handshake, MAX_MESSAGE_BYTES, WsConnectError, WsEvent};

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

/// Encodes the `ws_open` request: `{"url", "headers": [[name, value], ...],
/// "timeout_ms", "max_message_bytes"}`.
fn encode_open_request(open: &Handshake, timeout: Option<Duration>) -> Result<Vec<u8>, String> {
    // A host may log or proxy what it sends in the clear (CWE-319).
    if open.url.scheme() == "ws"
        && (open.headers.iter()).any(|(name, _)| matches!(&**name, "authorization" | "cookie"))
    {
        return Err(
            "Refusing to send credentials over plaintext ws:// WebSocket; use wss://".to_string(),
        );
    }
    let mut json = String::from(r#"{"url":"#);
    write_json_str(&mut json, &open.url.request_target());
    json.push_str(r#","headers":["#);
    for (i, (name, value)) in open.headers.iter().enumerate() {
        json.push_str(if i == 0 { "[" } else { ",[" });
        write_json_str(&mut json, name);
        json.push(',');
        write_json_str(&mut json, value);
        json.push(']');
    }
    let timeout = timeout.map_or_else(|| "null".to_string(), |t| duration_ms(t).to_string());
    let _ = write!(
        json,
        r#"],"timeout_ms":{timeout},"max_message_bytes":{MAX_MESSAGE_BYTES}}}"#
    );
    Ok(json.into_bytes())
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
) -> Result<Socket, WsConnectError> {
    let open = Handshake::new(&url, &headers).map_err(WsConnectError::Io)?;
    let request = encode_open_request(&open, timeout).map_err(WsConnectError::Io)?;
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
            Some(handle) => Ok(Socket::new(handle)),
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
        }) => Err(WsConnectError::timed_out(
            &open.url,
            timeout.unwrap_or_default(),
        )),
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

    /// Fails, changing nothing, if this host cannot send `code`.
    pub(crate) fn close(&self, code: u16, reason: &str) -> Result<(), String> {
        let mut state = self.lock();
        if state.closing || state.close.is_some() {
            return Ok(());
        }
        if !host::ws_close(self.handle, code, reason) {
            return Err(format!(
                "this host's WebSocket cannot send close code {code}; it sends 1000 and 3000 to \
                 4999"
            ));
        }
        state.closing = true;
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
            }) => match decode_event(data) {
                Ok(HostEvent::Text(text)) if host::payload_fits(text.len()) => {
                    Ok(WsEvent::Text(text))
                }
                Ok(HostEvent::Binary(bytes)) if host::payload_fits(bytes.len()) => {
                    Ok(WsEvent::Binary(bytes))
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
                unusable => {
                    // The host still has the connection open, and would keep
                    // what the peer sends.
                    host::ws_close(self.handle, 1000, "");
                    state.end(1006, String::new());
                    Err(match unusable {
                        Ok(HostEvent::TooLong(size)) => message_too_long(size),
                        Err(e) => format!("WebSocket receive failed: {e}"),
                        Ok(_) => "WebSocket receive failed: the message does not fit in the heap; \
                                  raise the `maxHeapBytes` option"
                            .to_string(),
                    })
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

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
