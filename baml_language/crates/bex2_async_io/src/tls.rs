//! Sans-IO `rustls` async [`TlsStream<S>`] over any `hyper::rt::Read + hyper::rt::Write`
//! transport (zero `tokio-rustls`, heap-boxed `rustls::Connection` state).

use std::{
    future::Future,
    io::{self, Read as _, Write as _},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use hyper::rt::{Read, ReadBuf, ReadBufCursor, Write};
use rustls::{ClientConfig, ClientConnection, Connection, ServerConfig, ServerConnection};
use rustls_pki_types::{InvalidDnsNameError, ServerName};

/// Builds a rustls [`ServerName`] from a URL host string, stripping RFC 3986
/// square brackets around IPv6 literals (e.g., `"[::1]"` -> `::1`).
///
/// # Errors
/// Returns [`InvalidDnsNameError`] if the unbracketed host is neither a valid
/// DNS name nor an IP address literal.
pub fn server_name_from_host(host: &str) -> Result<ServerName<'static>, InvalidDnsNameError> {
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    ServerName::try_from(unbracketed.to_owned())
}

/// Asynchronous TLS stream wrapping any [`hyper::rt::Read`] + [`hyper::rt::Write`]
/// transport with a heap-boxed sans-IO [`rustls::Connection`].
pub struct TlsStream<S> {
    io: S,
    conn: Box<Connection>,
    eof: bool,
    write_shutdown: bool,
}

impl<S> TlsStream<S> {
    /// Borrows the underlying transport `S`.
    #[inline]
    pub fn get_ref(&self) -> &S {
        &self.io
    }

    /// Mutably borrows the underlying transport `S`.
    #[inline]
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.io
    }

    /// Borrows the underlying [`rustls::Connection`].
    #[inline]
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Returns the negotiated ALPN protocol bytes (e.g., `b"h2"` or `b"http/1.1"`).
    #[inline]
    pub fn alpn_protocol(&self) -> Option<&[u8]> {
        self.conn.alpn_protocol()
    }
}

impl<S: Read + Write + Unpin> TlsStream<S> {
    /// Performs an asynchronous TLS client handshake over `io`.
    pub async fn connect(
        io: S,
        server_name: ServerName<'static>,
        config: Arc<ClientConfig>,
    ) -> io::Result<Self> {
        let client = ClientConnection::new(config, server_name)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let mut stream = Self {
            io,
            conn: Box::new(Connection::Client(client)),
            eof: false,
            write_shutdown: false,
        };
        HandshakeFuture {
            stream: &mut stream,
        }
        .await?;
        Ok(stream)
    }

    /// Performs an asynchronous TLS server handshake over `io`.
    pub async fn accept(io: S, config: Arc<ServerConfig>) -> io::Result<Self> {
        let server = ServerConnection::new(config)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let mut stream = Self {
            io,
            conn: Box::new(Connection::Server(server)),
            eof: false,
            write_shutdown: false,
        };
        HandshakeFuture {
            stream: &mut stream,
        }
        .await?;
        Ok(stream)
    }

    /// Reads decrypted application bytes into `buf` (`0` = clean TLS EOF).
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        std::future::poll_fn(|cx| {
            let mut rbuf = ReadBuf::new(buf);
            match Pin::new(&mut *self).poll_read(cx, rbuf.unfilled()) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(())) => Poll::Ready(Ok(rbuf.filled().len())),
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            }
        })
        .await
    }

    /// Writes plaintext application bytes into the TLS stream.
    pub async fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        std::future::poll_fn(|cx| Pin::new(&mut *self).poll_write(cx, buf)).await
    }

    /// Writes all plaintext bytes in `buf` and flushes ciphertext to the underlying transport.
    pub async fn write_all(&mut self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let n = self.write(buf).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write whole TLS buffer",
                ));
            }
            buf = &buf[n..];
        }
        self.flush().await
    }

    /// Flushes all pending encrypted TLS records to the underlying transport.
    pub async fn flush(&mut self) -> io::Result<()> {
        std::future::poll_fn(|cx| Pin::new(&mut *self).poll_flush(cx)).await
    }

    /// Sends TLS `close_notify`, flushes ciphertext, and shuts down the write half.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        std::future::poll_fn(|cx| Pin::new(&mut *self).poll_shutdown(cx)).await
    }

    fn poll_write_tls_all(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.conn.wants_write() {
            let mut adapter = SyncWriteAdapter {
                io: &mut self.io,
                cx,
            };
            match self.conn.write_tls(&mut adapter) {
                Ok(0) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "underlying transport wrote 0 TLS bytes",
                    )));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Poll::Ready(Ok(()))
    }

    fn poll_read_tls_once(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        let mut adapter = SyncReadAdapter {
            io: &mut self.io,
            cx,
        };
        match self.conn.read_tls(&mut adapter) {
            Ok(0) => {
                self.eof = true;
                Poll::Ready(Ok(0))
            }
            Ok(n) => {
                if let Err(tls_err) = self.conn.process_new_packets() {
                    // Best-effort flush any alert generated by rustls before returning error.
                    let _ = self.poll_write_tls_all(cx);
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, tls_err)));
                }
                Poll::Ready(Ok(n))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
            Err(e) => Poll::Ready(Err(e)),
        }
    }

    fn poll_handshake(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            let mut made_progress = false;
            if self.conn.wants_write() {
                match self.poll_write_tls_all(cx) {
                    Poll::Ready(Ok(())) => {
                        made_progress = true;
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => {
                        if !self.conn.is_handshaking() {
                            return Poll::Pending;
                        }
                        // If rustls also wants to read, try making progress on read before yielding.
                        if !self.conn.wants_read() {
                            return Poll::Pending;
                        }
                    }
                }
            }

            if !self.conn.is_handshaking() {
                // Flush any final handshake flight (e.g., Finished message).
                return self.poll_write_tls_all(cx);
            }

            if self.conn.wants_read() {
                match self.poll_read_tls_once(cx) {
                    Poll::Ready(Ok(0)) => {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "EOF during TLS handshake",
                        )));
                    }
                    Poll::Ready(Ok(_)) => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => {
                        // `NB-81`: Only loop back to write if we made write progress in this
                        // iteration; if BOTH write and read returned `Poll::Pending`, yield
                        // immediately instead of busy-spinning!
                        if made_progress && self.conn.wants_write() {
                            continue;
                        }
                        return Poll::Pending;
                    }
                }
            }
            return Poll::Ready(Ok(()));
        }
    }
}

struct HandshakeFuture<'a, S> {
    stream: &'a mut TlsStream<S>,
}

impl<S: Read + Write + Unpin> Future for HandshakeFuture<'_, S> {
    type Output = io::Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.stream.poll_handshake(cx)
    }
}

struct SyncReadAdapter<'a, 'b, S> {
    io: &'a mut S,
    cx: &'a mut Context<'b>,
}

impl<S: Read + Unpin> io::Read for SyncReadAdapter<'_, '_, S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut rbuf = ReadBuf::new(buf);
        match Pin::new(&mut *self.io).poll_read(self.cx, rbuf.unfilled()) {
            Poll::Ready(Ok(())) => Ok(rbuf.filled().len()),
            Poll::Ready(Err(e)) => Err(e),
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

struct SyncWriteAdapter<'a, 'b, S> {
    io: &'a mut S,
    cx: &'a mut Context<'b>,
}

impl<S: Write + Unpin> io::Write for SyncWriteAdapter<'_, '_, S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match Pin::new(&mut *self.io).poll_write(self.cx, buf) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match Pin::new(&mut *self.io).poll_flush(self.cx) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl<S: Read + Write + Unpin> Read for TlsStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: ReadBufCursor<'_>,
    ) -> Poll<Result<(), io::Error>> {
        let this = self.get_mut();
        let cap = buf.remaining();
        if cap == 0 {
            return Poll::Ready(Ok(()));
        }

        // Small stack scratch buffer for `rustls::Reader::read(&mut [u8])` so we never
        // pass uninitialized memory to `std::io::Read`.
        let mut scratch = [0u8; 16 * 1024];
        let to_read = cap.min(scratch.len());

        loop {
            match this.conn.reader().read(&mut scratch[..to_read]) {
                Ok(0) => return Poll::Ready(Ok(())),
                Ok(n) => {
                    buf.put_slice(&scratch[..n]);
                    return Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // Flush any TLS protocol responses (e.g., KeyUpdate / NewSessionTicket / Alert).
                    if this.conn.wants_write() {
                        match this.poll_write_tls_all(cx) {
                            Poll::Ready(Err(we)) => return Poll::Ready(Err(we)),
                            Poll::Ready(Ok(())) | Poll::Pending => {}
                        }
                    }

                    if this.eof {
                        // Peer closed TCP without TLS close_notify.
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "TLS peer closed connection without close_notify",
                        )));
                    }

                    match this.poll_read_tls_once(cx) {
                        Poll::Ready(Ok(_)) => continue,
                        Poll::Ready(Err(re)) => return Poll::Ready(Err(re)),
                        Poll::Pending => return Poll::Pending,
                    }
                }
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
    }
}

impl<S: Read + Write + Unpin> Write for TlsStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, io::Error>> {
        let this = self.get_mut();
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }

        // Apply backpressure: if ciphertext from an earlier write is still pending, flush
        // it to the socket before encrypting more plaintext into rustls's buffer.
        if this.conn.wants_write() {
            match this.poll_write_tls_all(cx) {
                Poll::Ready(Ok(())) => {}
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }

        let n = this.conn.writer().write(buf)?;
        // Best-effort drive ciphertext onto the socket immediately; if the socket returns
        // WouldBlock we still report `Ok(n)` because `n` bytes are buffered in `rustls`
        // and will be flushed on the next `poll_write` or `poll_flush`.
        match this.poll_write_tls_all(cx) {
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Ready(Ok(())) | Poll::Pending => Poll::Ready(Ok(n)),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        let this = self.get_mut();
        match this.poll_write_tls_all(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.io).poll_flush(cx),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        let this = self.get_mut();
        if !this.write_shutdown {
            this.conn.send_close_notify();
            this.write_shutdown = true;
        }
        match this.poll_write_tls_all(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.io).poll_shutdown(cx),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Transport stream that is either plaintext `S` or TLS-wrapped [`TlsStream<S>`].
pub enum MaybeTlsStream<S> {
    Plain(S),
    Tls(Box<TlsStream<S>>),
}

impl<S: Read + Write + Unpin> Read for MaybeTlsStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<Result<(), io::Error>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(&mut **s).poll_read(cx, buf),
        }
    }
}

impl<S: Read + Write + Unpin> Write for MaybeTlsStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, io::Error>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(&mut **s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(&mut **s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(&mut **s).poll_shutdown(cx),
        }
    }
}
