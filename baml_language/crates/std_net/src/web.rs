//! `baml.net` on wasm. The WebAssembly runtime has no sockets: `bind` and
//! `connect` raise `HostUnavailable`, so no socket value can exist and the
//! instance methods are unreachable.

#[cfg(not(test))]
use std::ffi::c_void;

use baml_native_rt::BigInt;
#[cfg(not(test))]
use baml_native_rt::{__glue::RawVal, BamlCtx};

use crate::bindings::{
    OwnedPanic, OwnedThrow,
    errors::Io,
    net::{
        Datagram,
        TcpStream::ConnectError,
        UdpSocket::{RecvFromError, SendToError},
    },
    panics::HostUnavailable,
};

pub mod net {
    /// Has no values; a socket cannot be created on wasm.
    #[derive(Debug)]
    pub(crate) enum Never {}

    pub struct TcpStream {
        pub(crate) never: Never,
    }

    pub struct TcpListener {
        pub(crate) never: Never,
    }

    pub struct UdpSocket {
        pub(crate) never: Never,
    }
}

fn unavailable(what: &str) -> OwnedPanic {
    OwnedPanic::HostUnavailable(HostUnavailable::Owned {
        resource: "network".to_string(),
        message: format!("{what} is not available in the WebAssembly runtime"),
    })
}

/// Same symbol as the native fast path, which the code generator calls in
/// place of the `TcpStream._read` shim. There is no fast path on wasm.
///
/// # Safety
/// Same contract as the generated `TcpStream._read` shim.
#[cfg(not(test))]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_std_net_tcp_read_fast(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut c_void {
    crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread(ctx, argv)
}

/// Same symbol as the native fast path for `TcpStream._write_some`.
///
/// # Safety
/// Same contract as the generated `TcpStream._write_some` shim.
#[cfg(not(test))]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_std_net_tcp_write_some_fast(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut c_void {
    crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome(ctx, argv)
}

impl crate::bindings::net::TcpListener::Rust for crate::net::TcpListener {
    async fn bind(_addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        Err(OwnedThrow::Panic(unavailable("baml.net.TcpListener.bind")))
    }

    async fn accept(&self) -> Result<crate::net::TcpStream, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn local_addr(&self) -> Result<String, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }
}

impl crate::bindings::net::TcpStream::Rust for crate::net::TcpStream {
    async fn _connect(_addr: String, _timeout_nanos: BigInt) -> Result<Self, ConnectError> {
        Err(ConnectError::Panic(unavailable(
            "baml.net.TcpStream.connect",
        )))
    }

    async fn _read(&self, _limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn _write_some(&self, _data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }
}

impl crate::bindings::net::UdpSocket::Rust for crate::net::UdpSocket {
    async fn bind(_addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        Err(OwnedThrow::Panic(unavailable("baml.net.UdpSocket.bind")))
    }

    async fn local_addr(&self) -> Result<String, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn _send_to(
        &self,
        _data: Vec<u8>,
        _addr: String,
        _timeout_nanos: BigInt,
    ) -> Result<i64, SendToError> {
        match self.never {}
    }

    async fn _recv_from(&self, _timeout_nanos: BigInt) -> Result<Datagram::Owned, RecvFromError> {
        match self.never {}
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }
}
