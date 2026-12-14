/// A TCP connection. Created by `baml.net.TcpStream.connect` or returned by
/// `baml.net.TcpListener.accept`.
///
/// Implements `baml.io.Read` and `baml.io.Write`.
rust "std_net" class TcpStream {
    /// Opens a TCP connection to `addr` (e.g. `"127.0.0.1:8080"`) and returns the stream.
    ///
    /// `timeout` bounds how long to wait for the connection to be established;
    /// `null` (the default) waits indefinitely (subject to the OS default). On
    /// expiry this throws `baml.errors.Timeout`.
    function connect(addr: string, timeout: root.time.Duration? = null) -> TcpStream
        throws root.errors.Io | root.errors.Timeout
    {
        // Thin wrapper resolving the default: async rust functions don't fill
        // omitted args, so `connect` forwards to the all-required `_connect` sys-op.
        TcpStream._connect(addr, timeout?.to_nanoseconds() ?? 0n)
    }

    /// (internal)
    //baml:effects Net
    //rust:async
    rust function _connect(addr: string, timeout_nanos: bigint) -> TcpStream
        throws root.errors.Io | root.errors.Timeout

    /// (internal) The Rust implementation of `read`.
    //baml:effects Net
    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    implements root.io.Read {
        /// Read at most `limit` bytes. Blocks until data or EOF is available.
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }
    }

    /// (internal) The Rust implementation of `write_some`.
    //baml:effects Net
    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    implements root.io.Write {
        /// Attempt one write and return the number of bytes accepted.
        function write_some(self, data: uint8array) -> int throws root.errors.Io {
            self._write_some(data)
        }

        /// No-op because TCP streams are unbuffered.
        function flush(self) -> void throws never {}
    }

    /// Closes the connection.
    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

/// A bound TCP listener. Created by `baml.net.TcpListener.bind`. Calling `accept`
/// suspends the current BAML thread until an incoming connection arrives (or the
/// thread is cancelled).
///
/// # Examples
///
/// ```baml
/// let listener = baml.net.TcpListener.bind("127.0.0.1:8080");
/// while (true) {
///     let conn: baml.net.TcpStream = listener.accept();
///     spawn {
///         connection_handler(conn);
///     }
/// }
/// ```
rust "std_net" class TcpListener {
    /// Binds to `addr` (e.g. `"127.0.0.1:8080"`) and returns a listener ready to
    /// accept incoming connections.
    //baml:effects Net
    //rust:async
    rust function bind(addr: string) -> TcpListener throws root.errors.Io

    /// Waits for the next incoming connection and returns it as a `TcpStream`.
    //baml:effects Net
    //rust:async
    rust function accept(self) -> TcpStream throws root.errors.Io

    /// The address the listener is bound to, e.g. `"127.0.0.1:54321"`. After
    /// binding port `0`, this is the port the OS chose.
    //baml:effects Net
    //rust:async
    rust function local_addr(self) -> string throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

/// A UDP socket. Created by `baml.net.UdpSocket.bind`. UDP is connectionless and
/// message-oriented: every `send_to` / `recv_from` carries a single datagram.
rust "std_net" class UdpSocket {
    /// Binds to `addr` (e.g. `"0.0.0.0:0"` for an OS-assigned ephemeral port) and
    /// returns the socket.
    //baml:effects Net
    //rust:async
    rust function bind(addr: string) -> UdpSocket throws root.errors.Io

    /// The address the socket is bound to, e.g. `"127.0.0.1:54321"`. After
    /// binding port `0`, this is the port the OS chose.
    //baml:effects Net
    //rust:async
    rust function local_addr(self) -> string throws root.errors.Io

    /// Sends `data` as a single datagram to `addr`. Returns the number of bytes sent.
    ///
    /// `timeout` bounds the send; `null` (the default) blocks indefinitely. On
    /// expiry this throws `baml.errors.Timeout`. Mirrors `UdpSocket::set_write_timeout`.
    function send_to(
        self,
        data: uint8array,
        addr: string,
        timeout: root.time.Duration? = null,
    ) -> int throws root.errors.Io | root.errors.Timeout {
        self._send_to(data, addr, timeout?.to_nanoseconds() ?? 0n)
    }

    /// (internal)
    //baml:effects Net
    //rust:async
    rust function _send_to(self, data: uint8array, addr: string, timeout_nanos: bigint) -> int
        throws root.errors.Io | root.errors.Timeout

    /// Receives a single datagram, returning its payload bytes together with the
    /// address of the sender.
    ///
    /// `timeout` bounds the wait for a datagram; `null` (the default) blocks
    /// indefinitely. On expiry this throws `baml.errors.Timeout` and the socket
    /// remains usable. Mirrors `UdpSocket::set_read_timeout`.
    function recv_from(self, timeout: root.time.Duration? = null) -> Datagram
        throws root.errors.Io | root.errors.Timeout
    {
        self._recv_from(timeout?.to_nanoseconds() ?? 0n)
    }

    /// (internal)
    //baml:effects Net
    //rust:async
    rust function _recv_from(self, timeout_nanos: bigint) -> Datagram
        throws root.errors.Io | root.errors.Timeout

    /// Closes the socket.
    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

/// A received UDP datagram: the payload bytes and the address of the sender.
class Datagram {
    data: uint8array,
    addr: string,
}
