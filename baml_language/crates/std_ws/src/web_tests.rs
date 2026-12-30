//! The host-`WebSocket` backend against an in-process fake host. Each test
//! runs in its own process under nextest, so the installed host is per test.

use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use baml_native_rt::host::{self, Host, OpId, Status};

use super::*;
use crate::{check_close_args, sendable_close_code};

/// Records every `ws_*` call; tests complete operations by hand.
#[derive(Default)]
struct FakeHost {
    unavailable: bool,
    opens: Mutex<Vec<(OpId, serde_json::Value)>>,
    cancels: Mutex<Vec<OpId>>,
    recvs: Mutex<Vec<(OpId, u32)>>,
    sends: Mutex<Vec<(u32, bool, Vec<u8>)>>,
    /// Sockets the host reports as closing or closed to `ws_send`.
    not_open: Mutex<Vec<u32>>,
    closes: Mutex<Vec<(u32, u16, String)>>,
    releases: Mutex<Vec<u32>>,
    /// Refuses the close codes a standard `WebSocket` refuses.
    only_app_close_codes: bool,
}

impl Host for FakeHost {
    fn ws_open(&self, op: OpId, request: &[u8]) -> bool {
        if self.unavailable {
            return false;
        }
        let json = serde_json::from_slice(request).expect("open request is JSON");
        self.opens.lock().unwrap().push((op, json));
        true
    }

    fn ws_cancel(&self, op: OpId) {
        self.cancels.lock().unwrap().push(op);
    }

    fn ws_recv(&self, op: OpId, socket: u32) {
        self.recvs.lock().unwrap().push((op, socket));
    }

    fn ws_send(&self, socket: u32, binary: bool, data: &[u8]) -> bool {
        if self.not_open.lock().unwrap().contains(&socket) {
            return false;
        }
        self.sends
            .lock()
            .unwrap()
            .push((socket, binary, data.to_vec()));
        true
    }

    fn ws_close(&self, socket: u32, code: u16, reason: &str) -> bool {
        if self.only_app_close_codes && code != 1000 && code < 3000 {
            return false;
        }
        self.closes
            .lock()
            .unwrap()
            .push((socket, code, reason.to_string()));
        true
    }

    fn ws_release(&self, socket: u32) {
        self.releases.lock().unwrap().push(socket);
    }
}

impl FakeHost {
    fn last_open(&self) -> (OpId, serde_json::Value) {
        self.opens.lock().unwrap().last().cloned().unwrap()
    }

    fn last_recv(&self) -> OpId {
        self.recvs.lock().unwrap().last().unwrap().0
    }

    fn recv_count(&self) -> usize {
        self.recvs.lock().unwrap().len()
    }
}

static FAKE_HOST_TEST_LOCK: Mutex<()> = Mutex::new(());

struct InstalledHost {
    fake: Arc<FakeHost>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl std::ops::Deref for InstalledHost {
    type Target = FakeHost;
    fn deref(&self) -> &Self::Target {
        &self.fake
    }
}

fn install() -> InstalledHost {
    install_host(FakeHost::default())
}

fn install_host(fake: FakeHost) -> InstalledHost {
    let guard = FAKE_HOST_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fake = Arc::new(fake);
    host::set_host(fake.clone());
    InstalledHost {
        fake,
        _guard: guard,
    }
}

fn deliver(op: OpId, status: Status, data: &[u8]) {
    assert!(host::complete(op, status as u32, data.to_vec()));
}

fn text_event(s: &str) -> Vec<u8> {
    let mut v = vec![EVENT_TEXT];
    v.extend_from_slice(s.as_bytes());
    v
}

fn binary_event(b: &[u8]) -> Vec<u8> {
    let mut v = vec![EVENT_BINARY];
    v.extend_from_slice(b);
    v
}

fn close_bytes(code: u16, clean: bool, reason: &str) -> Vec<u8> {
    let mut v = vec![EVENT_CLOSE];
    v.extend_from_slice(&code.to_le_bytes());
    v.push(u8::from(clean));
    v.extend_from_slice(reason.as_bytes());
    v
}

fn poll_once<F: Future>(fut: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    fut.poll(&mut Context::from_waker(Waker::noop()))
}

fn ready<F: Future>(fut: F) -> F::Output {
    match poll_once(pin!(fut)) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("future is pending"),
    }
}

struct Opened {
    inner: Socket,
}

impl Opened {
    /// `baml.ws.WebSocket.close`.
    fn close(&self, code: i64, reason: &str) -> Result<(), String> {
        self.inner.close(check_close_args(code, reason)?, reason)
    }
}

/// Opens a socket through the fake host and returns it with its handle.
fn open(fake: &FakeHost, handle: u32) -> Opened {
    let mut fut = pin!(connect(
        "ws://example.test/chat".to_string(),
        Vec::new(),
        None
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (op, _) = fake.last_open();
    deliver(op, Status::End, &handle.to_le_bytes());
    match poll_once(fut.as_mut()) {
        Poll::Ready(Ok(inner)) => Opened { inner },
        Poll::Ready(Err(e)) => panic!("connect failed: {e:?}"),
        Poll::Pending => panic!("connect is pending"),
    }
}

fn close_ev(code: u16, reason: &str) -> WsEvent {
    WsEvent::Close {
        code,
        reason: reason.to_string(),
    }
}

#[test]
fn open_request_encoding() {
    let fake = install();
    let mut fut = pin!(connect(
        "wss://user:p%40ss@example.test:9443/chat?q=1#frag".to_string(),
        vec![
            ("X-Key".to_string(), "a".to_string()),
            (
                "Proxy-Authorization".to_string(),
                "Basic secret".to_string()
            ),
            ("x-key".to_string(), "b".to_string()),
            ("X-Other".to_string(), "c".to_string()),
        ],
        Some(Duration::from_nanos(1_500_000_001)),
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (_, json) = fake.last_open();
    assert_eq!(
        json,
        serde_json::json!({
            "url": "wss://example.test:9443/chat?q=1",
            "headers": [["x-key", "b"], ["x-other", "c"], ["authorization", "Basic dXNlcjpwQHNz"]],
            "timeout_ms": 1501,
            "max_message_bytes": MAX_MESSAGE_BYTES,
        })
    );

    // An explicit Authorization header wins over the URL's userinfo (over wss://).
    let mut fut = pin!(connect(
        "wss://u:p@example.test/".to_string(),
        vec![("Authorization".to_string(), "Bearer t".to_string())],
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (_, json) = fake.last_open();
    assert_eq!(
        json,
        serde_json::json!({
            "url": "wss://example.test/",
            "headers": [["authorization", "Bearer t"]],
            "timeout_ms": null,
            "max_message_bytes": MAX_MESSAGE_BYTES,
        })
    );

    // Plaintext ws:// without credentials is allowed.
    let mut fut = pin!(connect(
        "ws://example.test/public".to_string(),
        vec![("X-Custom".to_string(), "ok".to_string())],
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());

    // Plaintext ws:// with credentials (URL userinfo, Authorization, or Cookie) is rejected.
    assert!(matches!(
        ready(connect(
            "ws://u:p@example.test/".to_string(),
            Vec::new(),
            None
        )),
        Err(WsConnectError::Io(_))
    ));
    assert!(matches!(
        ready(connect(
            "ws://example.test/".to_string(),
            vec![("Authorization".to_string(), "Bearer t".to_string())],
            None,
        )),
        Err(WsConnectError::Io(_))
    ));
    assert!(matches!(
        ready(connect(
            "ws://example.test/".to_string(),
            vec![("Cookie".to_string(), "sid=abc".to_string())],
            None,
        )),
        Err(WsConnectError::Io(_))
    ));
}

#[test]
fn invalid_urls_and_headers_fail_before_the_host() {
    let fake = install();
    let err = |url: &str, headers: Vec<(String, String)>| match ready(connect(
        url.to_string(),
        headers,
        None,
    )) {
        Err(WsConnectError::Io(m)) => m,
        other => panic!("expected Io for {url}: {:?}", other.err()),
    };
    assert_eq!(
        err("not a url", Vec::new()),
        "invalid WebSocket URL: relative URL without a base"
    );
    assert_eq!(
        err("http://example.test/", Vec::new()),
        "invalid WebSocket URL 'http://example.test/': unsupported scheme 'http'"
    );
    assert!(
        err("ws://", Vec::new()).starts_with("invalid WebSocket URL: "),
        "missing host"
    );
    assert!(
        err(
            "ws://example.test/",
            vec![("bad name".to_string(), "v".to_string())]
        )
        .starts_with("invalid WebSocket header name 'bad name': ")
    );
    assert!(
        err(
            "ws://example.test/",
            vec![("X-A".to_string(), "line\nbreak".to_string())]
        )
        .starts_with("invalid WebSocket header value for 'x-a': ")
    );
    assert!(fake.opens.lock().unwrap().is_empty());
}

#[test]
fn a_host_without_websocket_is_unavailable() {
    let fake = install_host(FakeHost {
        unavailable: true,
        ..FakeHost::default()
    });
    let res = ready(connect("ws://example.test/".to_string(), Vec::new(), None));
    assert_eq!(res.err(), Some(WsConnectError::Unavailable));
    // The operation was never started, so it is not cancelled.
    assert!(fake.cancels.lock().unwrap().is_empty());
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn connect_errors_and_timeouts() {
    let fake = install();
    let mut fut = pin!(connect("ws://127.0.0.1:1/".to_string(), Vec::new(), None));
    assert!(poll_once(fut.as_mut()).is_pending());
    deliver(fake.last_open().0, Status::Error, b"connection refused");
    assert_eq!(
        ready(fut).err(),
        Some(WsConnectError::Io(
            "WebSocket connect failed: connection refused".to_string()
        ))
    );

    let mut fut = pin!(connect(
        "ws://10.255.255.1/".to_string(),
        Vec::new(),
        Some(Duration::from_millis(50)),
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    deliver(fake.last_open().0, Status::Timeout, b"timeout");
    assert_eq!(
        ready(fut).err(),
        Some(WsConnectError::Timeout {
            message: "Connecting WebSocket to 'ws://10.255.255.1/' timed out".to_string(),
            duration: Duration::from_millis(50),
        })
    );

    // A handle of the wrong size, or 0, is an error.
    for bad in [&[1u8, 0, 0][..], &[0, 0, 0, 0]] {
        let mut fut = pin!(connect("ws://example.test/".to_string(), Vec::new(), None));
        assert!(poll_once(fut.as_mut()).is_pending());
        deliver(fake.last_open().0, Status::End, bad);
        assert_eq!(
            ready(fut).err(),
            Some(WsConnectError::Io(
                "WebSocket connect failed: the host returned an invalid socket handle".to_string()
            ))
        );
    }
    assert!(fake.cancels.lock().unwrap().is_empty());
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn cancelling_connect_cancels_or_releases_the_socket() {
    let fake = install();
    // Cancelled while connecting: the host abandons the connection.
    {
        let mut fut = Box::pin(connect("ws://example.test/".to_string(), Vec::new(), None));
        assert!(poll_once(fut.as_mut()).is_pending());
        let op = fake.last_open().0;
        drop(fut);
        assert_eq!(*fake.cancels.lock().unwrap(), vec![op]);
        assert!(!host::complete(
            op,
            Status::End as u32,
            7u32.to_le_bytes().to_vec()
        ));
    }
    // Cancelled after the host opened the socket but before the task took
    // it: the socket is released.
    {
        let mut fut = Box::pin(connect("ws://example.test/".to_string(), Vec::new(), None));
        assert!(poll_once(fut.as_mut()).is_pending());
        deliver(fake.last_open().0, Status::End, &9u32.to_le_bytes());
        drop(fut);
        assert_eq!(*fake.releases.lock().unwrap(), vec![9]);
        assert_eq!(fake.cancels.lock().unwrap().len(), 1);
    }
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn messages_arrive_in_order() {
    let fake = install();
    let ws = open(&fake, 5);
    let sock = &ws.inner;

    let mut next = Box::pin(sock.next());
    assert!(poll_once(next.as_mut()).is_pending());
    let op = fake.last_recv();
    assert_eq!(*fake.recvs.lock().unwrap(), vec![(op, 5)]);
    deliver(op, Status::End, &text_event("héllo"));
    assert_eq!(ready(next), Ok(WsEvent::Text("héllo".to_string())));

    let mut next = Box::pin(sock.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(
        fake.last_recv(),
        Status::End,
        &binary_event(&[0, 1, 2, 255]),
    );
    assert_eq!(ready(next), Ok(WsEvent::Binary(vec![0, 1, 2, 255])));

    // An empty text message and an empty binary message stay distinct.
    let mut next = Box::pin(sock.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::End, &text_event(""));
    assert_eq!(ready(next), Ok(WsEvent::Text(String::new())));
    let mut next = Box::pin(sock.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::End, &binary_event(&[]));
    assert_eq!(ready(next), Ok(WsEvent::Binary(Vec::new())));
    assert_eq!(fake.recv_count(), 4);
}

#[test]
fn a_dropped_next_does_not_lose_its_event() {
    let fake = install();
    let ws = open(&fake, 3);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    let op = fake.last_recv();
    // The host delivers, but the waiting task was cancelled first.
    drop(next);
    deliver(op, Status::End, &text_event("kept"));
    assert!(fake.cancels.lock().unwrap().is_empty());
    // The next call reads the same receive.
    assert_eq!(
        ready(ws.inner.next()),
        Ok(WsEvent::Text("kept".to_string()))
    );
    assert_eq!(fake.recv_count(), 1);
}

#[test]
fn concurrent_next_calls_share_one_receive() {
    let fake = install();
    let ws = open(&fake, 3);
    let mut a = Box::pin(ws.inner.next());
    let mut b = Box::pin(ws.inner.next());
    assert!(poll_once(a.as_mut()).is_pending());
    assert!(poll_once(b.as_mut()).is_pending());
    assert_eq!(fake.recv_count(), 1);
    deliver(fake.last_recv(), Status::End, &text_event("one"));
    assert_eq!(ready(a), Ok(WsEvent::Text("one".to_string())));
    // `b` starts the next receive.
    assert!(poll_once(b.as_mut()).is_pending());
    assert_eq!(fake.recv_count(), 2);
    deliver(fake.last_recv(), Status::End, &text_event("two"));
    assert_eq!(ready(b), Ok(WsEvent::Text("two".to_string())));
}

#[test]
fn close_during_a_pending_next() {
    let fake = install();
    let ws = open(&fake, 4);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    ws.close(1000, "bye").unwrap();
    assert_eq!(
        *fake.closes.lock().unwrap(),
        vec![(4, 1000, "bye".to_string())]
    );
    // A second close does nothing.
    ws.close(4000, "again").unwrap();
    assert_eq!(fake.closes.lock().unwrap().len(), 1);
    // Sends fail once close was called, without reaching the host.
    assert_eq!(
        ws.inner.send(false, b"late"),
        Err("WebSocket send failed: the connection is closed".to_string())
    );
    assert!(fake.sends.lock().unwrap().is_empty());

    deliver(
        fake.last_recv(),
        Status::End,
        &close_bytes(1000, true, "bye"),
    );
    assert_eq!(ready(next), Ok(close_ev(1000, "bye")));
    // Every later call returns the same event without asking the host.
    assert_eq!(ready(ws.inner.next()), Ok(close_ev(1000, "bye")));
    assert_eq!(ready(ws.inner.next()), Ok(close_ev(1000, "bye")));
    assert_eq!(fake.recv_count(), 1);
}

#[test]
fn peer_close_codes_pass_through() {
    let fake = install();
    let ws = open(&fake, 4);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    // A close frame without a code, as the browser reports it.
    deliver(fake.last_recv(), Status::End, &close_bytes(1005, true, ""));
    assert_eq!(ready(next), Ok(close_ev(1005, "")));
    // After the peer closed, close does nothing and send fails.
    ws.close(1000, "").unwrap();
    assert!(fake.closes.lock().unwrap().is_empty());
    assert!(ws.inner.send(true, b"x").is_err());
}

#[test]
fn send_reaches_the_host_until_it_reports_the_socket_closed() {
    let fake = install();
    let ws = open(&fake, 8);
    ws.inner.send(false, "hi".as_bytes()).unwrap();
    let big: Vec<u8> = (0..4 * 1024 * 1024).map(|i: u32| (i % 251) as u8).collect();
    ws.inner.send(true, &big).unwrap();
    {
        let sends = fake.sends.lock().unwrap();
        assert_eq!(sends[0], (8, false, b"hi".to_vec()));
        assert_eq!(sends[1].2.len(), big.len());
        assert!(sends[1].1);
    }
    // The peer closed: the host refuses the send before `next` saw it.
    fake.not_open.lock().unwrap().push(8);
    assert_eq!(
        ws.inner.send(false, b"x"),
        Err("WebSocket send failed: the connection is closed".to_string())
    );
}

#[test]
fn an_abrupt_disconnect_raises_once_then_reports_1006() {
    let fake = install();
    let ws = open(&fake, 2);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::End, &close_bytes(1006, false, ""));
    assert_eq!(
        ready(next),
        Err(
            "WebSocket receive failed: WebSocket protocol error: Connection reset without \
             closing handshake"
                .to_string()
        )
    );
    assert_eq!(ready(ws.inner.next()), Ok(close_ev(1006, "")));
    assert!(ws.inner.send(false, b"x").is_err());
    // An unclean close with another code is reported as it is.
    let ws = open(&fake, 3);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(
        fake.last_recv(),
        Status::End,
        &close_bytes(1002, false, "proto"),
    );
    assert_eq!(ready(next), Ok(close_ev(1002, "proto")));
}

#[test]
fn host_receive_errors_and_garbage_end_the_connection() {
    let fake = install();
    let ws = open(&fake, 2);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::Error, b"unknown socket");
    assert_eq!(
        ready(next),
        Err("WebSocket receive failed: unknown socket".to_string())
    );
    assert_eq!(ready(ws.inner.next()), Ok(close_ev(1006, "")));

    for (payload, expect) in [
        (vec![], "the host sent an empty event"),
        (vec![9, 1], "the host sent an invalid event (kind 9)"),
        (
            vec![EVENT_CLOSE, 0xe8],
            "the host sent an invalid event (kind 3)",
        ),
    ] {
        let ws = open(&fake, 2);
        let mut next = Box::pin(ws.inner.next());
        assert!(poll_once(next.as_mut()).is_pending());
        deliver(fake.last_recv(), Status::End, &payload);
        assert_eq!(
            ready(next),
            Err(format!("WebSocket receive failed: {expect}"))
        );
        assert_eq!(ready(ws.inner.next()), Ok(close_ev(1006, "")));
    }
    // Invalid UTF-8 in a text message is replaced, as `String::from_utf8_lossy` does.
    let ws = open(&fake, 2);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::End, &[EVENT_TEXT, b'a', 0xff]);
    assert_eq!(ready(next), Ok(WsEvent::Text("a\u{fffd}".to_string())));
}

#[test]
fn large_binary_messages() {
    let fake = install();
    let ws = open(&fake, 2);
    let big: Vec<u8> = (0..16 * 1024 * 1024)
        .map(|i: u32| (i % 253) as u8)
        .collect();
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    deliver(fake.last_recv(), Status::End, &binary_event(&big));
    assert_eq!(ready(next), Ok(WsEvent::Binary(big)));
}

/// Whether the host reports the message as too long or hands it over.
#[test]
fn a_message_over_the_limit_ends_the_connection_with_an_error() {
    let fake = install();
    let size = MAX_MESSAGE_BYTES + 1;
    let mut dropped = vec![EVENT_TOO_LONG];
    dropped.extend_from_slice(&u32::try_from(size).unwrap().to_le_bytes());
    for event in [dropped, binary_event(&vec![0; size])] {
        let ws = open(&fake, 2);
        let mut next = Box::pin(ws.inner.next());
        assert!(poll_once(next.as_mut()).is_pending());
        deliver(fake.last_recv(), Status::End, &event);
        assert_eq!(
            ready(next),
            Err(format!(
                "WebSocket receive failed: Space limit exceeded: Message too long: {size} > \
                 {MAX_MESSAGE_BYTES}"
            ))
        );
        assert_eq!(ready(ws.inner.next()), Ok(close_ev(1006, "")));
        assert!(ws.inner.send(false, b"x").is_err());
    }
    // Or the host would go on receiving.
    assert_eq!(fake.closes.lock().unwrap().len(), 2);
}

#[test]
fn dropping_the_socket_cancels_the_receive_and_releases_it() {
    let fake = install();
    let ws = open(&fake, 6);
    let mut next = Box::pin(ws.inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    let op = fake.last_recv();
    drop(next);
    drop(ws);
    assert_eq!(*fake.cancels.lock().unwrap(), vec![op]);
    assert_eq!(*fake.releases.lock().unwrap(), vec![6]);
    assert!(!host::complete(op, Status::End as u32, text_event("late")));
    assert_eq!(host::live_op_count(), 0);

    // Without a pending receive, only the release.
    let ws = open(&fake, 7);
    drop(ws);
    assert_eq!(*fake.releases.lock().unwrap(), vec![6, 7]);
    assert_eq!(fake.cancels.lock().unwrap().len(), 1);
}

#[test]
fn close_arguments_are_validated_like_native() {
    let fake = install();
    let ws = open(&fake, 1);
    for code in [
        -1,
        0,
        999,
        1004,
        1005,
        1006,
        1014,
        1015,
        1016,
        2999,
        5000,
        65_536,
        i64::MAX,
    ] {
        assert_eq!(
            ws.close(code, ""),
            Err(format!("{code} is not a valid WebSocket close code")),
        );
    }
    assert_eq!(
        ws.close(1000, &"x".repeat(124)),
        Err("WebSocket close reason is 124 bytes; a close frame carries at most 123".to_string())
    );
    // 123 bytes of multi-byte text is fine; 124 bytes is not, whatever the
    // character count.
    assert_eq!(
        ws.close(1000, &"é".repeat(62)),
        Err("WebSocket close reason is 124 bytes; a close frame carries at most 123".to_string())
    );
    assert!(fake.closes.lock().unwrap().is_empty());
    ws.close(1011, &"x".repeat(123)).unwrap();
    assert_eq!(fake.closes.lock().unwrap()[0].1, 1011);
}

#[test]
fn a_close_code_the_host_cannot_send_is_an_error_and_leaves_the_socket_open() {
    let fake = install_host(FakeHost {
        only_app_close_codes: true,
        ..FakeHost::default()
    });
    let ws = open(&fake, 1);
    let refused = ws.close(1011, "").unwrap_err();
    assert!(refused.contains("cannot send close code 1011"), "{refused}");
    ws.inner.send(false, b"still open").unwrap();
    ws.close(3001, "").unwrap();
    assert_eq!(fake.closes.lock().unwrap()[0].1, 3001);
}

/// The accepted codes are exactly those tungstenite (the native client)
/// allows an endpoint to send.
#[test]
fn sendable_close_codes_match_tungstenite() {
    use tungstenite::protocol::frame::coding::CloseCode;
    for code in 0..=u16::MAX {
        assert_eq!(
            sendable_close_code(i64::from(code)).is_some(),
            CloseCode::from(code).is_allowed(),
            "code {code}"
        );
    }
}

#[test]
fn connect_errors_redact_url_credentials() {
    let fake = install();
    let mut fut = pin!(connect(
        "wss://alice:s3cr3t-pass@example.test/ws#frag".to_string(),
        Vec::new(),
        Some(Duration::from_millis(25)),
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (op, _) = fake.last_open();
    deliver(op, Status::Timeout, b"");
    match ready(fut) {
        Err(WsConnectError::Timeout { message, duration }) => {
            assert_eq!(duration, Duration::from_millis(25));
            assert!(
                !message.contains("s3cr3t-pass") && !message.contains("alice"),
                "timeout message leaked credentials: {message}"
            );
            assert!(
                message.contains("wss://example.test/ws"),
                "expected clean endpoint in timeout message: {message}"
            );
        }
        Ok(_) => panic!("expected Timeout, got Ok"),
        Err(other) => panic!("expected Timeout, got {other:?}"),
    }

    // Invalid scheme and parse errors must also not echo credentials.
    let bad_scheme = crate::validate_ws_url("https://bob:topsecret@example.test/ws").unwrap_err();
    assert!(
        !bad_scheme.contains("topsecret") && !bad_scheme.contains("bob"),
        "bad-scheme error leaked credentials: {bad_scheme}"
    );
    let bad_parse = crate::validate_ws_url("not a url://bob:topsecret@").unwrap_err();
    assert!(
        !bad_parse.contains("topsecret") && !bad_parse.contains("bob"),
        "parse error leaked credentials: {bad_parse}"
    );
}
