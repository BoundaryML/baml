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
        self.base_url.with((g) -> {
        g
        })
    }

    function set_base_url(self, v: string) -> void {
        self.base_url.with((g) -> {
        g = v;
        })
    }

    function get_closed_addr(self) -> string {
        self.closed_addr.with((g) -> {
        g
        })
    }

    function set_closed_addr(self, v: string) -> void {
        self.closed_addr.with((g) -> {
        g = v;
        })
    }

    function get_silent_addr(self) -> string {
        self.silent_addr.with((g) -> {
        g
        })
    }

    function set_silent_addr(self, v: string) -> void {
        self.silent_addr.with((g) -> {
        g = v;
        })
    }

    implements baml.Clone {
        function clone(self) -> Self throws never {
            HttpClientFixture {
                base_url: self.base_url.clone(),
                closed_addr: self.closed_addr.clone(),
                silent_addr: self.silent_addr.clone(),
            }
        }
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

function http_client_fixture_runner(own fx: HttpClientFixture) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport |own fx| {
        own env_base = baml.env.get("BAML_TEST_HTTP_BASE_URL") catch (_) { _ => null };
        match (env_base) {
            borrow base: string => {
                fx.set_base_url(base);
                fx.set_closed_addr((baml.env.get("BAML_TEST_HTTP_CLOSED_ADDR") catch (_) { _ => null }) ?? "");
                (testing.Sequential())(children)
            },
            null => {
                own server = baml.http.Server.bind("127.0.0.1:0") catch (e) {
                    own io: baml.errors.Io => baml.sys.panic("bind http_client fixture server: " + io.message)
                };
                scope {
                    own task = spawn {
                        server.serve(client_routed_handler) catch (_) {
                            baml.errors.Io => null
                        }
                    };
                    defer { task.cancel() }
                    own closed = baml.net.TcpListener.bind("127.0.0.1:0") catch (e) {
                        own io: baml.errors.Io => baml.sys.panic("bind closed listener: " + io.message)
                    };
                    own closed_addr = closed.local_addr() catch (e) {
                        own io: baml.errors.Io => baml.sys.panic("local_addr closed listener: " + io.message)
                    };
                    closed.close() catch (_) {
                        baml.errors.Io => null
                    };
                    fx.set_base_url("http://" + server.addr());
                    fx.set_closed_addr(closed_addr);
                    (testing.Sequential())(children)
                }
            },
        }
    }
}

function http_client_timeout_fixture_runner(own fx: HttpClientFixture) -> testing.TestSetRunner {
    (children) -> testing.TestSetReport |own fx| {
        own env_silent = baml.env.get("BAML_TEST_HTTP_SILENT_ADDR") catch (_) { _ => null };
        match (env_silent) {
            borrow silent: string => {
                fx.set_silent_addr(silent);
                (testing.Sequential())(children)
            },
            null => {
                own listener = baml.net.TcpListener.bind("127.0.0.1:0") catch (e) {
                    own io: baml.errors.Io => baml.sys.panic("bind silent listener: " + io.message)
                };
                defer {
                    listener.close() catch (_) {
                        baml.errors.Io => null
                    };
                }
                fx.set_silent_addr(listener.local_addr() catch (e) {
                    own io: baml.errors.Io => baml.sys.panic("local_addr silent listener: " + io.message)
                });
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
        own invalid: baml.errors.InvalidArgument => { return invalid.message; },
        _ => { return `other:${e.to_string()}`; },
    };
    "unexpected success"
}

// Labels the `Timeout` thrown by `call`: which deadline fired and the limit it
// reports.
function client_timeout_label(call: () -> string throws baml.errors.Io | baml.errors.Timeout | baml.errors.InvalidArgument) -> string {
    call() catch_all (e) {
        own t: baml.errors.Timeout => `${t.timeout_type}:${t.duration?.to_milliseconds() ?? -1n}`,
        _ => `other:${e.to_string()}`,
    }
}

global HTTP_CLIENT_FX: HttpClientFixture = HttpClientFixture.new();
global HTTP_TIMEOUT_FX: HttpClientFixture = HttpClientFixture.new();
global HTTP_CONNECT_TIMEOUT_FX: HttpClientFixture = HttpClientFixture.new();

testset "http_client" {
    testset "client" with http_client_fixture_runner(HTTP_CLIENT_FX.clone()) {
        // `fetch` followed by `text` returns the response body.
        test "client_fetch_and_text" {
            own body = baml.http.fetch(HTTP_CLIENT_FX.get_base_url() + "/data").text();
            assert.equal(body, "Hello from HTTP!")
        }

        // A success status other than 200 reaches `status_code` unchanged.
        test "client_status_code_201" {
            own status = baml.http.fetch(HTTP_CLIENT_FX.get_base_url() + "/test").status_code;
            assert.equal(status, 201)
        }

        // `ok` is true for a 2xx status.
        test "client_response_ok_true" {
            assert.is_true(baml.http.fetch(HTTP_CLIENT_FX.get_base_url() + "/ok").ok())
        }

        test "client_response_ok_false" {
            assert.is_true(!baml.http.fetch(HTTP_CLIENT_FX.get_base_url() + "/not-found").ok())
        }

        // `Response.url` is the URL that was fetched.
        test "client_response_url" {
            own url = HTTP_CLIENT_FX.get_base_url() + "/endpoint";
            own outcome = ClientUrlOutcome {
                requested: url,
                reported: baml.http.fetch(url).url,
            };
            assert.equal(outcome.reported, outcome.requested)
        }

        // A response body can be read once; reading it again is an `Io` error.
        test "client_text_consumed" {
            own response = baml.http.fetch(HTTP_CLIENT_FX.get_base_url() + "/once");
            own first = response.text();
            assert.equal(first, "body");
            own second = response.text() catch (e) {
                own io: baml.errors.Io => io.message
            };
            assert.equal(second, "Response body has already been consumed")
        }

        // Nothing listens on the address of a listener that has been closed, so the
        // connection is refused and `fetch` throws `Io`. The deadline bounds the test if
        // something else answers there.
        test "client_fetch_network_error" {
            {
                own _ = baml.http.fetch(
                    `http://${HTTP_CLIENT_FX.get_closed_addr()}`,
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
            own body = baml.http.fetch(
                HTTP_CLIENT_FX.get_base_url() + "/body",
                timeout = baml.time.Duration.from_seconds(0),
            ).text();
            assert.equal(body, "body")
        }

        test "client_negative_timeout_is_no_limit" {
            own body = baml.http.send(
                baml.http.Request.from_url(HTTP_CLIENT_FX.get_base_url() + "/body")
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
    testset "timeouts" with http_client_timeout_fixture_runner(HTTP_TIMEOUT_FX.clone()) {
        // `fetch`'s `timeout` argument is a deadline for the whole request.
        test "client_fetch_timeout_fires" {
            own label = client_timeout_label(() -> string {
                baml.http.fetch(
                    "http://" + HTTP_TIMEOUT_FX.get_silent_addr() + "/",
                    timeout = baml.time.Duration.from_milliseconds(100n),
                ).text()
            });
            assert.equal(label, "timeout:100")
        }

        // `send` honors the request's own `timeout`.
        test "client_send_uses_request_timeout" {
            own label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("http://" + HTTP_TIMEOUT_FX.get_silent_addr() + "/")
                        .set_method("GET")
                        .set_timeout(baml.time.Duration.from_milliseconds(100)),
                ).text()
            });
            assert.equal(label, "timeout:100")
        }

        // `send`'s `timeout` argument wins over the request's own (an hour here).
        test "client_send_timeout_argument_overrides_request_timeout" {
            own label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("http://" + HTTP_TIMEOUT_FX.get_silent_addr() + "/")
                        .set_method("GET")
                        .set_timeout(baml.time.Duration.from_hours(1)),
                    timeout = baml.time.Duration.from_milliseconds(150),
                ).text()
            });
            assert.equal(label, "timeout:150")
        }

        // `send_sse` honors the request's own `timeout` while waiting for the response.
        test "client_send_sse_uses_request_timeout" {
            own label = client_timeout_label(() -> string {
                baml.http.send_sse(
                    baml.http.Request {
                        method: "GET",
                        url: "http://" + HTTP_TIMEOUT_FX.get_silent_addr() + "/",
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
    testset "connect_timeout" with http_client_timeout_fixture_runner(HTTP_CONNECT_TIMEOUT_FX.clone()) {
        // The connect timeout covers the TLS handshake: TCP connects, but the peer never
        // answers the ClientHello. The total is left at its default, so only the
        // connect limit can fire.
        test "client_connect_timeout_includes_tls_handshake" {
            own label = client_timeout_label(() -> string {
                baml.http.send(
                    baml.http.Request.from_url("https://" + HTTP_CONNECT_TIMEOUT_FX.get_silent_addr() + "/")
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
            own outcome = client_reuse_connections();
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
            own outcome = client_follow_redirect({ });
            assert.equal(outcome.response_url, "http://HOST/next");
            // "user:hunter2"
            assert.equal(outcome.next_authorization, "Basic dXNlcjpodW50ZXIy")
        }

        // After a redirect, `Referer` names the page that redirected, in place of the
        // caller's own and without the login.
        test "client_redirect_sends_a_referer" {
            own outcome = client_follow_redirect({ "Referer": "http://mine.test/" });
            assert.equal(outcome.first_referer, "http://mine.test/");
            assert.equal(outcome.next_referer, "http://HOST/first?q=1")
        }

        test "client_accepts_anything_by_default" {
            own outcome = client_follow_redirect({ });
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
            for (borrow message in client_errors_for_urls_with_a_login()) {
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
    own pending = "";
    while (true) {
        own chunk = conn.read(1024) catch (e) { baml.errors.Io => null };
        match (chunk) {
            null => { break; },
            borrow bytes: uint8array => {
                pending = pending + bytes.to_string();
                own end = pending.index_of("\r\n\r\n");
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
function client_counting_accept_loop(listener: baml.net.TcpListener, accepted: baml.sync.Mutex<int[]>) -> null {
    scope {
        while (true) {
            own conn = listener.accept();
            accepted.with((g) -> {
                g.push(1);
            });
            spawn |own conn| { client_answer_requests(conn) };
        }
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
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own url = "http://" + listener.local_addr() + "/";
    own accepted: baml.sync.Mutex<int[]> = baml.sync.Mutex.new([]);
    own outcome = scope {
        own server = spawn { client_counting_accept_loop(listener, accepted) };
        own ok_default = 0;
        for (own i = 0; i < 5; i += 1) {
            if (baml.http.fetch(url).text() == "ok") { ok_default += 1; }
            own req = baml.http.Request.from_url(url).set_method("GET");
            if (baml.http.send(req).text() == "ok") { ok_default += 1; }
        }
        own accepted_default = accepted.with((g) -> {
            g.length()
        });
        own ok_limits = 0;
        for (own i = 0; i < 3; i += 1) {
            own total = baml.time.Duration.from_seconds(7);
            if (baml.http.fetch(url, timeout = total).text() == "ok") { ok_limits += 1; }
            own req = baml.http.Request.from_url(url)
                .set_method("GET")
                .set_connect_timeout(baml.time.Duration.from_seconds(3));
            if (baml.http.send(req).text() == "ok") { ok_limits += 1; }
        }
        own accepted_limits = accepted.with((g) -> {
            g.length()
        });
        server.cancel();
        ClientReuseOutcome {
            ok_default: ok_default,
            accepted_default: accepted_default,
            ok_limits: ok_limits,
            accepted_limits: accepted_limits,
        }
    };
    listener.close();
    outcome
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
    own server = baml.http.Server.bind("127.0.0.1:0");
    own seen: baml.sync.Mutex<map<string, string>[]> = baml.sync.Mutex.new([]);
    own addr = server.addr();
    own response_url = scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                seen.with((g) -> {
                g.push(req.headers.clone());
                if (g.length() == 1) {
                    baml.http.Response.new(302, { "location": "/next" }, "".to_utf8())
                } else {
                    baml.http.Response.new(200, { }, "".to_utf8())
                }
                })
            })
        };
        own response = baml.http.send(baml.http.Request {
            method: "GET",
            url: "http://user:hunter2@" + addr + "/first?q=1",
            headers: request_headers.clone(),
            body: "",
        });
        response.text();
        task.cancel();
        response.url.replace(addr, "HOST")
    };
    seen.with((g) -> {
    ClientRedirectOutcome {
        response_url: response_url,
        first_referer: g[0].get("referer"),
        first_accept: g[0].get("accept"),
        next_referer: g[1].get("referer")?.replace(addr, "HOST"),
        next_accept: g[1].get("accept"),
        next_authorization: g[1].get("authorization"),
    }
    })
}

// A redirect to a URL that does not parse is returned instead of followed.
function client_redirect_to_invalid_url() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(302, { "location": "http://[bad" }, "body".to_utf8())
            })
        };
        own response = baml.http.fetch("http://" + server.addr() + "/");
        own outcome = `${response.status_code}:${response.text()}`;
        task.cancel();
        outcome
    }
}

// The message of the error that fetching `url` throws.
function client_fetch_error(url: string) -> string {
    baml.http.fetch(url, timeout = baml.time.Duration.from_milliseconds(200n)).text() catch (e) {
        own io: baml.errors.Io => io.message,
        own timeout: baml.errors.Timeout => timeout.message,
    }
}

// Errors from a refused connection, a silent server and an unsupported scheme.
function client_errors_for_urls_with_a_login() -> string[] {
    own refused = baml.net.TcpListener.bind("127.0.0.1:0");
    own refused_addr = refused.local_addr();
    refused.close();
    own silent = baml.net.TcpListener.bind("127.0.0.1:0");
    own messages = [
        client_fetch_error("http://user:hunter2@" + refused_addr + "/"),
        client_fetch_error("http://user:hunter2@" + silent.local_addr() + "/"),
        client_fetch_error("ftp://user:hunter2@example.test/"),
    ];
    silent.close();
    messages
}
