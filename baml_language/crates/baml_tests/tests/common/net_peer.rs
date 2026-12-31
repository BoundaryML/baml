//! An HTTP and WebSocket peer on a loopback port, for programs that check what
//! `baml.http` and `baml.ws` do with it.

use std::{
    io::{Read as _, Write as _},
    net::{SocketAddr, TcpListener, TcpStream},
};

use tungstenite::{Message, handshake::server};

/// Serves until the test process ends.
pub(crate) struct NetPeer {
    pub(crate) addr: SocketAddr,
}

impl NetPeer {
    pub(crate) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the peer");
        let addr = listener.local_addr().expect("the peer's address");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || serve(stream));
            }
        });
        Self { addr }
    }
}

/// Over HTTP:
/// - `/big/N`: a body of N bytes
/// - `/loop/N`: N redirects, then `/echo`
/// - `/nowhere`: a redirect with an empty `Location`
/// - `/headers`: the request's `x-` headers
/// - `/header`: `x-text` holds UTF-8
/// - anything else: the request's method, path and body
fn serve(mut stream: TcpStream) {
    // Only a look, because the WebSocket handshake reads the request itself. The
    // request line may arrive in parts.
    let mut peeked = [0; 512];
    let line = loop {
        match stream.peek(&mut peeked) {
            Ok(n) if n == peeked.len() || peeked[..n].contains(&b'\n') => {
                break String::from_utf8_lossy(&peeked[..n]).into_owned();
            }
            Ok(1..) => std::thread::sleep(std::time::Duration::from_millis(1)),
            _ => return,
        }
    };
    let path = line.split(' ').nth(1).unwrap_or("/").to_string();
    if path.starts_with("/ws/") {
        serve_websocket(stream, &path);
        return;
    }
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    // Read the body even where the answer does not need it: closing a socket that
    // has unread bytes resets the connection on macOS and Windows.
    let sent = String::from_utf8_lossy(&head)
        .to_ascii_lowercase()
        .split("content-length: ")
        .nth(1)
        .and_then(|rest| rest.lines().next()?.parse().ok())
        .unwrap_or(0);
    let mut received = vec![0; sent];
    if stream.read_exact(&mut received).is_err() {
        return;
    }
    let number = |prefix| {
        path.strip_prefix(prefix)
            .and_then(|n| n.parse::<usize>().ok())
    };
    let mut status = "200 OK";
    let mut header = String::new();
    let mut body = Vec::new();
    if let Some(size) = number("/big/") {
        body = vec![b'x'; size];
    } else if let Some(left) = number("/loop/") {
        status = "302 Found";
        header = match left {
            0 | 1 => "location: /echo\r\n".to_string(),
            _ => format!("location: /loop/{}\r\n", left - 1),
        };
    } else if path == "/nowhere" {
        status = "302 Found";
        header = "location:\r\n".to_string();
    } else if path == "/headers" {
        let head = String::from_utf8_lossy(&head).into_owned();
        let sent = head
            .lines()
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .filter(|(name, _)| name.starts_with("x-"))
            .map(|(name, value)| format!("{name}: {value}"));
        body = sent.collect::<Vec<_>>().join("\n").into_bytes();
    } else if path == "/header" {
        header = "x-text: héllo ✓\r\n".to_string();
    } else {
        let method = line.split(' ').next().unwrap_or_default();
        body = format!("{method} {path} ").into_bytes();
        body.extend(received);
    }
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\n{header}connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}

/// Over WebSocket, `/ws/big/N` sends one message of N bytes, `/ws/bom` text
/// that starts with U+FEFF, `/ws/length` answers a text with its length in
/// bytes, and `/ws/refuse` answers 404.
fn serve_websocket(stream: TcpStream, path: &str) {
    #[allow(clippy::result_large_err)]
    fn accept(
        request: &server::Request,
        response: server::Response,
    ) -> Result<server::Response, server::ErrorResponse> {
        if request.uri().path() == "/ws/refuse" {
            let mut refusal = server::ErrorResponse::new(None);
            *refusal.status_mut() = tungstenite::http::StatusCode::NOT_FOUND;
            return Err(refusal);
        }
        Ok(response)
    }
    let Ok(mut socket) = tungstenite::accept_hdr(stream, accept) else {
        return;
    };
    let first = match path.strip_prefix("/ws/big/") {
        Some(size) => Some("x".repeat(size.parse().unwrap_or(0))),
        None => (path == "/ws/bom").then(|| "\u{feff}ab".to_string()),
    };
    if let Some(text) = first
        && socket.send(Message::text(text)).is_err()
    {
        return;
    }
    while let Ok(message) = socket.read() {
        if path == "/ws/length" && message.is_text() {
            let _ = socket.send(Message::text(message.len().to_string()));
        }
    }
}
