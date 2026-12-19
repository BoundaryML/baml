class Server {
    _addr: string,
    _state: _ServerState,

    function addr(self) -> string throws never {
        self._addr
    }

    //baml:effects Net
    //rust:async
    rust "std_http" function bind(addr: string) -> Server throws root.errors.Io

    function serve(
        self,
        handler: (req: ServerRequest) -> Response throws never,
        websocket: (req: ServerRequest) -> Response | WsAccept throws never = reject_websocket,
        tls_config: TlsConfig? = null,
        allow_http1: bool = true,
        allow_http2: bool = true,
        max_body_size: int = 104857600,
        max_connections: int = 1024,
        header_read_timeout: root.time.Duration = root.time.Duration.from_seconds(30n),
    ) -> never throws root.errors.Io {
        Server._serve(
            self._state,
            handler,
            websocket,
            _run_websocket,
            tls_config?._keys,
            tls_config?.allow_tls1_2 ?? true,
            tls_config?._handshake_timeout_nanos ?? 0n,
            allow_http1,
            allow_http2,
            max_body_size,
            max_connections,
            header_read_timeout.to_nanoseconds(),
        )
    }

    //baml:effects Net
    //rust:async
    rust "std_http" function _serve(
        state: _ServerState,
        handler: (req: ServerRequest) -> Response throws never,
        websocket: (req: ServerRequest) -> Response | WsAccept throws never,
        run_websocket: (conn: _Upgraded, accept: WsAccept) -> void throws never,
        tls_keys: _TlsKeys?,
        allow_tls1_2: bool,
        tls_handshake_timeout_nanos: bigint,
        allow_http1: bool,
        allow_http2: bool,
        max_body_size: int,
        max_connections: int,
        header_read_timeout_nanos: bigint,
    ) -> never throws root.errors.Io
}

type WsAccept = (socket: root.ws.WebSocket) -> void throws never;

function _run_websocket(conn: _Upgraded, accept: WsAccept) -> void throws never {
    accept(root.ws._accept_upgraded(conn))
}

function reject_websocket(req: ServerRequest) -> Response throws never {
    Response.new(501, {}, "websocket upgrade is not supported".to_utf8())
}

class TlsConfig {
    allow_tls1_2: bool,
    _keys: _TlsKeys,
    _handshake_timeout_nanos: bigint,

    function new(
        cert_pem: uint8array,
        key_pem: uint8array,
        allow_tls1_2: bool = true,
        handshake_timeout: root.time.Duration = root.time.Duration.from_seconds(10n),
    ) -> TlsConfig throws root.errors.Io {
        TlsConfig._new(
            cert_pem,
            key_pem,
            allow_tls1_2,
            handshake_timeout.to_nanoseconds(),
        )
    }

    //baml:effects Net
    //rust:async
    rust "std_http" function _new(
        cert_pem: uint8array,
        key_pem: uint8array,
        allow_tls1_2: bool,
        handshake_timeout_nanos: bigint,
    ) -> TlsConfig throws root.errors.Io
}

rust "std_http" class _ServerState {}

rust "std_http" class _TlsKeys {}

rust "std_http" class _Upgraded {}
