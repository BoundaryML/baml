//! `baml.ws` on wasm. The WebAssembly runtime has no WebSocket client yet:
//! `connect` raises `HostUnavailable`, so no socket value can exist and the
//! instance methods are unreachable.

#![allow(clippy::unused_async_trait_impl)]

use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt};

use crate::bindings::{
    AsyncGcThrow, OwnedPanic, OwnedThrow,
    errors::{InvalidArgument, Io},
    panics::HostUnavailable,
    ws::ConnectError,
};

pub struct Natives;

pub mod ws {
    /// Has no values; a WebSocket cannot be opened on wasm.
    #[derive(Debug)]
    pub(crate) enum Never {}

    pub struct WebSocket {
        pub(crate) never: Never,
    }
}

impl crate::bindings::ws::Rust for Natives {
    async fn _connect(
        _url: String,
        _headers: Vec<(String, String)>,
        _timeout_nanos: BigInt,
    ) -> Result<crate::ws::WebSocket, ConnectError> {
        Err(ConnectError::Panic(OwnedPanic::HostUnavailable(
            HostUnavailable::Owned {
                resource: "websocket".to_string(),
                message: "baml.ws.connect is not available in the WebAssembly runtime".to_string(),
            },
        )))
    }
}

impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
    async fn send<'s>(
        &self,
        _cx: &mut AsyncCx<'s>,
        _data: AsyncRoot<'s, Any>,
    ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        match self.never {}
    }

    async fn next<'s>(
        &self,
        _cx: &mut AsyncCx<'s>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        match self.never {}
    }

    async fn close(
        &self,
        _code: i64,
        _reason: String,
    ) -> Result<(), OwnedThrow<InvalidArgument::Owned>> {
        match self.never {}
    }
}
