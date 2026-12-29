// `baml.http` client behavior (`fetch`, `send`, `Response`) against a routed
// HTTP server fixture.
//
// By default (VM and native runs), each `testset` runner spins up an in-process
// `baml.http.Server` / `baml.net.TcpListener` on `"127.0.0.1:0"` and tears it
// down once its nested tests finish. Hosts that cannot bind sockets (such as
// WebAssembly) supply an external loopback fixture via `BAML_TEST_HTTP_BASE_URL`,
// `BAML_TEST_HTTP_CLOSED_ADDR`, and `BAML_TEST_HTTP_SILENT_ADDR`, allowing the
// exact same nested client and timeout tests to run on all backends.

class HttpClientFixture {
    base_url: baml.sync.Mutex<string>
    closed_addr: baml.sync.Mutex<string>
    silent_addr: baml.sync.Mutex<string>

    function new() -> HttpClientFixture {
        HttpClientFixture {
            base_url: baml.sync.Mutex.new(""),
            closed_addr: baml.sync.Mutex.new(""),
            silent_addr: baml.sync.Mutex.new(""),
        }
    }

    function get_base_url(self) -> string {
        self.base_url.with((mut s) -> { s })
    }

    function get_closed_addr(self) -> string {
        self.closed_addr.with((mut s) -> { s })
    }

    function get_silent_addr(self) -> string {
        self.silent_addr.with((mut s) -> { s })
    }
}

function client_routed_handler(req: baml.http.ServerRequest) -> baml.http.Response throws never {
    match (req.url) {
        "/data" => baml.http.Response.new(200, { }, "Hello from HTTP!".to_utf8()),
        "/test" => baml.http.Response.new(201, { }, "ok".to_utf8()),
        "/ok" => baml.http.Response.new(200, { }, "".to_utf8()),
        "/not-found" => baml.http.Response.new(404, { }, "".to_utf8()),
        "/endpoint" => baml.http.Response.new(200, { }, "".to_utf8()),
        "/once" => baml.http.Response.new(200, { }, "body".to_utf8()),
        "/body" => baml.http.Response.new(200, { }, "body".to_utf8()),
        _ => baml.http.Response.new(404, { }, "unknown route".to_utf8()),
    }
}

function http_client_fixture_runner(fx: HttpClientFixture) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport {
        let env_base = baml.env.get("BAML_TEST_HTTP_BASE_URL") catch (_) { _ => null };
        match (env_base) {
            let base: string => {
                fx.base_url.set(base);
                fx.closed_addr.set((baml.env.get("BAML_TEST_HTTP_CLOSED_ADDR") catch (_) { _ => null }) ?? "");
                (testing.Sequential())(children)
            },
            null => {
                let server = baml.http.Server.bind("127.0.0.1:0") catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("bind http_client fixture server: " + io.message)
                };
                let task = spawn { server.serve(client_routed_handler) };
                defer { task.cancel() }
                let closed = baml.net.TcpListener.bind("127.0.0.1:0") catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("bind closed listener: " + io.message)
                };
                let closed_addr = closed.local_addr() catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("local_addr closed listener: " + io.message)
                };
                closed.close() catch (_) {
                    baml.errors.Io => null
                };
                fx.base_url.set("http://" + server.addr());
                fx.closed_addr.set(closed_addr);
                (testing.Sequential())(children)
            },
        }
    }
}

function http_client_timeout_fixture_runner(fx: HttpClientFixture) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport {
        let env_silent = baml.env.get("BAML_TEST_HTTP_SILENT_ADDR") catch (_) { _ => null };
        match (env_silent) {
            let silent: string => {
                fx.silent_addr.set(silent);
                (testing.Sequential())(children)
            },
            null => {
                let listener = baml.net.TcpListener.bind("127.0.0.1:0") catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("bind silent listener: " + io.message)
                };
                defer {
                    listener.close() catch (_) {
                        baml.errors.Io => null
                    };
                }
                let addr = listener.local_addr() catch (e) {
                    let io: baml.errors.Io => baml.sys.panic("local_addr silent listener: " + io.message)
                };
                fx.silent_addr.set(addr);
                (testing.Sequential())(children)
            },
        }
    }
}

class ClientUrlOutcome {
    requested: string
    reported: string
}

// `Request.from_url` leaves the method unset, and sending such a request is an
// `InvalidArgument` error.
function client_send_without_method() -> string {
    baml.http.send(baml.http.Request.from_url("http://127.0.0.1:9/")) catch_all (e) {
        let invalid: baml.errors.InvalidArgument => { return invalid.message; },
        _ => { return `other:${e.to_string()}`; },
    };
    "unexpected success"
}

// Labels the `Timeout` thrown by `call`: which deadline fired and the limit it
// reports.
function client_timeout_label(call: () -> string throws baml.errors.Io | baml.errors.Timeout | baml.errors.InvalidArgument) -> string {
    call() catch_all (e) {
        let t: baml.errors.Timeout => `${t.timeout_type}:${t.duration?.to_milliseconds() ?? -1n}`,
        _ => `other:${e.to_string()}`,
    }
}

testset "http_client" {
    let client_fx = HttpClientFixture.new();

    testset "client" with http_client_fixture_runner(client_fx) {
        // `fetch` followed by `text` returns the response body.
        test "client_fetch_and_text" {
            let body = baml.http.fetch(client_fx.get_base_url() + "/data").text();
            assert.equal(body, "Hello from HTTP!")
        }

        // A success status other than 200 reaches `status_code` unchanged.
        test "client_status_code_201" {
            let status = baml.http.fetch(client_fx.get_base_url() + "/test").status_code;
            assert.equal(status, 201)
        }

        // `ok` is true for a 2xx status.
        test "client_response_ok_true" {
            assert.is_true(baml.http.fetch(client_fx.get_base_url() + "/ok").ok())
        }

        test "client_response_ok_false" {
            assert.is_true(!baml.http.fetch(client_fx.get_base_url() + "/not-found").ok())
        }

        // `Response.url` is the URL that was fetched.
        test "client_response_url" {
            let url = client_fx.get_base_url() + "/endpoint";
            let outcome = ClientUrlOutcome {
                requested: url,
                reported: baml.http.fetch(url).url,
            };
            assert.equal(outcome.reported, outcome.requested)
        }

        // A response body can be read once; reading it again is an `Io` error.
        test "client_text_consumed" {
            let response = baml.http.fetch(client_fx.get_base_url() + "/once");
            let first = response.text();
            assert.equal(first, "body");
            let second = response.text() catch (e) {
                let io: baml.errors.Io => io.message
            };
            assert.equal(second, "Response body has already been consumed")
        }

        // Nothing listens on the address of a listener that has been closed, so the
        // connection is refused and `fetch` throws `Io`. The deadline bounds the test if
        // something else answers there.
        test "client_fetch_network_error" {
            {
                let _ = baml.http.fetch(
                    `http://${client_fx.get_closed_addr()}`,
                    timeout = baml.time.Duration.from_seconds(5n),
                ).status_code;
                baml.sys.panic("fetch against a closed port should fail")
            } catch (e) {
                baml.errors.Io => null
            }
        }

        // A zero total timeout, or a negative one, means no limit rather than an
        // immediate failure; a zero connect timeout likewise.
        test "client_zero_timeout_is_no_limit" {
            let body = baml.http.fetch(
                client_fx.get_base_url() + "/body",
                timeout = baml.time.Duration.from_seconds(0),
            ).text();
            assert.equal(body, "body")
        }

        test "client_negative_timeout_is_no_limit" {
            let body = baml.http.send(
                baml.http.Request.from_url(client_fx.get_base_url() + "/body")
                    .set_method("GET")
                    .set_timeout(baml.time.Duration.from_seconds(-1))
                    .set_connect_timeout(baml.time.Duration.from_seconds(0)),
            ).text();
            assert.equal(body, "body")
        }

        test "client_request_from_url_needs_a_method" {
            assert.equal(client_send_without_method(), "Invalid HTTP method '': the request has no method set")
        }
    }

    // ─── Timeouts ────────────────────────────────────────────────────────────
    //
    // The silent peer is a TCP listener that never responds: the kernel
    // completes the TCP handshake, so the client connects and then hears nothing.
    let timeout_fx = HttpClientFixture.new();

    testset "timeouts" with http_client_timeout_fixture_runner(timeout_fx) {
        // `fetch`'s `timeout` argument is a deadline for the whole request.
        test "client_fetch_timeout_fires" {
            let label = client_timeout_label(() -> string {
                baml.http.fetch(
                    "http://" + timeout_fx.get_silent_addr() + "/",
                    timeout = baml.time.Duration.from_milliseconds(100n),
                ).text()
            });
            assert.equal(label, "timeout:100")
        }

        // `send` honors the request's own `timeout`.
        test "client_send_uses_request_timeout" {
            let label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("http://" + timeout_fx.get_silent_addr() + "/")
                        .set_method("GET")
                        .set_timeout(baml.time.Duration.from_milliseconds(100)),
                ).text()
            });
            assert.equal(label, "timeout:100")
        }

        // `send`'s `timeout` argument wins over the request's own (an hour here).
        test "client_send_timeout_argument_overrides_request_timeout" {
            let label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("http://" + timeout_fx.get_silent_addr() + "/")
                        .set_method("GET")
                        .set_timeout(baml.time.Duration.from_hours(1)),
                    timeout = baml.time.Duration.from_milliseconds(150),
                ).text()
            });
            assert.equal(label, "timeout:150")
        }

        // `send_sse` honors the request's own `timeout` while waiting for the response.
        test "client_send_sse_uses_request_timeout" {
            let label = client_timeout_label(() -> string {
                baml.http.send_sse(
                    baml.http.Request {
                        method: "GET",
                        url: "http://" + timeout_fx.get_silent_addr() + "/",
                        headers: {},
                        body: "",
                        timeout: baml.time.Duration.from_milliseconds(100),
                    },
                );
                "stream opened"
            });
            assert.equal(label, "timeout:100")
        }
    }

    // Separate group because standard Web `fetch()` hosts cannot measure
    // TCP/TLS handshake time separately from response-header latency.
    let connect_timeout_fx = HttpClientFixture.new();

    testset "connect_timeout" with http_client_timeout_fixture_runner(connect_timeout_fx) {
        // The connect timeout covers the TLS handshake: TCP connects, but the peer never
        // answers the ClientHello. The total is left at its default, so only the
        // connect limit can fire.
        test "client_connect_timeout_includes_tls_handshake" {
            let label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("https://" + connect_timeout_fx.get_silent_addr() + "/")
                        .set_method("GET")
                        .set_connect_timeout(baml.time.Duration.from_milliseconds(100)),
                ).text()
            });
            assert.equal(label, "connect_timeout:100")
        }
    }

    // ─── Connection reuse ────────────────────────────────────────────────────
    //
    // Uses `baml.net.TcpListener` directly to count accepted TCP connections.
    testset "connection_reuse" {
        test "client_requests_all_succeed" {
            let outcome = client_reuse_connections();
            assert.equal(outcome.ok_default, 10);
            assert.equal(outcome.ok_limits, 6)
        }

        // `fetch` and `send` under the default limits share one connection.
        test "client_default_limits_share_one_connection" {
            assert.equal(client_reuse_connections().accepted_default, 1)
        }

        // The total limit is set per request, so changing it keeps the connection; a
        // different connect limit opens exactly one more connection, which later
        // requests with that limit reuse.
        test "client_connect_limit_gets_its_own_connection" {
            assert.equal(client_reuse_connections().accepted_limits, 2)
        }
    }

    // ─── Redirects and request headers ───────────────────────────────────────
    //
    // Each test binds its own server, to see the headers it receives.
    testset "redirects_and_headers" {
        // The login in the URL is sent as a header, but `Response.url` leaves it out.
        test "client_response_url_hides_the_login" {
            let outcome = client_follow_redirect({ });
            assert.equal(outcome.response_url, "http://HOST/next");
            // "user:hunter2"
            assert.equal(outcome.next_authorization, "Basic dXNlcjpodW50ZXIy")
        }

        // After a redirect, `Referer` names the page that redirected, in place of the
        // caller's own and without the login.
        test "client_redirect_sends_a_referer" {
            let outcome = client_follow_redirect({ "Referer": "http://mine.test/" });
            assert.equal(outcome.first_referer, "http://mine.test/");
            assert.equal(outcome.next_referer, "http://HOST/first?q=1")
        }

        test "client_accepts_anything_by_default" {
            let outcome = client_follow_redirect({ });
            assert.equal(outcome.first_accept, "*/*");
            assert.equal(outcome.next_accept, "*/*")
        }

        test "client_keeps_the_callers_accept" {
            assert.equal(client_follow_redirect({ "Accept": "text/plain" }).first_accept, "text/plain")
        }

        test "client_returns_a_redirect_to_an_invalid_url" {
            assert.equal(client_redirect_to_invalid_url(), "302:body")
        }

        test "client_errors_hide_the_login" {
            for (let message in client_errors_for_urls_with_a_login()) {
                assert.is_true(message.length() > 0);
                assert.is_true(!message.includes("hunter2"))
            }
        }
    }
}

// ─── Connection reuse helpers ────────────────────────────────────────────────
//
// The peer is a minimal keep-alive HTTP/1.1 server over `baml.net`, so it can
// count the connections it accepts. The requests are bodiless GETs, so each one
// ends at a blank line.

// Answers every request on `conn` with "ok" until the client hangs up.
function client_answer_requests(conn: baml.net.TcpStream) -> null {
    let pending = "";
    while (true) {
        let chunk = conn.read(1024) catch (e) { baml.errors.Io => null };
        match (chunk) {
            null => { break; },
            let bytes: uint8array => {
                pending = pending + bytes.to_string();
                let end = pending.index_of("\r\n\r\n");
                while (end != null) {
                    pending = pending.slice(end + 4, pending.length());
                    conn.write("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
                    end = pending.index_of("\r\n\r\n");
                }
            },
        }
    }
    null
}

// Accepts connections forever, recording one entry in `accepted` per connection.
function client_counting_accept_loop(
    listener: baml.net.TcpListener,
    accepted: baml.sync.Mutex<int[]>,
) -> null {
    while (true) {
        let conn = listener.accept();
        accepted.with((mut xs) -> {
            xs.push(1);
        });
        spawn { client_answer_requests(conn) };
    }
}

class ClientReuseOutcome {
    ok_default: int
    accepted_default: int
    ok_limits: int
    accepted_limits: int
}

// Five rounds of `fetch` + `send` under the default limits, then three rounds
// with a per-request total limit and a different connect limit.
function client_reuse_connections() -> ClientReuseOutcome {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let url = "http://" + listener.local_addr() + "/";
    let accepted = baml.sync.Mutex.new<int[]>([]);
    let server = spawn { client_counting_accept_loop(listener, accepted) };
    let ok_default = 0;
    for (let i = 0; i < 5; i += 1) {
        if (baml.http.fetch(url).text() == "ok") { ok_default += 1; }
        let req = baml.http.Request.from_url(url).set_method("GET");
        if (baml.http.send(req).text() == "ok") { ok_default += 1; }
    }
    let accepted_default = accepted.with((mut xs) -> { xs.length() });
    let ok_limits = 0;
    for (let i = 0; i < 3; i += 1) {
        let total = baml.time.Duration.from_seconds(7);
        if (baml.http.fetch(url, timeout = total).text() == "ok") { ok_limits += 1; }
        let req = baml.http.Request.from_url(url)
            .set_method("GET")
            .set_connect_timeout(baml.time.Duration.from_seconds(3));
        if (baml.http.send(req).text() == "ok") { ok_limits += 1; }
    }
    let accepted_limits = accepted.with((mut xs) -> { xs.length() });
    server.cancel();
    listener.close();
    ClientReuseOutcome {
        ok_default: ok_default,
        accepted_default: accepted_default,
        ok_limits: ok_limits,
        accepted_limits: accepted_limits,
    }
}

// ─── Redirect and header helpers ─────────────────────────────────────────────

class ClientRedirectOutcome {
    response_url: string
    first_referer: string?
    first_accept: string?
    next_referer: string?
    next_accept: string?
    next_authorization: string?
}

// Fetches `/first?q=1` with a login in the URL and a `Referer` of the caller's
// own. It redirects to `/next` on the same server. Addresses read "HOST".
function client_follow_redirect(request_headers: map<string, string>) -> ClientRedirectOutcome {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let seen = baml.sync.Mutex.new<map<string, string>[]>([]);
    let task = spawn {
        server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
            let count = seen.with((mut xs) -> {
                xs.push(req.headers.clone());
                xs.length()
            });
            if (count == 1) {
                baml.http.Response.new(302, { "location": "/next" }, "".to_utf8())
            } else {
                baml.http.Response.new(200, { }, "".to_utf8())
            }
        })
    };
    let addr = server.addr();
    let response = baml.http.send(baml.http.Request {
        method: "GET",
        url: "http://user:hunter2@" + addr + "/first?q=1",
        headers: request_headers.clone(),
        body: "",
    });
    response.text();
    task.cancel();
    let recorded = seen.with((mut xs) -> { xs.clone() });
    ClientRedirectOutcome {
        response_url: response.url.replace(addr, "HOST"),
        first_referer: recorded[0].get("referer"),
        first_accept: recorded[0].get("accept"),
        next_referer: recorded[1].get("referer")?.replace(addr, "HOST"),
        next_accept: recorded[1].get("accept"),
        next_authorization: recorded[1].get("authorization"),
    }
}

// A redirect to a URL that does not parse is returned instead of followed.
function client_redirect_to_invalid_url() -> string {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn {
        server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
            baml.http.Response.new(302, { "location": "http://[bad" }, "body".to_utf8())
        })
    };
    let response = baml.http.fetch("http://" + server.addr() + "/");
    let outcome = `${response.status_code}:${response.text()}`;
    task.cancel();
    outcome
}

// The message of the error that fetching `url` throws.
function client_fetch_error(url: string) -> string {
    baml.http.fetch(url, timeout = baml.time.Duration.from_milliseconds(200n)).text() catch (e) {
        let io: baml.errors.Io => io.message,
        let timeout: baml.errors.Timeout => timeout.message,
    }
}

// Errors from a refused connection, a silent server and an unsupported scheme.
function client_errors_for_urls_with_a_login() -> string[] {
    let refused = baml.net.TcpListener.bind("127.0.0.1:0");
    let refused_addr = refused.local_addr();
    refused.close();
    let silent = baml.net.TcpListener.bind("127.0.0.1:0");
    let messages = [
        client_fetch_error("http://user:hunter2@" + refused_addr + "/"),
        client_fetch_error("http://user:hunter2@" + silent.local_addr() + "/"),
        client_fetch_error("ftp://user:hunter2@example.test/"),
    ];
    silent.close();
    messages
}
