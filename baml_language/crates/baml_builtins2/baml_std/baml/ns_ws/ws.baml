// Minimal WebSocket client surface for realtime providers.

/// A WebSocket connection.
rust "std_ws" class WebSocket {
    /// Send one frame: a `string` becomes a text frame, a `uint8array` a
    /// binary one.
    ///
    /// # Throws
    ///
    /// - `baml.errors.Io` if the connection is already closed, or the send
    ///   fails.
    //baml:effects Net
    //rust:async
    rust function send(self, data: string | uint8array) -> void throws root.errors.Io

    /// Block until the next frame arrives.
    ///
    /// A text frame is a `string` and a binary frame a `uint8array`. Pings are
    /// answered here automatically, and neither ping nor pong frames surface.
    /// Once the connection ends — closed by either party, or dropped — this
    /// returns the same `CloseEvent` on every call, so a receive loop
    /// terminates on the first one rather than blocking forever.
    ///
    /// # Throws
    ///
    /// - `baml.errors.Io` if the connection fails while receiving.
    //baml:effects Net
    //rust:async
    rust function next(self) -> string | uint8array | CloseEvent throws root.errors.Io

    /// Begin the closing handshake, sending `code` and `reason` to the peer.
    ///
    /// This returns as soon as the close frame is queued. The connection ends
    /// when the peer echoes it, which `next` reports as a `CloseEvent`.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `code` is not one an endpoint may
    ///   send (RFC 6455: 1000-1003, 1007-1013, 3000-3999, 4000-4999; not the
    ///   undefined codes or the inferred-only 1004/1005/1006/1015), or if
    ///   `reason` exceeds 123 bytes, the most a close frame can carry.
    //baml:effects Net
    //rust:async
    rust function close(self, code: int, reason: string) -> void throws root.errors.InvalidArgument
}

/// How a connection ended, as reported by `WebSocket.next`. Mirrors the
/// browser's [`CloseEvent`](https://developer.mozilla.org/en-US/docs/Web/API/CloseEvent).
class CloseEvent {
    /// The RFC 6455 status code. Two are synthesized rather than received:
    /// `1005` when the peer's close frame carried no code, and `1006` when the
    /// connection dropped with no closing handshake at all.
    code: int,
    /// The peer's reason, or `""` if it gave none.
    reason: string,
}

/// (internal) Renders `string | baml.url.Url` to its canonical string via
/// `array_join([url], "")` (which dispatches `baml.ToString`) without
/// referencing `baml.url.Url` in MIR instructions. Its parameter type is
/// restricted to `string | root.url.Url`, so `//baml:dispatches none` is sound
/// at this function's own boundary (both `string` and `baml.url.Url` have pure
/// `ToString` implementations).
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

/// Open a WebSocket connection with additional request headers.
///
/// # Throws
///
/// - `baml.errors.Io` if the connection or the opening handshake fails.
/// - `baml.errors.Timeout` if neither completes within `timeout`.
function connect(
    url: string | root.url.Url,
    headers: map<string, string>,
    timeout: root.time.Duration = root.time.Duration.from_seconds(30),
) -> WebSocket throws root.errors.Io | root.errors.Timeout {
    let raw_url = match (url) {
        let s: string => s,
        _ => _render_url_single(url),
    };
    _connect(raw_url, headers, timeout.to_nanoseconds())
}

//baml:effects Net
//rust:async
rust "std_ws" function _connect(
    url: string,
    headers: map<string, string>,
    timeout_nanos: bigint,
) -> WebSocket throws root.errors.Io | root.errors.Timeout
