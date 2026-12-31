//! `baml.http.Server` where nothing can listen: every way in raises
//! `HostUnavailable`.

use baml_native_rt::{Any, AsyncCx, AsyncRoot, Bigint, Bytes, Func, Str};

use crate::{
    Natives,
    bindings::{
        AsyncGcThrow, AsyncPanic,
        errors::Io,
        http::{
            _ServerState as State, _TlsKeys as Keys, Response, Server, ServerRequest, TlsConfig,
        },
        panics::HostUnavailable,
    },
};

pub struct _ServerState;
pub struct _TlsKeys;
pub struct _Upgraded;

pub(crate) fn unavailable<'s>(cx: &mut AsyncCx<'s>, what: &str) -> AsyncPanic<'s> {
    AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
        gc.alloc_async(HostUnavailable::Owned {
            resource: "http".to_string(),
            message: format!("{what} is not available in the WebAssembly runtime"),
        })
    }))
}

type IoThrow<'s> = AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>;

impl crate::bindings::http::Server::Rust for Natives {
    async fn bind<'s>(
        cx: &mut AsyncCx<'s>,
        _addr: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Server::Instance>, IoThrow<'s>> {
        Err(AsyncGcThrow::Panic(unavailable(cx, "baml.http.Server")))
    }

    async fn _serve<'s>(
        cx: &mut AsyncCx<'s>,
        _state: AsyncRoot<'s, State::Instance>,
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
        _tls_keys: Option<AsyncRoot<'s, Keys::Instance>>,
        _allow_tls1_2: bool,
        _tls_handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
        _allow_http1: bool,
        _allow_http2: bool,
        _max_body_size: i64,
        _max_connections: i64,
        _header_read_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<std::convert::Infallible, IoThrow<'s>> {
        Err(AsyncGcThrow::Panic(unavailable(cx, "baml.http.Server")))
    }
}

impl crate::bindings::http::TlsConfig::Rust for Natives {
    async fn _new<'s>(
        cx: &mut AsyncCx<'s>,
        _cert_pem: AsyncRoot<'s, Bytes>,
        _key_pem: AsyncRoot<'s, Bytes>,
        _allow_tls1_2: bool,
        _handshake_timeout_nanos: AsyncRoot<'s, Bigint>,
    ) -> Result<AsyncRoot<'s, TlsConfig::Instance>, IoThrow<'s>> {
        Err(AsyncGcThrow::Panic(unavailable(cx, "baml.http.TlsConfig")))
    }
}
