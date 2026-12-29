// Layer 1: Raw SSE primitive tests — the HTTP SSE layer (`baml.http.send_sse`,
// `SseStream.next()`, `SseStream.close()`) directly, without the LLM accumulator
// or SAP parsing.
//
// By default (VM and native runs), the `testset` runner hosts a routed
// `baml.http.Server` (bound to "127.0.0.1:0") and tears it down after all
// nested tests complete. Hosts without socket binding (e.g. WebAssembly) pass
// `BAML_TEST_HTTP_BASE_URL` to run the exact same nested tests against an
// external loopback server.
//
// `sse.next()` returns a JSON array string of `{"event","data","id"}` objects
// (or null when the stream is done).
//
// A non-2xx status makes `send_sse` throw `baml.errors.Io` with message
// "SSE request failed with status {status}: {body}".

// Shape of one serialized SSE event as emitted by `sse.next()`.
class SseJsonEvent {
    event string
    data string
    id string?
}

class SseFixture {
    base_url: baml.sync.Mutex<string>

    function url(self) -> string throws never {
        self.base_url.with((mut u: string) -> string { u })
    }
}

function sse_routed_handler(req: baml.http.ServerRequest) -> baml.http.Response throws never {
    match (req.url) {
        "/sse/events" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            "event: message\ndata: hello\n\nevent: message\ndata: world\n\n".to_utf8(),
        ),
        "/sse/only-one" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            "event: message\ndata: only-one\n\n".to_utf8(),
        ),
        "/sse/hello" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            "event: message\ndata: hello\n\n".to_utf8(),
        ),
        "/sse/status/500" => baml.http.Response.new(500, { }, "Internal Server Error".to_utf8()),
        "/sse/post-body" => if (req.method == "POST" && req.body == "my-request-body") {
            baml.http.Response.new(200, { "content-type": "text/event-stream" }, "data: ok\n\n".to_utf8())
        } else {
            baml.http.Response.new(404, { }, "".to_utf8())
        },
        "/sse/auth" => if (req.headers.get("authorization") == "Bearer test-token-123") {
            baml.http.Response.new(200, { "content-type": "text/event-stream" }, "data: authed\n\n".to_utf8())
        } else {
            baml.http.Response.new(404, { }, "".to_utf8())
        },
        "/sse/empty" => baml.http.Response.new(200, { "content-type": "text/event-stream" }, "".to_utf8()),
        "/sse/fields" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            "id: 42\nevent: custom\ndata: payload\n\n".to_utf8(),
        ),
        "/sse/no-id" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            "data: no-id\n\n".to_utf8(),
        ),
        "/sse/status/403" => baml.http.Response.new(403, { }, "Forbidden".to_utf8()),
        "/sse/large" => baml.http.Response.new(
            200,
            { "content-type": "text/event-stream" },
            ("data: " + "x".repeat(50000) + "\n\n").to_utf8(),
        ),
        _ => baml.http.Response.new(404, { }, "unknown sse route".to_utf8()),
    }
}

function collect_sse_batches(sse: baml.http.SseStream) -> string {
    let out = "";
    while (true) {
        let batch = sse.next();
        match (batch) {
            let chunk: string => { out = out + chunk; },
            null => { break; },
        }
    }
    out
}

function sse_fixture_runner(fx: SseFixture) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport {
        let env_base = baml.env.get("BAML_TEST_HTTP_BASE_URL") catch (_) { _ => null };
        match (env_base) {
            let base: string => {
                fx.base_url.set(base);
                (testing.Sequential())(children)
            },
            null => {
                let server = baml.http.Server.bind("127.0.0.1:0") catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("bind sse fixture server: " + io.message)
                };
                let task = spawn { server.serve(sse_routed_handler) };
                defer { task.cancel() }
                fx.base_url.set("http://" + server.addr());
                (testing.Sequential())(children)
            },
        }
    }
}

testset "streaming_sse_primitives" {
    let fx = SseFixture { base_url: baml.sync.Mutex.new("") };

    testset "primitives" with sse_fixture_runner(fx) {
        // ─── fetch + next + close basics ─────────────────────────────────────

        test "sse_fetch_and_next_returns_events" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/events",
                headers: { },
                body: "",
            });
            let events = collect_sse_batches(sse);
            sse.close();
            if (events == "") { baml.sys.panic("expected SSE events"); }
            assert.contains(events, "\"data\":\"hello\"");
            assert.contains(events, "\"data\":\"world\"")
        }

        test "sse_next_returns_null_when_done" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/only-one",
                headers: { },
                body: "",
            });
            let first = sse.next();
            let second = sse.next();
            sse.close();
            if (first == null) { baml.sys.panic("expected first SSE batch"); }
            // Once the stream is exhausted, next() returns null.
            assert.is_true(second == null);
            // The first batch contains the only event.
            assert.contains(first, "\"data\":\"only-one\"")
        }

        test "sse_close_does_not_hang" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/hello",
                headers: { },
                body: "",
            });
            let events = sse.next();
            sse.close();
            assert.is_true(events != null)
        }

        // A 500 response makes send_sse throw a catchable Io whose message mentions
        // the status code.
        test "sse_fetch_error_on_bad_status" {
            let ok = {
                let _ = baml.http.send_sse(baml.http.Request {
                    method: "GET",
                    url: fx.url() + "/sse/status/500",
                    headers: { },
                    body: "",
                });
                baml.sys.panic("expected send_sse on a 500 response to throw")
            } catch (e) {
                let err: baml.errors.Io => {
                    assert.contains(err.message, "500");
                    true
                }
            };
            assert.is_true(ok)
        }

        // ─── HTTP behavior ───────────────────────────────────────────────────

        // The handler only serves the SSE body when the request arrives as a POST with
        // the exact body; anything else gets a 404, which makes send_sse throw.
        test "sse_post_with_body" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "POST",
                url: fx.url() + "/sse/post-body",
                headers: { },
                body: "my-request-body",
            });
            let events = sse.next();
            sse.close();
            if (events == null) { baml.sys.panic("expected SSE events for POST"); }
            assert.contains(events, "\"data\":\"ok\"")
        }

        // Custom request headers reach the wire; the handler 404s unless the
        // authorization header is present.
        test "sse_custom_headers" {
            let headers: map<string, string> = { };
            headers["authorization"] = "Bearer test-token-123";
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/auth",
                headers: headers,
                body: "",
            });
            let events = sse.next();
            sse.close();
            if (events == null) { baml.sys.panic("expected authed SSE events"); }
            assert.contains(events, "\"data\":\"authed\"")
        }

        // The very first next() on an empty stream is null.
        test "sse_empty_stream_returns_null" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/empty",
                headers: { },
                body: "",
            });
            let first = sse.next();
            sse.close();
            assert.is_true(first == null)
        }

        // close() drops the resource handle, so subsequent next() returns null.
        test "sse_next_after_close_returns_null" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/hello",
                headers: { },
                body: "",
            });
            let _ = sse.next();
            sse.close();
            let after_close = sse.next();
            assert.is_true(after_close == null)
        }

        // ─── JSON structure of the event batch ───────────────────────────────

        // next() yields a JSON array of objects with event, data, id fields.
        test "sse_event_fields_in_json" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/fields",
                headers: { },
                body: "",
            });
            let events = sse.next();
            sse.close();
            if (events == null) { baml.sys.panic("expected SSE event fields"); }
            let parsed: SseJsonEvent[] = baml.json.decode<SseJsonEvent[]>(events);
            assert.equal(parsed.length(), 1);
            assert.equal(parsed[0].event, "custom");
            assert.equal(parsed[0].data, "payload");
            assert.equal(parsed[0].id, "42")
        }

        test "sse_event_id_null_when_not_set" {
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/no-id",
                headers: { },
                body: "",
            });
            let events = sse.next();
            sse.close();
            if (events == null) { baml.sys.panic("expected SSE event without id"); }
            let parsed: SseJsonEvent[] = baml.json.decode<SseJsonEvent[]>(events);
            assert.equal(parsed.length(), 1);
            // id should be null when not set.
            assert.is_true(parsed[0].id == null)
        }

        // ─── 4xx error ───────────────────────────────────────────────────────

        test "sse_http_4xx_error" {
            let ok = {
                let _ = baml.http.send_sse(baml.http.Request {
                    method: "GET",
                    url: fx.url() + "/sse/status/403",
                    headers: { },
                    body: "",
                });
                baml.sys.panic("expected send_sse on a 403 response to throw")
            } catch (e) {
                let err: baml.errors.Io => {
                    assert.contains(err.message, "403");
                    true
                }
            };
            assert.is_true(ok)
        }

        // ─── large payload ───────────────────────────────────────────────────

        // A single 50KB data field round-trips intact.
        test "sse_large_event_payload" {
            let large_data = "x".repeat(50000);
            let sse = baml.http.send_sse(baml.http.Request {
                method: "GET",
                url: fx.url() + "/sse/large",
                headers: { },
                body: "",
            });
            let events = sse.next();
            sse.close();
            if (events == null) { baml.sys.panic("expected large SSE payload"); }
            assert.contains(events, large_data)
        }
    }
}
