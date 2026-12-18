// `baml.http` client behavior (`fetch`, `send`, `Response`) against a
// `baml.http.Server` written in BAML.
//
// Each server binds "127.0.0.1:0" and is served from a `spawn`; the client
// reads the bound address from `server.addr()`.

// A handler that answers every request with `status` and `body`.
function client_fixed_handler(status: int, body: string) -> (baml.http.ServerRequest) -> baml.http.Response throws never {
    (req: baml.http.ServerRequest) -> baml.http.Response {
        baml.http.Response.new(status, { }, body.to_utf8())
    }
}

// `fetch` followed by `text` returns the response body.
function client_fetch_and_text() -> string {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(200, "Hello from HTTP!")) };
    let body = baml.http.fetch("http://" + server.addr() + "/data").text();
    task.cancel();
    body
}

test "client_fetch_and_text" {
    assert.equal(client_fetch_and_text(), "Hello from HTTP!")
}

// A success status other than 200 reaches `status_code` unchanged.
function client_status_code_201() -> int {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(201, "ok")) };
    let status = baml.http.fetch("http://" + server.addr() + "/test").status_code;
    task.cancel();
    status
}

test "client_status_code_201" {
    assert.equal(client_status_code_201(), 201)
}

// `ok` is true for a 2xx status.
function client_ok_for(status: int) -> bool {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(status, "")) };
    let ok = baml.http.fetch("http://" + server.addr() + "/ok").ok();
    task.cancel();
    ok
}

test "client_response_ok_true" {
    assert.is_true(client_ok_for(200))
}

test "client_response_ok_false" {
    assert.is_true(!client_ok_for(404))
}

class ClientUrlOutcome {
    requested: string
    reported: string
}

// `Response.url` is the URL that was fetched.
function client_response_url() -> ClientUrlOutcome {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(200, "")) };
    let url = "http://" + server.addr() + "/endpoint";
    let reported = baml.http.fetch(url).url;
    task.cancel();
    ClientUrlOutcome { requested: url, reported: reported }
}

test "client_response_url" {
    let outcome = client_response_url();
    assert.equal(outcome.reported, outcome.requested)
}

// A response body can be read once; reading it again is an `Io` error.
function client_text_twice() -> string {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(200, "body")) };
    let response = baml.http.fetch("http://" + server.addr() + "/once");
    let first = response.text();
    let second = response.text() catch (e) {
        let io: baml.errors.Io => io.message
    };
    task.cancel();
    second
}

test "client_text_consumed" {
    assert.equal(client_text_twice(), "Response body has already been consumed")
}

// Nothing listens on the address of a listener that has been closed, so the
// connection is refused and `fetch` throws `Io`. The deadline bounds the test if
// something else answers there.
function client_fetch_refused() -> int {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    listener.close();
    baml.http.fetch(`http://${addr}`, timeout = baml.time.Duration.from_seconds(5n)).status_code
}

test "client_fetch_network_error" {
    {
        client_fetch_refused();
        baml.sys.panic("fetch against a closed port should fail")
    } catch (e) {
        baml.errors.Io => null
    }
}

// A zero total timeout, or a negative one, means no limit rather than an
// immediate failure; a zero connect timeout likewise.
function client_zero_timeout_is_no_limit() -> string {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(200, "body")) };
    let body = baml.http.fetch(
        "http://" + server.addr() + "/ok",
        timeout = baml.time.Duration.from_seconds(0),
    ).text();
    task.cancel();
    body
}

function client_negative_timeout_is_no_limit() -> string {
    let server = baml.http.Server.bind("127.0.0.1:0");
    let task = spawn { server.serve(client_fixed_handler(200, "body")) };
    let body = baml.http.send(
        baml.http.Request.from_url("http://" + server.addr() + "/ok")
            .set_method("GET")
            .set_timeout(baml.time.Duration.from_seconds(-1))
            .set_connect_timeout(baml.time.Duration.from_seconds(0))
    ).text();
    task.cancel();
    body
}

test "client_zero_timeout_is_no_limit" {
    assert.equal(client_zero_timeout_is_no_limit(), "body")
}

test "client_negative_timeout_is_no_limit" {
    assert.equal(client_negative_timeout_is_no_limit(), "body")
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

test "client_request_from_url_needs_a_method" {
    assert.equal(client_send_without_method(), "Invalid HTTP method '': the request has no method set")
}

// ─── Timeouts ────────────────────────────────────────────────────────────────
//
// The silent peer is a `baml.net.TcpListener` that never accepts: the kernel
// completes the TCP handshake, so the client connects and then hears nothing.
// The listener is closed after the request, so it outlives it.

// Labels the `Timeout` thrown by `call`: which deadline fired and the limit it
// reports.
function client_timeout_label(call: () -> string throws baml.errors.Io | baml.errors.Timeout | baml.errors.InvalidArgument) -> string {
    call() catch_all (e) {
        let t: baml.errors.Timeout => `${t.timeout_type}:${t.duration?.to_milliseconds() ?? -1n}`,
        _ => `other:${e.to_string()}`,
    }
}

// `fetch`'s `timeout` argument is a deadline for the whole request.
function client_fetch_timeout_fires() -> string {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    let label = client_timeout_label(() -> string {
        baml.http.fetch("http://" + addr + "/", timeout = baml.time.Duration.from_milliseconds(100n)).text()
    });
    listener.close();
    label
}

// `send` honors the request's own `timeout`.
function client_send_uses_request_timeout() -> string {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    let label = client_timeout_label(() -> string {
        baml.http.send(
            baml.http.Request.from_url("http://" + addr + "/")
                .set_method("GET")
                .set_timeout(baml.time.Duration.from_milliseconds(100))
        ).text()
    });
    listener.close();
    label
}

// `send`'s `timeout` argument wins over the request's own (an hour here).
function client_send_timeout_argument_overrides() -> string {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    let label = client_timeout_label(() -> string {
        baml.http.send(
            baml.http.Request.from_url("http://" + addr + "/")
                .set_method("GET")
                .set_timeout(baml.time.Duration.from_hours(1)),
            timeout = baml.time.Duration.from_milliseconds(150),
        ).text()
    });
    listener.close();
    label
}

// `send_sse` honors the request's own `timeout` while waiting for the response.
function client_send_sse_uses_request_timeout() -> string {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    let label = client_timeout_label(() -> string {
        baml.http.send_sse(
            baml.http.Request {
                method: "GET",
                url: "http://" + addr + "/",
                headers: {},
                body: "",
                timeout: baml.time.Duration.from_milliseconds(100),
            }
        );
        "stream opened"
    });
    listener.close();
    label
}

// The connect timeout covers the TLS handshake: TCP connects, but the peer never
// answers the ClientHello. The total is left at its default, so only the
// connect limit can fire.
function client_connect_timeout_includes_tls_handshake() -> string {
    let listener = baml.net.TcpListener.bind("127.0.0.1:0");
    let addr = listener.local_addr();
    let label = client_timeout_label(() -> string {
        baml.http.send(
            baml.http.Request.from_url("https://" + addr + "/")
                .set_method("GET")
                .set_connect_timeout(baml.time.Duration.from_milliseconds(100))
        ).text()
    });
    listener.close();
    label
}

test "client_fetch_timeout_fires" {
    assert.equal(client_fetch_timeout_fires(), "timeout:100")
}

test "client_send_uses_request_timeout" {
    assert.equal(client_send_uses_request_timeout(), "timeout:100")
}

test "client_send_timeout_argument_overrides_request_timeout" {
    assert.equal(client_send_timeout_argument_overrides(), "timeout:150")
}

test "client_send_sse_uses_request_timeout" {
    assert.equal(client_send_sse_uses_request_timeout(), "timeout:100")
}

test "client_connect_timeout_includes_tls_handshake" {
    assert.equal(client_connect_timeout_includes_tls_handshake(), "connect_timeout:100")
}

// ─── Connection reuse ────────────────────────────────────────────────────────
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
function client_counting_accept_loop(listener: baml.net.TcpListener, accepted: int[]) -> null {
    while (true) {
        let conn = listener.accept();
        accepted.push(1);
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
    let accepted: int[] = [];
    let server = spawn { client_counting_accept_loop(listener, accepted) };
    let ok_default = 0;
    for (let i = 0; i < 5; i += 1) {
        if (baml.http.fetch(url).text() == "ok") { ok_default += 1; }
        let req = baml.http.Request.from_url(url).set_method("GET");
        if (baml.http.send(req).text() == "ok") { ok_default += 1; }
    }
    let accepted_default = accepted.length();
    let ok_limits = 0;
    for (let i = 0; i < 3; i += 1) {
        let total = baml.time.Duration.from_seconds(7);
        if (baml.http.fetch(url, timeout = total).text() == "ok") { ok_limits += 1; }
        let req = baml.http.Request.from_url(url)
            .set_method("GET")
            .set_connect_timeout(baml.time.Duration.from_seconds(3));
        if (baml.http.send(req).text() == "ok") { ok_limits += 1; }
    }
    let accepted_limits = accepted.length();
    server.cancel();
    listener.close();
    ClientReuseOutcome {
        ok_default: ok_default,
        accepted_default: accepted_default,
        ok_limits: ok_limits,
        accepted_limits: accepted_limits,
    }
}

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

// ─── Redirects and request headers ───────────────────────────────────────────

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
    let seen: map<string, string>[] = [];
    let task = spawn {
        server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
            seen.push(req.headers);
            if (seen.length() == 1) {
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
        headers: request_headers,
        body: "",
    });
    response.text();
    task.cancel();
    ClientRedirectOutcome {
        response_url: response.url.replace(addr, "HOST"),
        first_referer: seen[0].get("referer"),
        first_accept: seen[0].get("accept"),
        next_referer: seen[1].get("referer")?.replace(addr, "HOST"),
        next_accept: seen[1].get("accept"),
        next_authorization: seen[1].get("authorization"),
    }
}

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

test "client_returns_a_redirect_to_an_invalid_url" {
    assert.equal(client_redirect_to_invalid_url(), "302:body")
}

// The message of the error that fetching `url` throws.
function client_fetch_error(url: string) -> string {
    baml.http.fetch(url, timeout = baml.time.Duration.from_milliseconds(200n)).text() catch_all (e) {
        let io: baml.errors.Io => io.message,
        let timeout: baml.errors.Timeout => timeout.message,
        _ => e.to_string(),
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

test "client_errors_hide_the_login" {
    for (let message in client_errors_for_urls_with_a_login()) {
        assert.is_true(message.length() > 0);
        assert.is_true(!message.includes("hunter2"))
    }
}
