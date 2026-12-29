// Shared mock-provider helpers for the native LLM clients (openai / anthropic /
// google / …). Every per-provider test namespace drives its client against one
// of these instead of a real endpoint, so the whole suite stays offline.
//
// Two servers, both pure BAML on top of `baml.http.Server` (the pattern is
// proven in http_server/http_server.baml and in
// sdk_tests/fixtures/llm_functions/baml_src/replay/replay_server.baml):
//
//   * `mock_json_serve(responses, body)` — answers every request with a canned
//     JSON body and records what the client actually sent, so a test can assert
//     on the wire request (`mock.last_request().json()` + `baml.json.path<T>`).
//   * `mock_sse_serve(events, body)` — replays a canned SSE event list, one
//     event per socket write with a real inter-event delay, so a streaming
//     client sees genuine partials. A single buffered write is delivered in one
//     socket read and masks host-driven streaming bugs — see the long comment at
//     replay/replay_server.baml:21-28.
//
// Both are path- and method-agnostic: one server answers `/responses`,
// `/v1/messages`, `/v1beta/models/x:generateContent`, … so the same helper works
// for every provider.
//
// Cross-namespace use is `root.`-absolute:
//
//   root.llm_mock.mock_json_serve([root.llm_mock.MockResponse.ok(body)], (mock) -> { … })
//
// Authoring rule for consumers: test-block locals are boxed by the VM, so each
// case must be a top-level `function` with a thin `test` block asserting on its
// return value (same rule as http_server/http_server.baml:3-5). See
// llm_mock/README.md for the full recipe.

// ─── captured request ────────────────────────────────────────────────────────

// One request exactly as the mock server received it. `url` is origin-form
// ("/v1/messages?key=abc" — the authority lives in the `host` header) and header
// names are lowercased by the HTTP layer.
class MockRequest {
    method: string,
    url: string,
    headers: map<string, string>,
    body: string,

    // The request body parsed as JSON, for `baml.json.path<T>(req.json(), ".model")`.
    // Throws `baml.json.ParseError` if the client did not send JSON.
    function json(self) -> json {
        baml.json.parse(self.body)
    }

    // A request header by name (case-insensitive), or null.
    function header(self, name: string) -> string? {
        self.headers.get(name.to_lower_case())
    }

    // The path portion of `url`, without the query string.
    function path(self) -> string {
        self.url.split("?").at(0) ?? self.url
    }

    // The query string, without the leading "?", or null when there was none.
    function query(self) -> string? {
        self.url.split("?").at(1)
    }
}

// ─── canned response ─────────────────────────────────────────────────────────

// A canned HTTP response for the JSON mock. `headers` is merged over the default
// `content-type: application/json`.
class MockResponse {
    status: int,
    body: string,
    headers: map<string, string>,

    // 200 + JSON body — the common case.
    function ok(body: string) -> MockResponse {
        MockResponse { status: 200, body: body, headers: { } }
    }

    // A provider error response (4xx/5xx) with a JSON body — for error-taxonomy
    // and retry tests.
    function error(status: int, body: string) -> MockResponse {
        MockResponse { status: status, body: body, headers: { } }
    }

    // Same as `ok`, plus extra response headers (rate-limit headers, request ids).
    function with_headers(status: int, body: string, headers: map<string, string>) -> MockResponse {
        MockResponse { status: status, body: body, headers: headers.clone() }
    }
}

class MockRequestLog {
    _items: baml.sync.Mutex<MockRequest[]>,

    function new() -> MockRequestLog {
        MockRequestLog { _items: baml.sync.Mutex.new([]) }
    }

    function push(self, move item: MockRequest) -> int {
        self._items.with((mut items: MockRequest[]) -> int {
            items.push(move item)
        })
    }

    function length(self) -> int {
        self._items.with((mut items: MockRequest[]) -> int {
            items.length()
        })
    }

    function at(self, index: int) -> MockRequest? {
        self._items.with((mut items: MockRequest[]) -> MockRequest? {
            items.at(index).clone()
        })
    }
}

// `content-type` first, then the caller's headers (which may override it).
function _merged_headers(content_type: string, extra: map<string, string>) -> map<string, string> {
    let out: map<string, string> = { "content-type": content_type };
    for (let k in extra.keys()) {
        let _ = out.set(k, extra.get(k) ?? "");
    }
    out
}

// ─── JSON mock ───────────────────────────────────────────────────────────────

// A non-streaming fake provider. `responses` are answered in order; once they
// run out the last one repeats, so a single canned response covers any number of
// requests (an agent loop can therefore be scripted turn-by-turn).
class MockJsonServer {
    server: baml.http.Server,
    responses: MockResponse[],
    response_delay_ms: int,
    // Every request the client sent, in order. Appended by `handle`; readable
    // from the test after the call.
    requests: MockRequestLog,

    // Hand this to the client under test: `.new(base_url = mock.base_url())`.
    function base_url(self) -> string {
        "http://" + self.server.addr()
    }

    function request_count(self) -> int {
        self.requests.length()
    }

    // The most recent captured request. Panics when the client never called —
    // which is the assertion you wanted anyway.
    function last_request(self) -> MockRequest {
        self.requests.at(self.requests.length() - 1)
            ?? baml.sys.panic("mock_json_serve: no request was captured")
    }

    function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
        let _ = self.requests.push(MockRequest {
            method: req.method,
            url: req.url,
            headers: req.headers.clone(),
            body: req.body,
        });
        // 0-based index of this request, clamped to the last canned response.
        let taken = self.requests.length() - 1;
        let idx = if (taken < self.responses.length()) {
            taken
        } else {
            self.responses.length() - 1
        };
        if let canned: MockResponse = self.responses.at(idx) {
            let headers = root.llm_mock._merged_headers("application/json", canned.headers);
            if (self.response_delay_ms > 0) {
                let response = baml.http.Response.new_streaming(canned.status, headers);
                let delay = baml.time.Duration.from_milliseconds(self.response_delay_ms);
                let body = canned.body;
                spawn {
                    baml.sys.sleep(delay);
                    // The delayed write races the client: a request-timeout
                    // test hangs up before `delay` elapses, and if teardown
                    // loses the race to cancel this task, writing into the
                    // closed stream throws the hangup `Io` — the outcome the
                    // test arranged, not a mock failure. Any OTHER I/O error
                    // is a real mock failure and still propagates as an
                    // unhandled spawn error (same filter as
                    // `MockSseServer.handle`).
                    {
                        response.write(body.to_utf8());
                        response.end();
                        null
                    } catch (e) {
                        baml.errors.Io => {
                            if (e.message == "streaming response could not be written: the client has hung up") {
                                null
                            } else {
                                throw e
                            }
                        }
                    };
                    null
                };
                response
            } else {
                baml.http.Response.new(canned.status, headers, canned.body.to_utf8())
            }
        } else {
            // `responses` was empty. Answer with a 500 whose body names the bug
            // rather than throwing out of a handler that must not throw.
            baml.http.Response.new(
                500,
                { "content-type": "application/json" },
                `{"error":{"message":"mock_json_serve: no canned response configured"}}`.to_utf8(),
            )
        }
    }
}

// Runs `body` against a JSON mock server and tears the server down on the way
// out (the `defer` also fires when `body` throws, so a failing assertion never
// leaks a serve task). The closure receives the live server, so it can read
// `base_url()` before the call and `requests` after it.
function mock_json_serve<T, E>(
    responses: MockResponse[],
    body: (mock: MockJsonServer) -> T throws E,
    response_delay_ms: int = 0,
) -> T throws E | baml.errors.Io {
    let mock = MockJsonServer {
        server: baml.http.Server.bind("127.0.0.1:0"),
        responses: responses.clone(),
        response_delay_ms: response_delay_ms,
        requests: MockRequestLog.new(),
    };
    let task = spawn { mock.server.serve(mock.handle) };
    defer { task.cancel(); }
    body(mock)
}

// ─── SSE mock ────────────────────────────────────────────────────────────────

// A streaming fake provider. `events` are SSE event texts WITHOUT the trailing
// blank line, e.g. "event: message_start\ndata: {…}" or just "data: {…}"; the
// blank-line delimiter is appended per event. `frames`, when set, replaces
// `events` with raw binary chunks (AWS event-stream frames; see
// `mock_eventstream_serve`), served under `content_type`.
class MockSseServer {
    server: baml.http.Server,
    events: string[],
    frames: uint8array[],
    content_type: string,
    first_event_delay: baml.time.Duration,
    // Gap between event writes. `write` backpressures until the previous chunk
    // is on the wire, and the sleep keeps events in separate socket reads.
    chunk_delay: baml.time.Duration,
    requests: MockRequestLog,

    function base_url(self) -> string {
        "http://" + self.server.addr()
    }

    function request_count(self) -> int {
        self.requests.length()
    }

    function last_request(self) -> MockRequest {
        self.requests.at(self.requests.length() - 1)
            ?? baml.sys.panic("mock_sse_serve: no request was captured")
    }

    function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
        let _ = self.requests.push(MockRequest {
            method: req.method,
            url: req.url,
            headers: req.headers.clone(),
            body: req.body,
        });
        let resp = baml.http.Response.new_streaming(200, { "content-type": self.content_type });
        let chunks: uint8array[] = self.frames.clone();
        if (chunks.length() == 0) {
            for (let event in self.events) {
                if (event.length() > 0) {
                    chunks.push((event + "\n\n").to_utf8());
                }
            }
        }
        let delay = self.chunk_delay;
        let first_event_delay = self.first_event_delay;
        // The writes run in a `spawn` because hyper only reads the response body
        // after the handler returns (see `Response.new_streaming`).
        spawn {
            baml.sys.sleep(first_event_delay);
            for (let chunk in chunks) {
                if (chunk.length() > 0) {
                    resp.write(chunk) catch (e) {
                        // A request-timeout test intentionally drops the client
                        // while this producer is still replaying later events.
                        baml.errors.Io => {
                            if (e.message == "streaming response could not be written: the client has hung up") {
                                break;
                            }
                            throw e
                        },
                    };
                    baml.sys.sleep(delay);
                }
            }
            resp.end();
            null
        };
        resp
    }
}

// Runs `body` against an SSE mock server and tears it down afterwards.
// `chunk_delay_ms` is the inter-event gap; keep it non-zero so partials really
// cross the FFI boundary.
function mock_sse_serve<T, E>(
    events: string[],
    body: (mock: MockSseServer) -> T throws E,
    chunk_delay_ms: int = 10,
    first_event_delay_ms: int = 0,
) -> T throws E | baml.errors.Io {
    let mock = MockSseServer {
        server: baml.http.Server.bind("127.0.0.1:0"),
        events: events.clone(),
        frames: [],
        content_type: "text/event-stream",
        first_event_delay: baml.time.Duration.from_milliseconds(first_event_delay_ms),
        chunk_delay: baml.time.Duration.from_milliseconds(chunk_delay_ms),
        requests: MockRequestLog.new(),
    };
    let task = spawn { mock.server.serve(mock.handle) };
    defer { task.cancel(); }
    body(mock)
}

// Runs `body` against a mock serving binary AWS event-stream `frames`
// (Bedrock ConverseStream), one frame per write. Build frames with
// `eventstream_event` / `eventstream_exception`.
function mock_eventstream_serve<T, E>(
    frames: uint8array[],
    body: (mock: MockSseServer) -> T throws E,
    chunk_delay_ms: int = 10,
) -> T throws E | baml.errors.Io {
    let mock = MockSseServer {
        server: baml.http.Server.bind("127.0.0.1:0"),
        events: [],
        frames: frames.clone(),
        content_type: "application/vnd.amazon.eventstream",
        first_event_delay: baml.time.Duration.from_milliseconds(0),
        chunk_delay: baml.time.Duration.from_milliseconds(chunk_delay_ms),
        requests: MockRequestLog.new(),
    };
    let task = spawn { mock.server.serve(mock.handle) };
    defer { task.cancel(); }
    body(mock)
}

// ─── AWS event-stream frame construction ─────────────────────────────────────
//
// total_len u32 | headers_len u32 | prelude_crc u32 | headers | payload |
// message_crc u32, big-endian, CRC32 (IEEE). Headers here are all strings
// (value type 7: u16 length + UTF-8).

function _crc32(bytes: int[]) -> int {
    let crc = 0xFFFFFFFF;
    for (let b in bytes) {
        crc = crc ^ b;
        let i = 0;
        while (i < 8) {
            if ((crc & 1) == 1) {
                crc = (crc >> 1) ^ 0xEDB88320;
            } else {
                crc = crc >> 1;
            }
            i += 1;
        }
    }
    crc ^ 0xFFFFFFFF
}

function _be(value: int, width: int) -> int[] {
    let out: int[] = [];
    let shift = (width - 1) * 8;
    while (shift >= 0) {
        out.push((value >> shift) & 0xFF);
        shift -= 8;
    }
    out
}

// One frame with the given string headers, in order.
function eventstream_frame(header_names: string[], header_values: string[], payload: string) -> uint8array {
    let headers: int[] = [];
    let i = 0;
    while (i < header_names.length()) {
        let name = header_names.at(i) ?? "";
        let value = (header_values.at(i) ?? "").to_utf8().to_array();
        headers = headers.concat([name.length()]).concat(name.to_utf8().to_array());
        headers = headers.concat([7]).concat(_be(value.length(), 2)).concat(value);
        i += 1;
    }
    let body = payload.to_utf8().to_array();
    let prelude = _be(16 + headers.length() + body.length(), 4).concat(_be(headers.length(), 4));
    let message = prelude.concat(_be(_crc32(prelude), 4)).concat(headers).concat(body);
    uint8array.from_array(message.concat(_be(_crc32(message), 4)))
}

// A ConverseStream event frame, e.g. ("contentBlockDelta", `{"delta":{"text":"Hi"}}`).
function eventstream_event(event_type: string, payload: string) -> uint8array {
    eventstream_frame(
        [":event-type", ":content-type", ":message-type"],
        [event_type, "application/json", "event"],
        payload,
    )
}

// A modeled ConverseStream exception frame, e.g. ("throttlingException", "slow down").
function eventstream_exception(exception_type: string, message: string) -> uint8array {
    eventstream_frame(
        [":exception-type", ":content-type", ":message-type"],
        [exception_type, "application/json", "exception"],
        baml.json.stringify({ "message": message }),
    )
}

// ─── SSE event construction ──────────────────────────────────────────────────

// One `data:`-only event (OpenAI Responses / chat-completions style).
function sse_data(data: string) -> string {
    "data: " + data
}

// One named event (Anthropic style: an `event:` line plus a `data:` line).
function sse_event(name: string, data: string) -> string {
    "event: " + name + "\ndata: " + data
}

// Splits a *recorded* SSE body ("…\n\n…\n\n") into the event list the SSE mock
// expects, dropping the trailing empty element.
function sse_events(body: string) -> string[] {
    body.split("\n\n").filter((e) -> { e.trim().length() > 0 })
}

// ─── self-tests: the helpers themselves ──────────────────────────────────────

// The JSON mock answers with the canned body and captures method, path, query,
// headers and the JSON body of what the client sent.
function mock_json_captures_request() -> string {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(`{"ok":true}`)],
        (mock: MockJsonServer) -> {
            let resp = baml.http.send(baml.http.Request {
                method: "POST",
                url: mock.base_url() + "/v1/responses?key=abc",
                headers: { "authorization": "Bearer test-key" },
                body: `{"model":"gpt-4o-mini","stream":false}`,
            });
            let sent = mock.last_request();
            [
                resp.text(),
                sent.method,
                sent.path(),
                sent.query() ?? "",
                sent.header("Authorization") ?? "",
                baml.json.path<string>(sent.json(), ".model"),
                mock.request_count().to_string(),
            ].join("|")
        },
    )
}

test "mock_json_captures_request" {
    assert.equal(
        mock_json_captures_request(),
        "{\"ok\":true}|POST|/v1/responses|key=abc|Bearer test-key|gpt-4o-mini|1",
    )
}

// Canned responses are consumed in order and the last one repeats, so an agent
// loop can be scripted turn-by-turn.
function mock_json_replays_in_order() -> string {
    root.llm_mock.mock_json_serve(
        [
            root.llm_mock.MockResponse.ok(`{"n":1}`),
            root.llm_mock.MockResponse.ok(`{"n":2}`),
        ],
        (mock: MockJsonServer) -> {
            let first = baml.http.fetch(mock.base_url() + "/a").text();
            let second = baml.http.fetch(mock.base_url() + "/b").text();
            let third = baml.http.fetch(mock.base_url() + "/c").text();
            [first, second, third, mock.request_count().to_string()].join("|")
        },
    )
}

test "mock_json_replays_in_order" {
    assert.equal(
        mock_json_replays_in_order(),
        "{\"n\":1}|{\"n\":2}|{\"n\":2}|3",
    )
}

// A canned error status reaches the client verbatim — the entry point for
// error-taxonomy tests.
function mock_json_serves_error_status() -> int {
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.error(429, `{"error":{"message":"slow down"}}`)],
        (mock: MockJsonServer) -> {
            baml.http.fetch(mock.base_url() + "/v1/messages").status_code
        },
    )
}

test "mock_json_serves_error_status" {
    assert.equal(mock_json_serves_error_status(), 429)
}

// The SSE mock streams the canned events; `SseStream.next()` returns a JSON
// array string of `{"event","data","id"}` objects per batch (see
// streaming_sse_primitives/streaming_sse_primitives.baml:9-11), so the test
// concatenates the batches and asserts on the payloads.
function mock_sse_streams_events() -> string {
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_event("message_start", `{"type":"message_start"}`),
            root.llm_mock.sse_data(`{"type":"response.output_text.delta","delta":"hi"}`),
        ],
        (mock: MockSseServer) -> {
            let stream = baml.http.send_sse(baml.http.Request {
                method: "POST",
                url: mock.base_url() + "/v1/messages",
                headers: { },
                body: `{"stream":true}`,
            });
            let seen: string[] = [];
            while (true) {
                if let batch: string = stream.next() {
                    let _ = seen.push(batch);
                } else {
                    break;
                }
            }
            stream.close();
            seen.join("")
        },
    )
}

test "mock_sse_streams_events" {
    let got = mock_sse_streams_events();
    assert.contains(got, "\"event\":\"message_start\"");
    assert.contains(got, "response.output_text.delta")
}

// `sse_events` turns a recorded body back into the event list, so a checked-in
// recording round-trips through the mock.
function mock_sse_events_roundtrip() -> string {
    let recorded = "event: a\ndata: 1\n\nevent: b\ndata: 2\n\n";
    root.llm_mock.sse_events(recorded).join(" / ")
}

test "mock_sse_events_roundtrip" {
    assert.equal(mock_sse_events_roundtrip(), "event: a\ndata: 1 / event: b\ndata: 2")
}

// ─── shared journal fixture: media in tool results and user turns ────────────

/// The seed for every client's Accept / Degrade / Reject test: one assistant
/// turn issuing two tool calls, a text-only result for the first (`call_text`,
/// tool `lookup`), a result carrying text plus `media` for the second
/// (`call_media`, tool `capture`), then a user turn carrying text plus the
/// same `media`. Each client test asserts where the media landed on the wire
/// and that the text-only result kept its plain-string shape.
function media_journal(requested_model: string, media: image | audio | video | pdf) -> ai.Journal {
    let args: map<string, unknown> = {};
    ai.Journal {
        log: [
            ai.events.AssistantMessage {
                content: [
                    ai.content.ToolUse { id: "call_text", name: "lookup", args: args.clone() },
                    ai.content.ToolUse { id: "call_media", name: "capture", args: args },
                ],
                requested_model: requested_model,
            },
            ai.events.ToolCompleted.new("call_text", "sunny in SF"),
            ai.events.ToolCompleted.of("call_media", ["captured:", media]),
            ai.events.UserMessage.of(["Screenshot after the tool ran:", media]),
        ],
    }
}

/// Two results for one assistant turn where the media-only result comes
/// FIRST: a Degrade must still keep both results contiguous and attach the
/// media after the second one, and the media-only result must not lower to an
/// empty tool result.
function parallel_media_journal(requested_model: string, media: image | audio | video | pdf) -> ai.Journal {
    let args: map<string, unknown> = {};
    ai.Journal {
        log: [
            ai.events.AssistantMessage {
                content: [
                    ai.content.ToolUse { id: "call_media", name: "capture", args: args.clone() },
                    ai.content.ToolUse { id: "call_text", name: "lookup", args: args },
                ],
                requested_model: requested_model,
            },
            ai.events.ToolCompleted.of("call_media", [media]),
            ai.events.ToolCompleted.new("call_text", "sunny in SF"),
        ],
    }
}

/// The one-line note a Degrade moves media behind.
function degrade_note(tool: string) -> string {
    "attached from the result of tool `" + tool + "`"
}

function media_png() -> image {
    baml.media.Image.from_base64("SGVsbG8=", "image/png")
}

function media_mp3() -> audio {
    baml.media.Audio.from_base64("QUJD", "audio/mp3")
}
