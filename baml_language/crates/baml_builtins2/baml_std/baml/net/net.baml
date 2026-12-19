rust "std_net" class TcpStream {
    function connect(addr: string, timeout: root.time.Duration? = null) -> TcpStream
        throws root.errors.Io | root.errors.Timeout
    {
        TcpStream._connect(addr, timeout?.to_nanoseconds() ?? 0n)
    }

    //baml:effects Net
    //rust:async
    rust function _connect(addr: string, timeout_nanos: bigint) -> TcpStream
        throws root.errors.Io | root.errors.Timeout

    //baml:effects Net
    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    implements root.io.Read {
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }
    }

    //baml:effects Net
    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    implements root.io.Write {
        function write_some(self, data: uint8array) -> int throws root.errors.Io {
            self._write_some(data)
        }

        function flush(self) -> void throws never {}
    }

    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

rust "std_net" class TcpListener {
    //baml:effects Net
    //rust:async
    rust function bind(addr: string) -> TcpListener throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function accept(self) -> TcpStream throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function local_addr(self) -> string throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

rust "std_net" class UdpSocket {
    //baml:effects Net
    //rust:async
    rust function bind(addr: string) -> UdpSocket throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function local_addr(self) -> string throws root.errors.Io

    function send_to(
        self,
        data: uint8array,
        addr: string,
        timeout: root.time.Duration? = null,
    ) -> int throws root.errors.Io | root.errors.Timeout {
        self._send_to(data, addr, timeout?.to_nanoseconds() ?? 0n)
    }

    //baml:effects Net
    //rust:async
    rust function _send_to(self, data: uint8array, addr: string, timeout_nanos: bigint) -> int
        throws root.errors.Io | root.errors.Timeout

    function recv_from(self, timeout: root.time.Duration? = null) -> Datagram
        throws root.errors.Io | root.errors.Timeout
    {
        self._recv_from(timeout?.to_nanoseconds() ?? 0n)
    }

    //baml:effects Net
    //rust:async
    rust function _recv_from(self, timeout_nanos: bigint) -> Datagram
        throws root.errors.Io | root.errors.Timeout

    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws root.errors.Io
}

class Datagram {
    data: uint8array,
    addr: string,
}
