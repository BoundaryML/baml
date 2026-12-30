//! An HTTP and WebSocket peer on a loopback port, for programs that check what
//! `baml.http` and `baml.ws` do with it.

use std::{
    io::{Read as _, Write as _},
    net::{SocketAddr, TcpListener, TcpStream},
};

use tungstenite::{Message, handshake::server};

/// Serves until the test process ends.
pub struct NetPeer {
    pub addr: SocketAddr,
}

impl NetPeer {
    pub fn start() -> Self {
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

/// `/big/N` over HTTP is a body of N bytes, and over WebSocket one message.
fn serve(mut stream: TcpStream) {
    let mut peeked = [0; 512];
    let Ok(n) = stream.peek(&mut peeked) else {
        return;
    };
    let line = String::from_utf8_lossy(&peeked[..n]).into_owned();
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
    let size = path
        .strip_prefix("/big/")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n"
    );
    let _ = stream.write_all(&vec![b'x'; size]);
}

fn serve_websocket(stream: TcpStream, path: &str) {
    #[allow(clippy::result_large_err, clippy::unnecessary_wraps)]
    fn accept(
        _: &server::Request,
        response: server::Response,
    ) -> Result<server::Response, server::ErrorResponse> {
        Ok(response)
    }
    let Ok(mut socket) = tungstenite::accept_hdr(stream, accept) else {
        return;
    };
    if let Some(size) = path.strip_prefix("/ws/big/").and_then(|n| n.parse().ok())
        && socket.send(Message::text("x".repeat(size))).is_err()
    {
        return;
    }
    while socket.read().is_ok() {}
}
