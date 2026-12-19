rust "std_ws" class WebSocket {
    //baml:effects Net
    //rust:async
    rust function send(self, data: string | uint8array) -> void throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function next(self) -> string | uint8array | CloseEvent throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function close(self, code: int, reason: string) -> void throws root.errors.InvalidArgument
}

class CloseEvent {
    code: int,
    reason: string,
}

function connect(
    url: string | root.url.Url,
    headers: map<string, string>,
    timeout: root.time.Duration = root.time.Duration.from_seconds(30),
) -> WebSocket throws root.errors.Io | root.errors.Timeout {
    _connect(
        root.http._url_as_str(url),
        headers,
        timeout.to_nanoseconds(),
    )
}

//baml:effects Net
//rust:async
rust "std_ws" function _connect(
    url: string,
    headers: map<string, string>,
    timeout_nanos: bigint,
) -> WebSocket throws root.errors.Io | root.errors.Timeout

//baml:effects Net
//rust:async
rust "std_ws" function _accept_upgraded(conn: root.http._Upgraded) -> WebSocket
