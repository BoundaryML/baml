//! `baml.http` and `baml.ws` against a server on this machine.

use std::{net::TcpListener, sync::LazyLock};

use crate::{Program, WASM, WASM_FULL, json, net_peer::NetPeer, prints, throws};

/// The addresses a program finds in its environment: a server, and a port
/// where nothing listens.
pub(crate) fn servers() -> [(&'static str, &'static str); 2] {
    static ADDRS: LazyLock<(String, String)> = LazyLock::new(|| {
        let closed = TcpListener::bind("127.0.0.1:0").expect("bind a port to close");
        let closed = closed.local_addr().expect("its address").to_string();
        (NetPeer::start().addr.to_string(), closed)
    });
    [("PARITY_PEER", &ADDRS.0), ("PARITY_CLOSED", &ADDRS.1)]
}

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function peer() -> string { baml.env.get("PARITY_PEER") ?? "" }
function send(method: string, path: string, body: string) -> string {
    baml.http.send(baml.http.Request.from_url(`http://${peer()}${path}`).set_method(method).set_body(body)).text()
}
function status(path: string) -> int { baml.http.fetch(`http://${peer()}${path}`).status_code }
function with_header(name: string, value: string) -> string {
    let req = baml.http.Request.from_url(`http://${peer()}/headers`).set_headers({ name: value });
    baml.http.send(req).text()
}
function response_header() -> string { baml.http.fetch(`http://${peer()}/header`).headers["x-text"] ?? "none" }
function refused() -> string { baml.http.fetch(`http://${baml.env.get("PARITY_CLOSED") ?? ""}/`).text() }
function scheme() -> string { baml.http.fetch("ftp://bob:hunter2@127.0.0.1/").text() }

function ws(path: string, text: string) -> string {
    let socket = baml.ws.connect(`ws://${peer()}${path}`, { });
    socket.send(text);
    match (socket.next()) {
        let text: string => `text ${text}`,
        let event: baml.ws.CloseEvent => `closed ${event.code} ${event.reason}`,
        _ => "binary",
    }
}
function ws_close(code: int) -> string {
    let socket = baml.ws.connect(`ws://${peer()}/ws/quiet`, { });
    socket.close(code, "bye");
    match (socket.next()) {
        let event: baml.ws.CloseEvent => `closed ${event.code} ${event.reason}`,
        _ => "message",
    }
}
"#,
    wasm: WASM_FULL,
    rows: &[
        json!("send", r#"{"method":"get","path":"/a b","body":""}"#, prints("GET /a%20b ")),
        json!("send", r#"{"method":"POST","path":"/é","body":"é"}"#, prints("POST /%C3%A9 é")),
        json!("send", r#"{"method":"GET","path":"/x","body":"b"}"#, prints("GET /x b")).known(
            WASM,
            throws("GET/HEAD method cannot have body"),
            "fetch refuses a body there",
        ),
        json!("send", r#"{"method":"POST","path":"/loop/10","body":"b"}"#, prints("GET /echo ")),
        json!("status", r#"{"path":"/loop/11"}"#, throws("exceeded maximum redirects (10)")),
        // A redirect that names no place is an answer.
        json!("status", r#"{"path":"/nowhere"}"#, prints("302")),
        json!("with_header", r#"{"name":"X-A","value":"é✓"}"#, prints("x-a: é✓")),
        json!("with_header", r#"{"name":"x a","value":"v"}"#, throws("Invalid HTTP header name")),
        json!("response_header", "{}", prints("héllo ✓")),
        json!("refused", "{}", throws("onnection refused")).known(
            WASM,
            throws("ECONNREFUSED"),
            "gives the reason in Node's words",
        ),
        json!("scheme", "{}", throws("'ftp://127.0.0.1/' failed: unsupported URL scheme 'ftp'")),
        json!("ws", r#"{"path":"/ws/length","text":"\ufeffab"}"#, prints("text 5")),
        json!("ws", r#"{"path":"/ws/bom","text":""}"#, prints("text \u{feff}ab")).known(
            WASM,
            prints("text ab"),
            "Node's WebSocket drops a leading U+FEFF",
        ),
        json!("ws", r#"{"path":"/ws/refuse","text":""}"#, throws("404")).known(
            WASM,
            throws("non-101 status code"),
            "a WebSocket does not say why it was refused",
        ),
        json!("ws_close", r#"{"code":1000}"#, prints("closed 1000 bye")),
        json!("ws_close", r#"{"code":3001}"#, prints("closed 3001 bye")),
        json!("ws_close", r#"{"code":1005}"#, throws("1005 is not a valid WebSocket close code")),
        json!("ws_close", r#"{"code":1011}"#, prints("closed 1011 bye")).known(
            WASM,
            throws("cannot send close code 1011"),
            "a WebSocket sends only 1000 and 3000 to 4999",
        ),
    ],
};
