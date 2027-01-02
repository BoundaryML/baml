// Part 2 capture_wire regressions (spec tests 8 and 9), driven against the
// mock provider servers in ../llm_mock:
//
//   * test 8 — with the flag off, `http_request`, `http_response.body` and
//     `sse_responses` are null while status/headers/timing are still real;
//     with it on, both bodies appear and credential-bearing query params in
//     the request URL are redacted (`key=abc` -> `key=REDACTED`);
//   * test 9 — the streaming settle record carries `ttft` and the open
//     status/headers, and `sse_responses` only under capture_wire.
//
// Per the llm_mock README every case body is a top-level `function` and
// the `test` block only asserts (test-block locals are boxed by the VM).

function WireEcho_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "WireEcho",
        target_function: WireEcho,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
            Reply with exactly one word.
            ${question}
        `,
    }
}

function WireEcho(
    question: string,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    WireEcho_spec(question = question).call(client = own client, on_event = own on_event)
}

// The listener drops the one ModelCall it sees here; a class instance so the
// lambda mutates shared state.
class WireCallBox {
    call: baml.sync.Mutex<ai.events.ModelCall?>,

    implements baml.Clone {}

    function new() -> WireCallBox {
        WireCallBox {
            call: baml.sync.Mutex.new<ai.events.ModelCall?>(null),
        }
    }

    function set(self, own c: ai.events.ModelCall) -> void {
        self.call.with((slot) -> |own c| {
            slot = c;
        })
    }

    function take(self) -> ai.events.ModelCall? {
        self.call.with((slot) -> { slot.clone() })
    }
}

// ─── test 8: capture_wire gating on the unary path ───────────────────────────

function _wire_unary_run(capture: bool) -> string {
    own canned = `{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"pong"}]}],"usage":{"input_tokens":3,"output_tokens":1}}`;
    root.llm_mock.mock_json_serve(
        [root.llm_mock.MockResponse.ok(canned)],
        (mock: root.llm_mock.MockJsonServer) -> {
            own box = WireCallBox.new();
            own box_hook = box.clone();
            own cb = (e: ai.events.Event) -> void |own box_hook| {
                if borrow c: ai.events.ModelCall = e {
                    box_hook.set(c.clone());
                };
            };
            own cl = openai.ResponsesClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
                query_params = { "key": "abc" },
                capture_wire = capture,
            );
            own value = WireEcho("Say pong.", client = own cl, on_event = own cb);
            own call = box.take() ?? baml.sys.panic("no ModelCall was delivered");
            borrow resp = call.http_response ?? baml.sys.panic("no http_response on the record");
            own req_state = match (call.http_request) {
                borrow req: baml.http.Request => {
                    // Redaction scrubs the query-param value but keeps the rest
                    // of the URL; the request body rides along verbatim.
                    own redacted = req.url.includes("key=REDACTED") && !req.url.includes("abc");
                    own body_kept = req.body.includes("gpt-4o-mini");
                    `req=${if (redacted) { "redacted" } else { req.url }},${if (body_kept) { "body" } else { "no-body" }}`
                },
                null => "req=null",
            };
            [
                value,
                req_state,
                `status=${resp.status}`,
                match (resp.body) {
                    borrow text: string => if (text.includes("pong")) {
                        "respbody=set"
                    } else {
                        "respbody=wrong"
                    },
                    null => "respbody=null",
                },
                if (call.sse_responses == null) {
                    "sse=null"
                } else {
                    "sse=set"
                },
                if (resp.headers.get("content-type") == null) {
                    "hdr=missing"
                } else {
                    "hdr=set"
                },
                if (call.timing.duration == null) {
                    "dur=null"
                } else {
                    "dur=set"
                },
            ]
            .join("|")
        },
    )
}

test "wire_capture_off_unary" {
    assert.equal(
        _wire_unary_run(false),
        "pong|req=null|status=200|respbody=null|sse=null|hdr=set|dur=set",
    )
}

test "wire_capture_on_unary" {
    assert.equal(
        _wire_unary_run(true),
        "pong|req=redacted,body|status=200|respbody=set|sse=null|hdr=set|dur=set",
    )
}

// ─── test 9: the streaming settle record ─────────────────────────────────────

function _wire_stream_run(capture: bool) -> string {
    own completed = `{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"pong"}]}],"usage":{"input_tokens":3,"output_tokens":1}}}`;
    root.llm_mock.mock_sse_serve(
        [
            root.llm_mock.sse_data(
                `{"type":"response.output_text.delta","item_id":"msg_1","delta":"po"}`,
            ),
            root.llm_mock.sse_data(
                `{"type":"response.output_text.delta","item_id":"msg_1","delta":"ng"}`,
            ),
            root.llm_mock.sse_data(completed),
        ],
        (mock: root.llm_mock.MockSseServer) -> {
            own box = WireCallBox.new();
            own box_hook = box.clone();
            own cb = (e: ai.events.Event) -> void |own box_hook| {
                if borrow c: ai.events.ModelCall = e {
                    box_hook.set(c.clone());
                };
            };
            own cl = openai.ResponsesClient.new(
                model = "gpt-4o-mini",
                api_key = "test-key",
                base_url = mock.base_url(),
                capture_wire = capture,
            );
            own stream = ai.stream
                .from_spec<string>(WireEcho_spec("Say pong."), client = cl, on_event = own cb);
            own value = stream.final();
            own call = box.take() ?? baml.sys.panic("settle delivered no ModelCall");
            borrow resp =
                call.http_response ?? baml.sys.panic("no http_response on the stream record");
            own sse_state = match (call.sse_responses) {
                borrow records: ai.events.SseEventRecord[] => {
                    if (records.length() > 0) {
                        "sse=set"
                    } else {
                        "sse=empty"
                    }
                },
                null => "sse=null",
            };
            [
                value,
                if (call.timing.ttft == null) {
                    "ttft=null"
                } else {
                    "ttft=set"
                },
                if (call.timing.duration == null) {
                    "dur=null"
                } else {
                    "dur=set"
                },
                `status=${resp.status}`,
                `ct=${resp.headers.get("content-type") ?? "missing"}`,
                sse_state,
            ]
            .join("|")
        },
    )
}

test "wire_capture_on_stream" {
    assert.equal(
        _wire_stream_run(true),
        "pong|ttft=set|dur=set|status=200|ct=text/event-stream|sse=set",
    )
}

test "wire_capture_off_stream" {
    assert.equal(
        _wire_stream_run(false),
        "pong|ttft=set|dur=set|status=200|ct=text/event-stream|sse=null",
    )
}
