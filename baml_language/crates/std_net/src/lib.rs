#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpStream {
        type Marker = crate::bindings::net::TcpStream::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpListener {
        type Marker = crate::bindings::net::TcpListener::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::UdpSocket {
        type Marker = crate::bindings::net::UdpSocket::Instance;
    }
}

use std::{sync::Arc, time::Duration};

use baml_native_rt::BigInt;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::bindings::{
    OwnedThrow,
    errors::{Io, Timeout},
    net::{
        Datagram,
        TcpStream::ConnectError,
        UdpSocket::{RecvFromError, SendToError},
    },
    time::Duration as BamlDuration,
};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;
const MAX_UDP_DATAGRAM_BYTES: usize = 65_535;

pub mod net {
    use std::sync::Arc;

    pub struct TcpStream {
        pub(crate) stream: Arc<tokio::sync::Mutex<Option<tokio::net::TcpStream>>>,
    }

    impl TcpStream {
        pub(crate) fn new(stream: tokio::net::TcpStream) -> Self {
            Self {
                stream: Arc::new(tokio::sync::Mutex::new(Some(stream))),
            }
        }
    }

    pub struct TcpListener {
        pub(crate) listener: Arc<tokio::sync::Mutex<Option<tokio::net::TcpListener>>>,
    }

    impl TcpListener {
        pub(crate) fn new(listener: tokio::net::TcpListener) -> Self {
            Self {
                listener: Arc::new(tokio::sync::Mutex::new(Some(listener))),
            }
        }
    }

    pub struct UdpSocket {
        pub(crate) socket: Arc<tokio::sync::Mutex<Option<tokio::net::UdpSocket>>>,
    }

    impl UdpSocket {
        pub(crate) fn new(socket: tokio::net::UdpSocket) -> Self {
            Self {
                socket: Arc::new(tokio::sync::Mutex::new(Some(socket))),
            }
        }
    }
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

/// Converts signed little-endian two's-complement nanosecond bytes into a
/// timeout duration. Non-positive values mean "no timeout" (`None`).
fn optional_timeout_from_nanos(nanos: &BigInt) -> Option<Duration> {
    let bytes = &nanos.0;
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

impl crate::bindings::net::TcpListener::Rust for crate::net::TcpListener {
    async fn bind(addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let listener = tokio::net::TcpListener::bind(&addr)
                .await
                .map_err(|e| io_owned(format!("Failed to bind TCP listener '{addr}': {e}")))?;
            Ok(Self::new(listener))
        })
        .await
    }

    async fn accept(&self) -> Result<crate::net::TcpStream, OwnedThrow<Io::Owned>> {
        let listener_arc = Arc::clone(&self.listener);
        let res = bex2_io_core::spawn(async move {
            let guard = listener_arc.lock().await;
            let Some(listener) = guard.as_ref() else {
                return Err("TCP listener is closed".to_string());
            };
            let (stream, _) = listener
                .accept()
                .await
                .map_err(|e| format!("TCP accept failed: {e}"))?;
            Ok(stream)
        })
        .await;

        match res {
            Ok(stream) => Ok(crate::net::TcpStream::new(stream)),
            Err(message) => Err(io_owned(message)),
        }
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let listener_arc = Arc::clone(&self.listener);
        bex2_io_core::spawn(async move {
            let mut guard = listener_arc.lock().await;
            let _ = guard.take();
            Ok(())
        })
        .await
    }
}

impl crate::bindings::net::TcpStream::Rust for crate::net::TcpStream {
    async fn _connect(addr: String, timeout_nanos: BigInt) -> Result<Self, ConnectError> {
        let timeout = optional_timeout_from_nanos(&timeout_nanos);
        bex2_io_core::spawn(async move {
            let stream = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, tokio::net::TcpStream::connect(&addr)).await {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => {
                        return Err(ConnectError::Io(Io::Owned {
                            message: format!("Failed to connect to '{addr}': {e}"),
                        }));
                    }
                    Err(_) => {
                        return Err(ConnectError::Timeout(Timeout::Owned {
                            message: format!("TCP connect to '{addr}' timed out"),
                            duration: Some(duration_to_owned(limit)),
                            timeout_type: "timeout".to_string(),
                        }));
                    }
                }
            } else {
                tokio::net::TcpStream::connect(&addr).await.map_err(|e| {
                    ConnectError::Io(Io::Owned {
                        message: format!("Failed to connect to '{addr}': {e}"),
                    })
                })?
            };
            Ok(Self::new(stream))
        })
        .await
    }

    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        let stream_arc = Arc::clone(&self.stream);
        bex2_io_core::spawn(async move {
            let mut guard = stream_arc.lock().await;
            let Some(stream) = guard.as_mut() else {
                return Err(io_owned("TCP stream is closed".to_string()));
            };
            if limit <= 0 {
                return Ok(Some(Vec::new()));
            }
            let cap = usize::try_from(limit)
                .unwrap_or(usize::MAX)
                .min(MAX_READ_LIMIT);
            let mut buf = vec![0u8; cap];
            let n = stream
                .read(&mut buf)
                .await
                .map_err(|e| io_owned(format!("TCP read failed: {e}")))?;
            if n == 0 {
                Ok(None)
            } else {
                buf.truncate(n);
                Ok(Some(buf))
            }
        })
        .await
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let stream_arc = Arc::clone(&self.stream);
        bex2_io_core::spawn(async move {
            let mut guard = stream_arc.lock().await;
            let Some(stream) = guard.as_mut() else {
                return Err(io_owned("TCP stream is closed".to_string()));
            };
            let n = stream
                .write(&data)
                .await
                .map_err(|e| io_owned(format!("TCP write failed: {e}")))?;
            Ok(i64::try_from(n).unwrap_or(i64::MAX))
        })
        .await
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let stream_arc = Arc::clone(&self.stream);
        bex2_io_core::spawn(async move {
            let mut guard = stream_arc.lock().await;
            if let Some(mut stream) = guard.take() {
                let _ = stream.shutdown().await;
            }
            Ok(())
        })
        .await
    }
}

impl crate::bindings::net::UdpSocket::Rust for crate::net::UdpSocket {
    async fn bind(addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let sock = tokio::net::UdpSocket::bind(&addr)
                .await
                .map_err(|e| io_owned(format!("Failed to bind UDP socket '{addr}': {e}")))?;
            Ok(Self::new(sock))
        })
        .await
    }

    async fn _send_to(
        &self,
        data: Vec<u8>,
        addr: String,
        timeout_nanos: BigInt,
    ) -> Result<i64, SendToError> {
        let timeout = optional_timeout_from_nanos(&timeout_nanos);
        let socket_arc = Arc::clone(&self.socket);
        bex2_io_core::spawn(async move {
            let guard = socket_arc.lock().await;
            let Some(sock) = guard.as_ref() else {
                return Err(SendToError::Io(Io::Owned {
                    message: "UDP socket is closed".to_string(),
                }));
            };
            let sent = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, sock.send_to(&data, &addr)).await {
                    Ok(Ok(n)) => n,
                    Ok(Err(e)) => {
                        return Err(SendToError::Io(Io::Owned {
                            message: format!("UDP send_to '{addr}' failed: {e}"),
                        }));
                    }
                    Err(_) => {
                        return Err(SendToError::Timeout(Timeout::Owned {
                            message: format!("UDP send_to '{addr}' timed out"),
                            duration: Some(duration_to_owned(limit)),
                            timeout_type: "timeout".to_string(),
                        }));
                    }
                }
            } else {
                sock.send_to(&data, &addr).await.map_err(|e| {
                    SendToError::Io(Io::Owned {
                        message: format!("UDP send_to '{addr}' failed: {e}"),
                    })
                })?
            };
            Ok(i64::try_from(sent).unwrap_or(i64::MAX))
        })
        .await
    }

    async fn _recv_from(&self, timeout_nanos: BigInt) -> Result<Datagram::Owned, RecvFromError> {
        let timeout = optional_timeout_from_nanos(&timeout_nanos);
        let socket_arc = Arc::clone(&self.socket);
        bex2_io_core::spawn(async move {
            let guard = socket_arc.lock().await;
            let Some(sock) = guard.as_ref() else {
                return Err(RecvFromError::Io(Io::Owned {
                    message: "UDP socket is closed".to_string(),
                }));
            };
            let mut buf = vec![0u8; MAX_UDP_DATAGRAM_BYTES];
            let (n, peer) = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, sock.recv_from(&mut buf)).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(e)) => {
                        return Err(RecvFromError::Io(Io::Owned {
                            message: format!("UDP recv_from failed: {e}"),
                        }));
                    }
                    Err(_) => {
                        return Err(RecvFromError::Timeout(Timeout::Owned {
                            message: "UDP recv_from timed out".to_string(),
                            duration: Some(duration_to_owned(limit)),
                            timeout_type: "timeout".to_string(),
                        }));
                    }
                }
            } else {
                sock.recv_from(&mut buf).await.map_err(|e| {
                    RecvFromError::Io(Io::Owned {
                        message: format!("UDP recv_from failed: {e}"),
                    })
                })?
            };
            buf.truncate(n);
            Ok(Datagram::Owned {
                data: buf,
                addr: peer.to_string(),
            })
        })
        .await
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let socket_arc = Arc::clone(&self.socket);
        bex2_io_core::spawn(async move {
            let mut guard = socket_arc.lock().await;
            let _ = guard.take();
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::used_underscore_items)]
mod tests {
    extern crate bex2_runtime;

    use super::*;
    use crate::bindings::net::{
        TcpListener::Rust as _, TcpStream::Rust as _, UdpSocket::Rust as _,
    };

    fn bigint_i64(n: i64) -> BigInt {
        BigInt(n.to_le_bytes().to_vec())
    }

    #[test]
    fn timeout_nanos_parsing() {
        assert_eq!(optional_timeout_from_nanos(&BigInt(vec![])), None);
        assert_eq!(optional_timeout_from_nanos(&bigint_i64(0)), None);
        assert_eq!(optional_timeout_from_nanos(&bigint_i64(-100)), None);
        assert_eq!(
            optional_timeout_from_nanos(&bigint_i64(5_000_000)),
            Some(Duration::from_millis(5))
        );
    }

    #[test]
    fn tcp_loopback_echo() {
        bex2_io_core::runtime_handle().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap().to_string();

            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let peer = crate::net::TcpStream::new(stream);
                let data = peer._read(64).await.unwrap().unwrap();
                assert_eq!(data, b"ping");
                peer._write_some(b"pong".to_vec()).await.unwrap();
                peer.close().await.unwrap();
            });

            let client = crate::net::TcpStream::_connect(addr, bigint_i64(2_000_000_000))
                .await
                .unwrap();
            assert_eq!(client._write_some(b"ping".to_vec()).await.unwrap(), 4);
            assert_eq!(client._read(64).await.unwrap(), Some(b"pong".to_vec()));
            assert_eq!(client._read(64).await.unwrap(), None);
            client.close().await.unwrap();
            server.await.unwrap();
        });
    }

    #[test]
    fn tcp_listener_bind_and_close() {
        bex2_io_core::runtime_handle().block_on(async {
            let listener = crate::net::TcpListener::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            listener.close().await.unwrap();
            listener.close().await.unwrap();
        });
    }

    #[test]
    fn udp_loopback_send_recv_and_timeout() {
        bex2_io_core::runtime_handle().block_on(async {
            let recv_sock = crate::net::UdpSocket::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            let recv_addr = recv_sock
                .socket
                .lock()
                .await
                .as_ref()
                .unwrap()
                .local_addr()
                .unwrap()
                .to_string();
            let send_sock = crate::net::UdpSocket::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();

            let sent = send_sock
                ._send_to(b"hello udp".to_vec(), recv_addr, bigint_i64(0))
                .await
                .unwrap();
            assert_eq!(sent, 9);

            let dg = recv_sock
                ._recv_from(bigint_i64(1_000_000_000))
                .await
                .unwrap();
            assert_eq!(dg.data, b"hello udp");
            assert!(dg.addr.starts_with("127.0.0.1:"));

            // Recv with short timeout on quiet socket times out cleanly.
            let err = recv_sock
                ._recv_from(bigint_i64(10_000_000))
                .await
                .unwrap_err();
            assert!(matches!(err, RecvFromError::Timeout(_)));

            send_sock.close().await.unwrap();
            recv_sock.close().await.unwrap();
        });
    }
}
