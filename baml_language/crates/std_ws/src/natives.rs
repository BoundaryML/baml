//! What `baml.ws` calls: moves values between the GC heap and a [`Socket`],
//! and picks what opens it.

use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt, ValueKind};
use std_net_policy::{duration_to_owned, timeout_from_le_bytes};

use crate::{
    WsConnectError, WsEvent,
    bindings::{
        AsyncGcThrow, AsyncPanic, OwnedPanic, OwnedThrow,
        errors::{InvalidArgument, Io, Timeout},
        panics::HostUnavailable,
        ws::{CloseEvent, ConnectError, WebSocket as WebSocketBindings},
    },
    check_close_args,
};

pub struct Natives;

pub mod ws {
    /// An open (or closed) WebSocket. Dropping it closes the connection.
    pub struct WebSocket {
        pub(crate) inner: super::Socket,
    }
}

/// A connection this process runs, or one the host does.
pub(crate) enum Socket {
    #[cfg(not(target_family = "wasm"))]
    Os(crate::os::WebSocketHandle),
    Host(crate::web::Socket),
}

/// A message to send, borrowed from the heap.
#[derive(Clone, Copy)]
pub(crate) enum Payload<'a> {
    Text(&'a str),
    Binary(&'a [u8]),
}

/// What tells when a queued message was written. A host does not say.
#[cfg(not(target_family = "wasm"))]
type Ack = std::sync::Arc<crate::os::SendResultSlot>;
#[cfg(target_family = "wasm")]
type Ack = std::convert::Infallible;

impl Socket {
    fn queue(&self, payload: Payload<'_>) -> Result<Option<Ack>, String> {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(socket) => socket.queue(payload).map(Some),
            Self::Host(socket) => match payload {
                Payload::Text(text) => socket.send(false, text.as_bytes()),
                Payload::Binary(bytes) => socket.send(true, bytes),
            }
            .map(|()| None),
        }
    }
}

async fn connect(
    url: String,
    headers: Vec<(String, String)>,
    timeout_nanos: BigInt,
) -> Result<Socket, WsConnectError> {
    let limit = timeout_from_le_bytes(&timeout_nanos.0);
    #[cfg(not(target_family = "wasm"))]
    {
        use baml_native_rt::sysop::{Policy, WEBSOCKET, policy};
        match policy(WEBSOCKET) {
            Policy::Native => {
                return crate::os::connect(url, headers, limit)
                    .await
                    .map(Socket::Os);
            }
            Policy::HostDelegated => {}
            Policy::Denied => {
                return Err(WsConnectError::Io(
                    "sysop 'websocket' is disabled by host policy".to_string(),
                ));
            }
        }
    }
    crate::web::connect(url, headers, limit)
        .await
        .map(Socket::Host)
}

impl crate::bindings::ws::Rust for Natives {
    async fn _connect(
        url: String,
        headers: Vec<(String, String)>,
        timeout_nanos: BigInt,
    ) -> Result<ws::WebSocket, ConnectError> {
        match connect(url, headers, timeout_nanos).await {
            Ok(inner) => Ok(ws::WebSocket { inner }),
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
                    message: "baml.ws.connect needs a WebSocket implementation, and this host has \
                              none"
                        .to_string(),
                }),
            )),
        }
    }

    async fn _accept_upgraded<'s>(
        cx: &mut AsyncCx<'s>,
        conn: AsyncRoot<'s, crate::bindings::http::_Upgraded::Instance>,
    ) -> Result<AsyncRoot<'s, WebSocketBindings::Instance>, AsyncPanic<'s>> {
        #[cfg(not(target_family = "wasm"))]
        {
            let inner = Socket::Os(crate::os::accept_upgraded(cx, &conn)?);
            Ok(cx.with_gc(|gc| {
                let socket = WebSocketBindings::instance(gc, ws::WebSocket { inner });
                gc.promote(socket)
            }))
        }
        // `baml.http.Server` makes the connections this takes.
        #[cfg(target_family = "wasm")]
        {
            let _ = conn;
            Err(AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
                gc.alloc_async(HostUnavailable::Owned {
                    resource: "websocket".to_string(),
                    message: "baml.http.Server is not available in the WebAssembly runtime"
                        .to_string(),
                })
            })))
        }
    }
}

type IoThrow<'s> = AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>;

fn io_throw<'s>(cx: &mut AsyncCx<'s>, message: String) -> IoThrow<'s> {
    AsyncGcThrow::Error(cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })))
}

impl crate::bindings::ws::WebSocket::Rust for ws::WebSocket {
    async fn send<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        data: AsyncRoot<'s, Any>,
    ) -> Result<(), IoThrow<'s>> {
        // Queued in here, where the heap's bytes are borrowed.
        let queued = cx.with_gc(|gc| match gc.borrow(&data).kind() {
            ValueKind::Str(text) => self.inner.queue(Payload::Text(text)),
            ValueKind::Bytes(bytes) => self.inner.queue(Payload::Binary(&bytes)),
            _ => Err("WebSocket send failed: data must be string or uint8array".to_string()),
        });
        let sent = match queued {
            #[cfg(not(target_family = "wasm"))]
            Ok(Some(ack)) => ack.wait().await,
            #[cfg(target_family = "wasm")]
            Ok(Some(never)) => match never {},
            Ok(None) => Ok(()),
            Err(message) => Err(message),
        };
        sent.map_err(|message| io_throw(cx, message))
    }

    async fn next<'s>(&self, cx: &mut AsyncCx<'s>) -> Result<AsyncRoot<'s, Any>, IoThrow<'s>> {
        let event = match &self.inner {
            #[cfg(not(target_family = "wasm"))]
            Socket::Os(socket) => socket.next().await,
            Socket::Host(socket) => socket.next().await,
        };
        let event = event.map_err(|message| io_throw(cx, message))?;
        Ok(cx.with_gc(|gc| match event {
            WsEvent::Text(text) => gc.alloc_async(text).into_any(),
            WsEvent::Binary(bytes) => gc.alloc_async(bytes).into_any(),
            WsEvent::Close { code, reason } => gc
                .alloc_async(CloseEvent::Owned {
                    code: i64::from(code),
                    reason,
                })
                .into_any(),
        }))
    }

    async fn close(
        &self,
        code: i64,
        reason: String,
    ) -> Result<(), OwnedThrow<InvalidArgument::Owned>> {
        let closed = match (check_close_args(code, &reason), &self.inner) {
            (Err(message), _) => Err(message),
            #[cfg(not(target_family = "wasm"))]
            (Ok(code), Socket::Os(socket)) => {
                socket.close(code, reason).await;
                Ok(())
            }
            (Ok(code), Socket::Host(socket)) => socket.close(code, &reason),
        };
        closed.map_err(|message| OwnedThrow::Error(InvalidArgument::Owned { message }))
    }
}
