#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::ws::WebSocket {
        type Marker = crate::bindings::ws::WebSocket::Instance;
    }
}

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt, ValueKind};
use futures::{SinkExt as _, StreamExt as _};
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::{
    Error as WsError, Message as WsMessage,
    client::IntoClientRequest as _,
    http::{HeaderName, HeaderValue},
    protocol::{CloseFrame, frame::coding::CloseCode},
};

use crate::bindings::{
    AsyncGcThrow, OwnedThrow,
    errors::{InvalidArgument, Io, Timeout},
    time::Duration as BamlDuration,
    ws::{CloseEvent, ConnectError},
};

pub struct Natives;

type WsSink = Box<dyn futures::Sink<WsMessage, Error = WsError> + Send + Unpin>;
type WsSource = Box<dyn futures::Stream<Item = Result<WsMessage, WsError>> + Send + Unpin>;

pub(crate) struct WebSocketState {
    sink: TokioMutex<Option<WsSink>>,
    source: TokioMutex<Option<WsSource>>,
    close: OnceLock<CloseEvent::Owned>,
}

impl WebSocketState {
    async fn finish(
        &self,
        source: &mut Option<WsSource>,
        close: CloseEvent::Owned,
    ) -> &CloseEvent::Owned {
        if let Some(mut sink) = self.sink.lock().await.take() {
            let _ = sink.close().await;
        }
        *source = None;
        self.close.get_or_init(|| close)
    }
}

pub mod ws {
    use std::sync::{Arc, OnceLock};

    use tokio::sync::Mutex as TokioMutex;

    use crate::{WebSocketState, WsSink, WsSource};

    pub struct WebSocket {
        pub(crate) inner: Arc<WebSocketState>,
    }

    impl WebSocket {
        pub(crate) fn new(sink: WsSink, source: WsSource) -> Self {
            Self {
                inner: Arc::new(WebSocketState {
                    sink: TokioMutex::new(Some(sink)),
                    source: TokioMutex::new(Some(source)),
                    close: OnceLock::new(),
                }),
            }
        }
    }
}

fn ensure_rustls_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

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

fn close_event(code: u16, reason: String) -> CloseEvent::Owned {
    CloseEvent::Owned {
        code: i64::from(code),
        reason,
    }
}

enum WsConnectError {
    Io(String),
    Timeout { message: String, duration: Duration },
}

async fn connect_ws_async(
    url: String,
    headers: Vec<(String, String)>,
    timeout: Option<Duration>,
) -> Result<crate::ws::WebSocket, WsConnectError> {
    ensure_rustls_crypto_provider();

    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| WsConnectError::Io(format!("invalid WebSocket URL '{url}': {error}")))?;
    for (name, value) in &headers {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
            WsConnectError::Io(format!("invalid WebSocket header name '{name}': {error}"))
        })?;
        let value = HeaderValue::from_str(value).map_err(|error| {
            WsConnectError::Io(format!(
                "invalid WebSocket header value for '{name}': {error}"
            ))
        })?;
        request.headers_mut().insert(name, value);
    }

    let connect = tokio_tungstenite::connect_async(request);
    let connected = match timeout {
        Some(duration) => match tokio::time::timeout(duration, connect).await {
            Ok(result) => result,
            Err(_) => {
                return Err(WsConnectError::Timeout {
                    message: format!("Connecting WebSocket to '{url}' timed out"),
                    duration,
                });
            }
        },
        None => connect.await,
    };
    let (transport, _) = connected
        .map_err(|error| WsConnectError::Io(format!("WebSocket connect failed: {error}")))?;
    let (sink, source) = transport.split();
    Ok(crate::ws::WebSocket::new(Box::new(sink), Box::new(source)))
}

enum WsNextItem {
    Text(String),
    Binary(Vec<u8>),
    Close(CloseEvent::Owned),
}

async fn next_ws_frame(inner: Arc<WebSocketState>) -> Result<WsNextItem, String> {
    if let Some(close) = inner.close.get() {
        return Ok(WsNextItem::Close(close.clone()));
    }
    let mut source = inner.source.lock().await;
    loop {
        let Some(stream) = source.as_mut() else {
            let close = inner.close.get().unwrap_or_else(|| {
                unreachable!("WebSocket transport released without a close event")
            });
            return Ok(WsNextItem::Close(close.clone()));
        };
        let frame = match stream.next().await {
            Some(Ok(frame)) => frame,
            None => {
                let close = inner
                    .finish(&mut source, close_event(1006, String::new()))
                    .await;
                return Ok(WsNextItem::Close(close.clone()));
            }
            Some(Err(error)) => {
                inner
                    .finish(&mut source, close_event(1006, String::new()))
                    .await;
                return Err(format!("WebSocket receive failed: {error}"));
            }
        };
        match frame {
            WsMessage::Text(text) => return Ok(WsNextItem::Text(text.as_str().to_string())),
            WsMessage::Binary(bytes) => return Ok(WsNextItem::Binary(bytes.to_vec())),
            WsMessage::Close(frame) => {
                let close = frame.map_or_else(
                    || close_event(1005, String::new()),
                    |frame| close_event(u16::from(frame.code), frame.reason.as_str().to_string()),
                );
                let close = inner.finish(&mut source, close).await;
                return Ok(WsNextItem::Close(close.clone()));
            }
            WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
        }
    }
}

async fn send_ws_frame(inner: Arc<WebSocketState>, frame: WsMessage) -> Result<(), String> {
    let mut sink = inner.sink.lock().await;
    let sink = sink
        .as_mut()
        .ok_or_else(|| "WebSocket send failed: the connection is closed".to_string())?;
    sink.send(frame)
        .await
        .map_err(|error| format!("WebSocket send failed: {error}"))
}

impl crate::bindings::ws::Rust for Natives {
    async fn _connect(
        url: String,
        headers: Vec<(String, String)>,
        timeout_nanos: BigInt,
    ) -> Result<crate::ws::WebSocket, ConnectError> {
        let timeout = optional_timeout_from_le_bytes(&timeout_nanos.0);

        let res = bex2_io_core::spawn(connect_ws_async(url, headers, timeout)).await;
        match res {
            Ok(ws) => Ok(ws),
            Err(WsConnectError::Io(message)) => Err(ConnectError::Io(Io::Owned { message })),
            Err(WsConnectError::Timeout { message, duration }) => {
                Err(ConnectError::Timeout(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                }))
            }
        }
    }
}

impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
    async fn send<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        data: AsyncRoot<'s, Any>,
    ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        let frame = cx.with_gc(|gc| match gc.borrow(&data).kind() {
            ValueKind::Str(s) => Ok(WsMessage::text(s.to_owned())),
            ValueKind::Bytes(bytes) => Ok(WsMessage::binary(bytes.to_vec())),
            _ => Err("WebSocket send failed: data must be string or uint8array".to_string()),
        });

        let frame = match frame {
            Ok(frame) => frame,
            Err(message) => {
                return Err(AsyncGcThrow::Error(
                    cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                ));
            }
        };

        let inner = Arc::clone(&self.inner);
        match bex2_io_core::spawn(send_ws_frame(inner, frame)).await {
            Ok(()) => Ok(()),
            Err(message) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
        }
    }

    async fn next<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        let inner = Arc::clone(&self.inner);
        match bex2_io_core::spawn(next_ws_frame(inner)).await {
            Ok(WsNextItem::Text(text)) => Ok(cx.with_gc(|gc| gc.alloc_async(text).into_any())),
            Ok(WsNextItem::Binary(bytes)) => Ok(cx.with_gc(|gc| gc.alloc_async(bytes).into_any())),
            Ok(WsNextItem::Close(close)) => Ok(cx.with_gc(|gc| gc.alloc_async(close).into_any())),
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
        // RFC 6455 §7.4: only codes an endpoint may send are valid.
        let close_code = match u16::try_from(code).map(CloseCode::from) {
            Ok(close_code) if close_code.is_allowed() => close_code,
            Ok(_) | Err(_) => {
                return Err(OwnedThrow::Error(InvalidArgument::Owned {
                    message: format!("{code} is not a valid WebSocket close code"),
                }));
            }
        };

        // RFC 6455 §5.5: close frame payload max 125 bytes (2 for status code, 123 for reason).
        if reason.len() > 123 {
            return Err(OwnedThrow::Error(InvalidArgument::Owned {
                message: format!(
                    "WebSocket close reason is {} bytes; a close frame carries at most 123",
                    reason.len()
                ),
            }));
        }

        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            if let Some(sink) = inner.sink.lock().await.as_mut() {
                let _ = sink
                    .send(WsMessage::Close(Some(CloseFrame {
                        code: close_code,
                        reason: reason.into(),
                    })))
                    .await;
            }
        })
        .await;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate bex2_runtime;

    use super::*;
    use crate::bindings::ws::WebSocket::Rust as _;

    #[test]
    fn ws_loopback_text_binary_and_close_handshake() {
        bex2_io_core::runtime_handle().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                while let Some(Ok(msg)) = ws.next().await {
                    match msg {
                        WsMessage::Text(t) => ws.send(WsMessage::text(t)).await.unwrap(),
                        WsMessage::Binary(b) => ws.send(WsMessage::binary(b)).await.unwrap(),
                        WsMessage::Close(_) => {
                            // Let `ws.next()` flush tungstenite's queued close echo frame.
                        }
                        _ => {}
                    }
                }
            });

            let url = format!("ws://{addr}/ws");
            let client = connect_ws_async(url, Vec::new(), Some(Duration::from_secs(5)))
                .await
                .unwrap_or_else(|_| panic!("WS connect failed"));

            // Invalid close code and overlong reason fail validation.
            assert!(client.close(1006, String::new()).await.is_err());
            assert!(client.close(1000, "x".repeat(124)).await.is_err());

            send_ws_frame(Arc::clone(&client.inner), WsMessage::text("hello ws"))
                .await
                .unwrap();
            match next_ws_frame(Arc::clone(&client.inner)).await.unwrap() {
                WsNextItem::Text(t) => assert_eq!(t, "hello ws"),
                _ => panic!("expected text frame"),
            }

            send_ws_frame(
                Arc::clone(&client.inner),
                WsMessage::binary(vec![1_u8, 2, 3]),
            )
            .await
            .unwrap();
            match next_ws_frame(Arc::clone(&client.inner)).await.unwrap() {
                WsNextItem::Binary(b) => assert_eq!(b, vec![1_u8, 2, 3]),
                _ => panic!("expected binary frame"),
            }

            client.close(1000, "bye".to_string()).await.unwrap();
            match next_ws_frame(Arc::clone(&client.inner)).await.unwrap() {
                WsNextItem::Close(ev) => {
                    assert_eq!(ev.code, 1000);
                    assert_eq!(ev.reason, "bye");
                }
                _ => panic!("expected close event"),
            }
            // Repeated next after close returns the same CloseEvent.
            match next_ws_frame(Arc::clone(&client.inner)).await.unwrap() {
                WsNextItem::Close(ev) => assert_eq!(ev.code, 1000),
                _ => panic!("expected repeated close event"),
            }

            server.await.unwrap();
        });
    }
}
