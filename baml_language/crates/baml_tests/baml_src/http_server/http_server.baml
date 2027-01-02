// End-to-end `baml.http.Server` tests, converted from crates/baml_tests/tests/http.rs.
//
// Each case is a top-level `function` (to avoid the test-block local-boxing VM
// bug) plus a `test` block that asserts on its result. Every server binds
// "127.0.0.1:0"; the OS-assigned address is read directly from `server.addr()`
// (`bind` resolves the port synchronously, so there's no busy-wait and no bind
// race). The socket queues connections from bind time, so
// a client may connect before `serve` begins accepting.

// Round trip: a capturing closure handler echoes a captured local + the request
// body. Exercises `bind`, `serve`, the per-request `spawn_with_callable`, request
// / response marshaling, and `Response.new`.
function server_roundtrip() -> string {
    own greeting = "you said: ";
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(200, { "x-echo-method": req.method }, (greeting + req.body).to_utf8())
            })
        };
        own resp = baml.http.send(baml.http.Request {
            method: "POST",
            url: "http://" + server.addr() + "/echo",
            headers: { },
            body: "ping",
        });
        own body = resp.text();
        task.cancel();
        body
    }
}

test "server_roundtrip" {
    assert.equal(server_roundtrip(), "you said: ping")
}

// A non-2xx status set by the handler reaches the client verbatim.
function server_status_code() -> int {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(503, { }, "down".to_utf8())
            })
        };
        own resp = baml.http.fetch("http://" + server.addr() + "/");
        task.cancel();
        resp.status_code
    }
}

test "server_status_code" {
    assert.equal(server_status_code(), 503)
}

// Response headers set by the handler are sent on the wire and readable by the
// client (header names are lowercased by the HTTP layer).
function server_response_headers() -> string? {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(200, { "x-custom": "from-handler" }, "".to_utf8())
            })
        };
        own resp = baml.http.fetch("http://" + server.addr() + "/");
        task.cancel();
        own hdr: string? = resp.headers.get("x-custom");
        hdr
    }
}

test "server_response_headers" {
    assert.equal(server_response_headers(), "from-handler")
}

// Framing / hop-by-hop headers a handler sets (here a bogus `Content-Length` far
// larger than the body, plus `Connection`) must be stripped so hyper frames the
// real body — otherwise the response is corrupted (and hyper debug-asserts on the
// length mismatch, dropping the connection so the client would hang).
function server_strips_framing_headers() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(
                    200,
                    { "content-length": "99999", "connection": "close" },
                    "hello".to_utf8(),
                )
            })
        };
        own resp = baml.http.fetch("http://" + server.addr() + "/");
        own body = resp.text();
        task.cancel();
        body
    }
}

test "server_strips_framing_headers" {
    assert.equal(server_strips_framing_headers(), "hello")
}

// A request body larger than `max_body_size` is rejected with 413 before the
// handler runs, so the body can't be buffered unbounded.
function server_rejects_oversized_body() -> int {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve(
                (req: baml.http.ServerRequest) -> baml.http.Response {
                    baml.http.Response.new(200, { }, "ok".to_utf8())
                },
                max_body_size = 8,
            )
        };
        own resp = baml.http.send(baml.http.Request {
            method: "POST",
            url: "http://" + server.addr() + "/",
            headers: { },
            body: "this body is much longer than eight bytes",
        });
        task.cancel();
        resp.status_code
    }
}

test "server_rejects_oversized_body" {
    assert.equal(server_rejects_oversized_body(), 413)
}

// A handler that panics on one request fails only that request (client gets a
// 500); the server stays up and serves the next request normally.
function server_isolates_handler_panic() -> bool {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                if (req.url == "/boom") {
                    baml.sys.panic("handler exploded")
                } else {
                    baml.http.Response.new(200, { }, "ok".to_utf8())
                }
            })
        };
        own boom = baml.http.fetch("http://" + server.addr() + "/boom");
        own good = baml.http.fetch("http://" + server.addr() + "/ok");
        task.cancel();
        boom.status_code == 500 && good.status_code == 200
    }
}

test "server_isolates_handler_panic" {
    assert.is_true(server_isolates_handler_panic())
}

// Binding ":0" resolves to a concrete OS-assigned address, exposed as `.addr`.
function server_bind_resolves_ephemeral_port() -> bool {
    own server = baml.http.Server.bind("127.0.0.1:0");
    // The OS picks a real port, so `.addr` is neither empty nor the ":0" we asked for.
    server.addr() != "" && server.addr() != "127.0.0.1:0"
}

test "server_bind_resolves_ephemeral_port" {
    assert.is_true(server_bind_resolves_ephemeral_port())
}

// Cancellation must settle before the same listener can serve again.
// Close each connection so the client cannot reuse a cancelled connection.
function server_reserve_after_cancel() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    own request = baml.http.Request {
        method: "GET",
        url: "http://" + server.addr() + "/",
        headers: { "connection": "close" },
        body: "",
    };
    own served = scope {
        own firstTask = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(200, {}, "first".to_utf8())
            })
        };
        own s = baml.http.send(request).text();
        firstTask.cancel();
        (await firstTask) catch (e) {
            baml.panics.Cancelled => null
        };
        s
    };

    own served_again = scope {
        own secondTask = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(200, {}, "second".to_utf8())
            })
        };
        own s = baml.http.send(request).text();
        secondTask.cancel();
        (await secondTask) catch (e) {
            baml.panics.Cancelled => null
        };
        s
    };

    served + "/" + served_again
}

test "server_reserve_after_cancel" {
    assert.equal(server_reserve_after_cancel(), "first/second")
}

// A bound method used as the handler: `server.serve(greeter.handle)`. Proves the
// callable path injects the receiver as `self` (so `self.prefix` is visible).
class Greeter {
    prefix: string
    function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
        baml.http.Response.new(200, { }, (self.prefix + req.body).to_utf8())
    }
}

function server_bound_method_handler() -> string {
    own greeter = Greeter { prefix: "hi " };
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn { server.serve(greeter.handle) };
        own resp = baml.http.send(baml.http.Request {
            method: "POST",
            url: "http://" + server.addr() + "/",
            headers: { },
            body: "there",
        });
        task.cancel();
        resp.text()
    }
}

test "server_bound_method_handler" {
    assert.equal(server_bound_method_handler(), "hi there")
}

// `TlsConfig.new` omitting `allow_tls1_2` (its documented default) must surface
// bad PEM as a catchable `Io`, NOT abort on the omitted default-arg sentinel
// (it once panicked the host). The wildcard catch only succeeds if a catchable
// error was thrown — a host panic would propagate past it.
function tls_config_new_bad_pem() -> bool {
    baml.http.TlsConfig.new("not a cert".to_utf8(), "not a key".to_utf8());
    false
}

function tls_config_new_default_arg() -> bool {
    tls_config_new_bad_pem() catch (e) {
        _ => true
    }
}

test "tls_config_new_default_arg" {
    assert.is_true(tls_config_new_default_arg())
}

// The new `serve` knobs (`max_connections`, `header_read_timeout`) are accepted
// and don't disturb normal serving.
function server_custom_config() -> int {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve(
                (req: baml.http.ServerRequest) -> baml.http.Response {
                    baml.http.Response.new(200, { }, "ok".to_utf8())
                },
                max_connections = 4,
                header_read_timeout = baml.time.Duration.from_seconds(5n),
            )
        };
        own resp = baml.http.send(baml.http.Request {
            method: "GET",
            url: "http://" + server.addr() + "/",
            headers: { },
            body: "",
        });
        task.cancel();
        resp.status_code
    }
}

test "server_custom_config" {
    assert.equal(server_custom_config(), 200)
}

// `TlsConfig.new` accepts an explicit `handshake_timeout`; bad PEM still surfaces
// as a catchable `Io` (the named `Duration` arg flows through to cert parsing).
function tls_config_handshake_timeout_bad_pem() -> bool {
    baml.http.TlsConfig.new(
        "not a cert".to_utf8(),
        "not a key".to_utf8(),
        handshake_timeout = baml.time.Duration.from_seconds(3n),
    );
    false
}

function tls_config_handshake_timeout_arg() -> bool {
    tls_config_handshake_timeout_bad_pem() catch (e) {
        _ => true
    }
}

test "tls_config_handshake_timeout_arg" {
    assert.is_true(tls_config_handshake_timeout_arg())
}

// A WebSocket echo: the server hands each upgraded connection to its `WsAccept`
// as a `baml.ws.WebSocket` the runtime builds (the callback's argument), and the
// client's socket is `baml.ws.connect`'s result. A text and a binary frame echo
// back as what they were sent as, and the client's closing handshake ends the
// exchange with the client's own code and reason.
function server_websocket_echo() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve(
                (req: baml.http.ServerRequest) -> baml.http.Response {
                    baml.http.Response.new(404, { }, "".to_utf8())
                },
                websocket = (req: baml.http.ServerRequest) -> baml.http.Response | baml.http.WsAccept {
                    (socket: baml.ws.WebSocket) -> void {
                        while (true) {
                            own frame = socket.next() catch (_) {
                                baml.errors.Io => { break; },
                            };
                            match (frame) {
                                baml.ws.CloseEvent => { break; },
                                borrow data: string | uint8array => {
                                    socket.send(data) catch (_) {
                                        baml.errors.Io => { break; },
                                    };
                                },
                            }
                        }
                    }
                },
            )
        };
        own socket = baml.ws.connect("ws://" + server.addr() + "/", { });
        socket.send("hello");
        own text = match (socket.next()) {
            borrow s: string => "text " + s,
            _ => "not text",
        };
        socket.send("hi".to_utf8());
        own binary = match (socket.next()) {
            borrow b: uint8array => "binary " + b.to_hex(),
            _ => "not binary",
        };
        socket.close(4000, "done");
        own closed = match (socket.next()) {
            borrow e: baml.ws.CloseEvent => "closed " + e.code.to_string() + " " + e.reason,
            _ => "not closed",
        };
        task.cancel();
        text + ", " + binary + ", " + closed
    }
}

test "server_websocket_echo" {
    assert.equal(server_websocket_echo(), "text hello, binary 6869, closed 4000 done")
}

// A streaming body is sent by one server only, and only that server holds its
// chunks: a client that hangs up reaches the handler's next `write`, a body
// dropped without `end` ends the response, and a second serve is refused.
function streaming_hangup_reaches_the_writer() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    own log: baml.sync.Mutex<string[]> = baml.sync.Mutex.new([]);
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                own resp = baml.http.Response.new_streaming(200, {});
                own writer_resp = resp.clone();
                own writer_log = log.clone();
                global_spawn |own writer_resp, own writer_log| {
                    own failed = false;
                    own i = 0;
                    while (!failed && i < 100) {
                        writer_resp.write("x".to_utf8()) catch (e) {
                            _ => {
                                failed = true;
                                null
                            },
                        };
                        baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
                        i += 1;
                    }
                    writer_log.with((g) -> {
                    g.push(if (failed) { "write failed" } else { "never failed" });
                    null
                    })
                };
                resp
            })
        };
        own r = baml.http.send(baml.http.Request {
            method: "GET",
            url: "http://" + server.addr() + "/",
            headers: {},
            body: "",
            // The client hangs up when this runs out while reading the body. It
            // also covers waiting for the headers, so it must outlast a server
            // slowed by everything else running; the writer keeps writing for 5 s.
            timeout: baml.time.Duration.from_milliseconds(2000),
        });
        r.text() catch_all (e) { _ => "" };
        own i = 0;
        while (i < 100) {
            own done = log.with((g) -> {
                g.length() > 0
            });
            if (done) { break; }
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            i += 1;
        }
        task.cancel();
    }
    log.with((g) -> {
    g.join(",")
    })
}

test "a client hanging up reaches the streaming writer" {
    assert.equal(streaming_hangup_reaches_the_writer(), "write failed")
}

function streaming_dropped_body_ends() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                own resp = baml.http.Response.new_streaming(200, {});
                own writer_resp = resp.clone();
                global_spawn |own writer_resp| {
                    writer_resp.write("x".to_utf8());
                    null
                };
                resp
            })
        };
        own gc = spawn {
            own i = 0;
            while (i < 30) {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
                baml.sys.collect_garbage();
                i += 1;
            }
            null
        };
        own r = baml.http.send(baml.http.Request {
            method: "GET",
            url: "http://" + server.addr() + "/",
            headers: {},
            body: "",
            timeout: baml.time.Duration.from_milliseconds(5000),
        });
        own body = r.text() catch_all (e) { _ => "timed out" };
        gc.cancel();
        task.cancel();
        body
    }
}

test "a streaming body dropped without end ends the response" {
    assert.equal(streaming_dropped_body_ends(), "x")
}

function streaming_served_twice() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    own shared = baml.http.Response.new_streaming(200, {});
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response { shared.clone() })
        };
        spawn {
            shared.write("a".to_utf8());
            shared.end();
            null
        };
        own first = baml.http.fetch("http://" + server.addr() + "/").text();
        own second = baml.http.fetch("http://" + server.addr() + "/");
        task.cancel();
        first + ":" + baml.json.stringify(second.status_code)
    }
}

test "a streaming body is served once" {
    assert.equal(streaming_served_twice(), "a:500")
}
