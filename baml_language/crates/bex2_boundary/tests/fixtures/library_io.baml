// Real I/O through the library (tests/library_e2e.rs, "Real I/O"): files,
// HTTP, TCP, WebSocket, handles kept across calls. Every address is a
// loopback server the test starts.

// ---- files ----

function write_file(path: string, content: string) -> int {
    baml.fs.write(path, content)
}

function read_file(path: string) -> string {
    baml.fs.read(path)
}

// A file kept open across calls: opened in one, read in a second, closed in
// a third.
function open_file(path: string) -> baml.fs.File {
    baml.fs.open(path, "r")
}

function file_text(f: baml.fs.File) -> string {
    f.text()
}

// The same file back: it crosses with the id it already has.
function file_same(f: baml.fs.File) -> baml.fs.File {
    f
}

function file_close(f: baml.fs.File) -> null {
    f.close()
}

// ---- HTTP ----

// "status x-test body", read inside BAML (a Response crosses as a handle).
function http_get(url: string) -> string {
    own r = baml.http.fetch(url);
    own tag = r.headers["x-test"] ?? "-";
    r.status_code.to_string() + " " + tag + " " + r.text()
}

function http_get_timeout(url: string, ms: int) -> string {
    own r = baml.http.fetch(url, timeout = baml.time.Duration.from_milliseconds(ms));
    r.status_code.to_string() + " " + r.text()
}

// A POST with a header and a body, echoed back by the test's server.
function http_post(url: string, body: string) -> string {
    own req = baml.http.Request.from_url(url)
        .set_method("POST")
        .set_headers({ "x-sent": "yes" })
        .set_body(body);
    own r = baml.http.send(req);
    r.status_code.to_string() + " " + r.text()
}

// The response itself, kept on the BAML side; read in later calls.
function http_response(url: string) -> baml.http.Response {
    baml.http.fetch(url)
}

function response_status(r: baml.http.Response) -> int {
    r.status_code
}

function response_text(r: baml.http.Response) -> string {
    r.text()
}

// ---- TCP ----

// Connects, writes `msg`, reads back as many bytes.
function tcp_echo(addr: string, msg: string) -> string {
    own s = baml.net.TcpStream.connect(addr);
    own _ = s.write(msg);
    own want = msg.to_utf8().length();
    own got = "";
    while (got.to_utf8().length() < want) {
        own chunk = s.read(want);
        match (chunk) {
            null => { break; },
            own b: uint8array => { got = got + string.from_utf8(b); },
        }
    }
    s.close();
    got
}

// A connection kept open across calls.
function tcp_connect(addr: string) -> baml.net.TcpStream {
    baml.net.TcpStream.connect(addr)
}

function tcp_send(s: baml.net.TcpStream, msg: string) -> int {
    s.write(msg)
}

function tcp_recv(s: baml.net.TcpStream, limit: int) -> string {
    match (s.read(limit)) {
        null => "<eof>",
        own b: uint8array => string.from_utf8(b),
    }
}

function tcp_close(s: baml.net.TcpStream) -> null {
    s.close()
}

// Blocks in a read the test's server never answers (for cancel and
// deadlines).
function tcp_read_blocking(addr: string) -> string {
    own s = baml.net.TcpStream.connect(addr);
    match (s.read(16)) {
        null => "<eof>",
        own b: uint8array => string.from_utf8(b),
    }
}

// A listener in BAML: accepts one connection, reads up to 64 bytes, writes
// them back upper-cased with a prefix, and returns what it read.
function tcp_listen(addr: string) -> baml.net.TcpListener {
    baml.net.TcpListener.bind(addr)
}

function tcp_accept_once(l: baml.net.TcpListener) -> string {
    own conn = l.accept();
    own got = match (conn.read(64)) {
        null => "",
        own b: uint8array => string.from_utf8(b),
    };
    own _ = conn.write("got " + got);
    conn.close();
    got
}

function tcp_listener_close(l: baml.net.TcpListener) -> null {
    l.close()
}

// ---- WebSocket ----

// A text frame and a binary frame echoed by the test's server, then a close.
function ws_echo(url: string, msg: string) -> string {
    own socket = baml.ws.connect(url, { });
    socket.send(msg);
    own text = match (socket.next()) {
        own s: string => "text " + s,
        _ => "not text",
    };
    socket.send(msg.to_utf8());
    own binary = match (socket.next()) {
        own b: uint8array => "binary " + b.to_hex(),
        _ => "not binary",
    };
    socket.close(1000, "done");
    text + ", " + binary
}
