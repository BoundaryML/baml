class Request {
    method: string,
    url: string,
    headers: map<string, string>,
    body: string,
    timeout: root.time.Duration?,
    connect_timeout: root.time.Duration?,

    function from_url(url: string | root.url.Url) -> Request throws never {
        let raw_url = _url_as_str(url);
        Request {
            method: "",
            url: raw_url,
            headers: {},
            body: "",
            timeout: null,
            connect_timeout: null,
        }
    }

    function set_method(self, method: string) -> Request throws never {
        self.method = method;
        self
    }

    function set_headers(self, headers: map<string, string>) -> Request throws never {
        self.headers = headers;
        self
    }

    function set_body(self, body: string) -> Request throws never {
        self.body = body;
        self
    }

    function set_timeout(self, timeout: root.time.Duration?) -> Request throws never {
        self.timeout = timeout;
        self
    }

    function set_connect_timeout(self, connect_timeout: root.time.Duration?) -> Request
        throws never
    {
        self.connect_timeout = connect_timeout;
        self
    }
}

class ServerRequest {
    method: string,
    url: string,
    headers: map<string, string>,
    body: string,
}

class Response {
    status_code: int,
    headers: map<string, string>,
    url: string,
    _body: _ResponseBody,

    function text(self) -> string throws root.errors.Io | root.errors.Timeout {
        self._body.text()
    }

    function bytes(self) -> uint8array throws root.errors.Io | root.errors.Timeout {
        self._body.bytes()
    }

    function ok(self) -> bool {
        self.status_code >= 200 && self.status_code < 300
    }

    //baml:effects none
    //rust:async
    rust "std_http" function new(
        status_code: int,
        headers: map<string, string>,
        body: uint8array,
    ) -> Response throws never

    //baml:effects Net
    //rust:async
    rust "std_http" function new_streaming(
        status_code: int,
        headers: map<string, string>,
    ) -> Response throws never

    function write(self, data: uint8array) -> null throws root.errors.Io {
        self._body.write(data)
    }

    function end(self) -> null throws root.errors.Io {
        self._body.end()
    }
}

rust "std_http" class _ResponseBody {
    //baml:effects Net
    //rust:async
    rust function text(self) -> string throws root.errors.Io | root.errors.Timeout

    //baml:effects Net
    //rust:async
    rust function bytes(self) -> uint8array throws root.errors.Io | root.errors.Timeout

    //baml:effects Net
    //rust:async
    rust function write(self, data: uint8array) -> null throws root.errors.Io

    //baml:effects Net
    //rust:async
    rust function end(self) -> null throws root.errors.Io
}

class SseStream {
    url: string,
    status_code: int,
    headers: map<string, string>,
    _state: _SseState,

    function next(self) -> string? throws root.errors.Io | root.errors.Timeout {
        self._state.next()
    }

    function close(self) -> null throws never {
        self._state.close()
    }
}

rust "std_http" class _SseState {
    //baml:effects Net
    //rust:async
    rust function next(self) -> string? throws root.errors.Io | root.errors.Timeout

    //baml:effects Net
    //rust:async
    rust function close(self) -> null throws never
}

function _timeout_nanos(timeout: root.time.Duration?, default: root.time.Duration) -> bigint
    throws never
{
    (timeout ?? default).to_nanoseconds()
}

function _default_timeout() -> root.time.Duration throws never {
    root.time.Duration.from_seconds(300)
}

function _default_connect_timeout() -> root.time.Duration throws never {
    root.time.Duration.from_seconds(10)
}

//baml:dispatches none
//baml:trust_me_bro
function _render_url_single(url: string | root.url.Url) -> string throws never {
    `
        let _2: unknown[];
        bb0: {
            _2 = array { copy _1 };
            _0 = do_not_use_heap_call array_join(copy _2, const "") -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

function _url_as_str(url: string | root.url.Url) -> string throws never {
    match (url) {
        let s: string => s,
        _ => _render_url_single(url),
    }
}

function fetch(url: string | root.url.Url, timeout: root.time.Duration? = null) -> Response
    throws root.errors.Io | root.errors.Timeout
{
    let raw_url = _url_as_str(url);
    _fetch(
        raw_url,
        _timeout_nanos(timeout, _default_timeout()),
        _default_connect_timeout().to_nanoseconds(),
    )
}

//baml:effects Net
//rust:async
rust "std_http" function _fetch(
    url: string,
    timeout_nanos: bigint,
    connect_timeout_nanos: bigint,
) -> Response throws root.errors.Io | root.errors.Timeout

function send(request: Request, timeout: root.time.Duration? = null) -> Response
    throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
{
    _send(
        request,
        _timeout_nanos(timeout ?? request.timeout, _default_timeout()),
        _timeout_nanos(request.connect_timeout, _default_connect_timeout()),
    )
}

//baml:effects Net
//rust:async
rust "std_http" function _send(
    request: Request,
    timeout_nanos: bigint,
    connect_timeout_nanos: bigint,
) -> Response throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

function send_sse(request: Request, timeout: root.time.Duration? = null) -> SseStream
    throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
{
    _send_sse(
        request,
        _timeout_nanos(timeout ?? request.timeout, _default_timeout()),
        _timeout_nanos(request.connect_timeout, _default_connect_timeout()),
    )
}

//baml:effects Net
//rust:async
rust "std_http" function _send_sse(
    request: Request,
    timeout_nanos: bigint,
    connect_timeout_nanos: bigint,
) -> SseStream throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
