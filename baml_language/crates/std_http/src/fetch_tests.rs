//! Host-fetch behaviour against an in-process fake host. Each test runs in
//! its own process under nextest, so the installed host is per test.

// Links the definitions of the `baml_native_rt_*` hooks this code reaches.
#[cfg(not(target_family = "wasm"))]
extern crate bex2_runtime;

use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use baml_native_rt::host::{self, Host, OpId, Status};

use super::{decode_response_head, test_client::*};
use crate::sse::{SseEvent, SseParser, encode_sse_batch};

/// Records requests and aborts; tests complete operations by hand.
#[derive(Default)]
struct FakeHost {
    started: Mutex<Vec<(OpId, Vec<u8>)>>,
    aborted: Mutex<Vec<OpId>>,
}

impl Host for FakeHost {
    fn http_start(&self, op: OpId, request: &[u8]) {
        self.started.lock().unwrap().push((op, request.to_vec()));
    }

    fn http_abort(&self, op: OpId) {
        self.aborted.lock().unwrap().push(op);
    }
}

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
    let guard = FAKE_HOST_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fake = Arc::new(FakeHost::default());
    host::set_host(fake.clone());
    InstalledHost {
        fake,
        _guard: guard,
    }
}

impl FakeHost {
    fn last(&self) -> (OpId, serde_json::Value, Vec<u8>) {
        let (op, req) = self.started.lock().unwrap().last().cloned().unwrap();
        let len = u32::from_le_bytes(req[..4].try_into().unwrap()) as usize;
        let json = serde_json::from_slice(&req[4..4 + len]).unwrap();
        (op, json, req[4 + len..].to_vec())
    }
}

fn send(op: OpId, status: Status, data: &[u8]) {
    assert!(host::complete(op, status as u32, data.to_vec()));
}

fn head(status: i64, headers: &[(&str, &str)]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "status": status,
        "url": "https://example.test/final",
        "headers": headers.iter().map(|(k, v)| [k, v]).collect::<Vec<_>>(),
    }))
    .unwrap()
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

fn get(url: &str) -> impl Future<Output = Result<ClientResponse, HttpRequestError>> {
    execute_http_request(Method::GET, url.to_string(), Vec::new(), None, None, None)
}

#[test]
fn request_encoding_and_response_head() {
    let fake = install();
    let mut fut = pin!(execute_http_request(
        Method::POST,
        "https://example.test/api?q=1".to_string(),
        vec![("X-Key".to_string(), "v".to_string())],
        Some("payload".to_string()),
        Some(Duration::from_millis(1500)),
        Some(Duration::from_nanos(1)),
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (op, json, body) = fake.last();
    assert_eq!(
        json,
        serde_json::json!({
            "method": "POST",
            "url": "https://example.test/api?q=1",
            "headers": [["X-Key", "v"], ["accept", "*/*"]],
            "timeout_ms": 1500,
            "connect_timeout_ms": 1,
        })
    );
    assert_eq!(body, b"payload");

    send(
        op,
        Status::Data,
        &head(
            201,
            &[
                ("Content-Type", "text/plain"),
                ("set-cookie", "a"),
                ("Set-Cookie", "b"),
            ],
        ),
    );
    let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
        panic!("expected the response head");
    };
    assert_eq!(resp.status_code, 201);
    assert_eq!(resp.url, "https://example.test/final");
    assert_eq!(
        resp.headers,
        [
            ("content-type".to_string(), "text/plain".to_string()),
            ("set-cookie".to_string(), "a, b".to_string()),
        ]
    );

    let state = Arc::new(Mutex::new(resp.body));
    let mut body = pin!(consume_response_bytes(Arc::clone(&state)));
    assert!(poll_once(body.as_mut()).is_pending());
    send(op, Status::Data, b"hello ");
    send(op, Status::Data, b"world");
    assert!(poll_once(body.as_mut()).is_pending());
    send(op, Status::End, b"");
    let Poll::Ready(Ok((bytes, buffered))) = poll_once(body.as_mut()) else {
        panic!("expected the body");
    };
    assert_eq!(bytes, b"hello world");
    assert!(!buffered);
    // A second read reports the body as consumed.
    assert_eq!(
        ready(consume_response_bytes(state)).err(),
        Some(HttpRequestError::Io(
            "Response body has already been consumed".to_string()
        ))
    );
    assert!(fake.aborted.lock().unwrap().is_empty());
    assert_eq!(host::live_op_count(), 0);
}

/// The host says the response is `example.test`'s, although `a.test` was asked.
#[test]
fn credentials_do_not_follow_a_redirect_the_host_made() {
    let fake = install();
    let mut fut = pin!(execute_http_request(
        Method::GET,
        "https://a.test/".to_string(),
        vec![("X-Api-Key".to_string(), "s".to_string())],
        None,
        None,
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (op, json, _) = fake.last();
    assert_eq!(json["headers"][0][0], "X-Api-Key");
    send(op, Status::Data, &head(302, &[("location", "/next")]));
    assert!(poll_once(fut.as_mut()).is_pending());
    let (op, json, _) = fake.last();
    assert_eq!(json["url"], "https://example.test/next");
    assert_eq!(
        json["headers"],
        serde_json::json!([["referer", "https://example.test/final"], ["accept", "*/*"]])
    );

    // A redirect that names no place is an answer.
    send(op, Status::Data, &head(302, &[("location", "")]));
    let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
        panic!("expected the response head");
    };
    assert_eq!(resp.status_code, 302);
}

#[test]
fn errors_and_timeouts_match_the_native_messages() {
    let fake = install();

    let mut fut = pin!(get("https://example.test/"));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(fake.last().0, Status::Error, b"TypeError: Failed to fetch");
    assert_eq!(
        ready(fut).err(),
        Some(HttpRequestError::Io(
            "HTTP request to 'https://example.test/' failed: TypeError: Failed to fetch"
                .to_string()
        ))
    );

    let mut fut = pin!(execute_http_request(
        Method::GET,
        "https://example.test/slow".to_string(),
        Vec::new(),
        None,
        Some(Duration::from_secs(2)),
        Some(Duration::from_secs(1)),
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(fake.last().0, Status::Timeout, b"connect_timeout");
    assert_eq!(
        ready(fut).err(),
        Some(HttpRequestError::Timeout {
            message: "HTTP request to 'https://example.test/slow' timed out".to_string(),
            duration: Some(Duration::from_secs(1)),
            timeout_type: "connect_timeout",
        })
    );

    let mut fut = pin!(execute_http_request(
        Method::GET,
        "https://example.test/slow".to_string(),
        Vec::new(),
        None,
        Some(Duration::from_secs(2)),
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(fake.last().0, Status::Timeout, b"timeout");
    assert!(matches!(
        ready(fut),
        Err(HttpRequestError::Timeout {
            duration: Some(d),
            timeout_type: "timeout",
            ..
        }) if d == Duration::from_secs(2)
    ));

    // Errors detected before the host is called.
    assert!(matches!(
        ready(get("not a url")),
        Err(HttpRequestError::Io(m)) if m.starts_with("Failed to build HTTP request for 'not a url'")
    ));
    assert_eq!(
        ready(get("ftp://example.test/x")).err(),
        Some(HttpRequestError::Io(
            "HTTP request to 'ftp://example.test/x' failed: unsupported URL scheme 'ftp'"
                .to_string()
        ))
    );
    assert!(matches!(
        ready(execute_http_request(
            Method::GET,
            "https://example.test/".to_string(),
            vec![("bad header".to_string(), "v".to_string())],
            None,
            None,
            None
        )),
        Err(HttpRequestError::Io(m)) if m.starts_with("Invalid HTTP header name 'bad header'")
    ));

    // A malformed head is an Io error; so is End before any head.
    let mut fut = pin!(get("https://example.test/"));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(fake.last().0, Status::Data, b"{\"status\":0}");
    assert!(
        matches!(ready(fut), Err(HttpRequestError::Io(m)) if m.contains("invalid response head"))
    );
    let mut fut = pin!(get("https://example.test/"));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(fake.last().0, Status::End, b"");
    assert!(matches!(ready(fut), Err(HttpRequestError::Io(m)) if m.contains("without a response")));
}

#[test]
fn body_errors_and_timeouts() {
    let fake = install();
    for (status, payload, expected) in [
        (
            Status::Error,
            &b"network reset"[..],
            HttpRequestError::Io("Failed to read HTTP response body: network reset".to_string()),
        ),
        (
            Status::Timeout,
            &b"timeout"[..],
            HttpRequestError::Timeout {
                message: "HTTP response body read timed out".to_string(),
                duration: None,
                timeout_type: "timeout",
            },
        ),
    ] {
        let mut fut = pin!(get("https://example.test/"));
        assert!(poll_once(fut.as_mut()).is_pending());
        let op = fake.last().0;
        send(op, Status::Data, &head(200, &[]));
        let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
            panic!("expected the head");
        };
        let mut body = pin!(consume_response_bytes(Arc::new(Mutex::new(resp.body))));
        send(op, Status::Data, b"partial");
        send(op, status, payload);
        assert_eq!(ready(body.as_mut()).err(), Some(expected));
    }
    assert!(fake.aborted.lock().unwrap().is_empty());
}

#[test]
fn dropping_the_request_aborts_and_late_completions_are_ignored() {
    let fake = install();
    let mut fut = Box::pin(get("https://example.test/"));
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = fake.last().0;
    drop(fut);
    assert_eq!(*fake.aborted.lock().unwrap(), [op]);
    assert!(!host::complete(op, Status::Data as u32, head(200, &[])));
    assert_eq!(host::live_op_count(), 0);

    // Dropping an unread live body aborts too.
    let mut fut = pin!(get("https://example.test/"));
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = fake.last().0;
    send(op, Status::Data, &head(200, &[]));
    let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
        panic!("expected the head");
    };
    drop(resp);
    assert_eq!(fake.aborted.lock().unwrap().last(), Some(&op));
    assert!(!host::complete(op, Status::Data as u32, b"late".to_vec()));
}

#[test]
fn sse_parser_follows_the_event_stream_rules() {
    let mut p = SseParser::default();
    let r1 = p.feed(b": comment\nevent: greet\ndata: a\ndata:b\nid: 7\n\ndata: x\r");
    assert!(r1.error.is_none());
    let mut events = r1.events;
    let r2 = p.feed(b"\n\r\nretry: 5\ndata\n\n");
    assert!(r2.error.is_none());
    events.extend(r2.events);
    let r3 = p.feed(b"data: tail");
    assert!(r3.error.is_none());
    events.extend(r3.events);
    let r4 = p.finish();
    assert!(r4.error.is_none());
    events.extend(r4.events);
    let id7: Option<Arc<str>> = Some(Arc::from("7"));
    assert_eq!(
        events,
        [
            SseEvent {
                event: "greet".to_string(),
                data: "a\nb".to_string(),
                id: id7.clone()
            },
            SseEvent {
                event: "message".to_string(),
                data: "x".to_string(),
                id: id7.clone()
            },
            SseEvent {
                event: "message".to_string(),
                data: String::new(),
                id: id7.clone()
            },
            SseEvent {
                event: "message".to_string(),
                data: "tail".to_string(),
                id: id7
            },
        ]
    );
    assert_eq!(
        encode_sse_batch(&events[..1]),
        r#"[{"event":"greet","data":"a\nb","id":"7"}]"#
    );
}

fn open_stream(fake: &FakeHost) -> (OpId, SseReader) {
    let mut fut = pin!(open_sse(
        Method::POST,
        "https://example.test/stream".to_string(),
        Vec::new(),
        "{}".to_string(),
        None,
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = fake.last().0;
    send(
        op,
        Status::Data,
        &head(200, &[("content-type", "text/event-stream")]),
    );
    let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
        panic!("expected the stream to open");
    };
    (op, SseReader::new(resp.body, &resp.headers))
}

#[test]
fn sse_stream_delivers_batches_incrementally() {
    let fake = install();
    let (op, inner) = open_stream(&fake);

    let mut next = Box::pin(inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    send(op, Status::Data, b"data: one\n\ndata: tw");
    let Poll::Ready(Ok(Some(batch))) = poll_once(next.as_mut()) else {
        panic!("expected the first batch");
    };
    drop(next);
    assert_eq!(batch, r#"[{"event":"message","data":"one","id":null}]"#);

    // Two events in one chunk arrive as one batch.
    send(op, Status::Data, b"o\n\ndata: three\n\n");
    assert_eq!(
        ready(inner.next()).unwrap().unwrap(),
        r#"[{"event":"message","data":"two","id":null},{"event":"message","data":"three","id":null}]"#
    );

    // A pending event without the blank line is flushed at End.
    send(op, Status::Data, b"data: last");
    send(op, Status::End, b"");
    assert_eq!(
        ready(inner.next()).unwrap().unwrap(),
        r#"[{"event":"message","data":"last","id":null}]"#
    );
    assert_eq!(ready(inner.next()).unwrap(), None);
    assert_eq!(ready(inner.next()).unwrap(), None);
    assert!(fake.aborted.lock().unwrap().is_empty());
}

#[test]
fn sse_stream_errors_after_delivering_received_events() {
    let fake = install();
    let (op, inner) = open_stream(&fake);
    send(op, Status::Data, b"data: ok\n\n");
    send(op, Status::Error, b"connection lost");
    assert_eq!(
        ready(inner.next()).unwrap().unwrap(),
        r#"[{"event":"message","data":"ok","id":null}]"#
    );
    assert_eq!(
        ready(inner.next()).err(),
        Some(HttpRequestError::Io(
            "Failed to read SSE stream: connection lost".to_string()
        ))
    );
    assert_eq!(ready(inner.next()).unwrap(), None);
}

#[test]
fn sse_close_aborts_the_request() {
    let fake = install();
    let (op, inner) = open_stream(&fake);
    send(op, Status::Data, b"data: unread\n\n");
    inner.close();
    assert_eq!(*fake.aborted.lock().unwrap(), [op]);
    assert_eq!(ready(inner.next()).unwrap(), None);
    assert!(!host::complete(
        op,
        Status::Data as u32,
        b"data: late\n\n".to_vec()
    ));
}

#[test]
fn sse_non_success_status_is_an_io_error_with_the_body() {
    let fake = install();
    let mut fut = pin!(open_sse(
        Method::POST,
        "https://example.test/stream".to_string(),
        Vec::new(),
        String::new(),
        None,
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = fake.last().0;
    send(op, Status::Data, &head(429, &[]));
    assert!(poll_once(fut.as_mut()).is_pending());
    send(op, Status::Data, b"rate limited");
    send(op, Status::End, b"");
    assert_eq!(
        ready(fut).err(),
        Some(HttpRequestError::Io(
            "SSE request failed with status 429: rate limited".to_string()
        ))
    );
}

#[test]
fn buffered_sse_body_is_parsed_at_once() {
    let inner = SseReader::new(BodyState::Buffered(b"data: a\n\ndata: b".to_vec()), &[]);
    assert_eq!(
        ready(inner.next()).unwrap().unwrap(),
        r#"[{"event":"message","data":"a","id":null},{"event":"message","data":"b","id":null}]"#
    );
    assert_eq!(ready(inner.next()).unwrap(), None);
}

#[test]
fn sse_parser_handles_large_chunked_line_and_split_crlf() {
    let mut parser = crate::sse::SseParser::default();
    let r = parser.feed(b"data: ");
    assert!(r.error.is_none() && r.events.is_empty());
    // Feed 256 KiB in 256-byte chunks: with O(n) scan_pos this completes in < 10ms.
    let chunk = vec![b'x'; 256];
    for _ in 0..1024 {
        let r = parser.feed(&chunk);
        assert!(r.error.is_none() && r.events.is_empty());
    }
    // Split `\r\n` across chunk boundary right after the huge line.
    let r = parser.feed(b"\r");
    assert!(r.error.is_none() && r.events.is_empty());
    let r = parser.feed(b"\n");
    assert!(r.error.is_none() && r.events.is_empty());
    let r = parser.feed(b"\n");
    assert!(r.error.is_none());
    assert_eq!(r.events.len(), 1);
    assert_eq!(r.events[0].data.len(), 256 * 1024);
    assert!(r.events[0].data.bytes().all(|b| b == b'x'));
}

#[test]
fn sse_parser_rejects_unbounded_line_and_event_overflow() {
    // 1. Exact MAX_SSE_LINE_BYTES followed by a trailing `\r` across a chunk boundary succeeds.
    let mut p_exact = crate::sse::SseParser::default();
    let mut exact = vec![b'a'; crate::sse::MAX_SSE_LINE_BYTES];
    exact[..6].copy_from_slice(b"data: ");
    exact.push(b'\r');
    let r = p_exact.feed(&exact);
    assert!(
        r.error.is_none(),
        "exact limit + trailing CR must not overflow: {:?}",
        r.error
    );
    let r = p_exact.feed(b"\n\n");
    assert!(r.error.is_none());
    assert_eq!(r.events.len(), 1);

    // 2. Incomplete line with no newline exceeding MAX_SSE_LINE_BYTES preserves earlier valid events.
    let mut p_line = crate::sse::SseParser::default();
    let mut mixed = b"data: keep-me\n\n".to_vec();
    mixed.resize(mixed.len() + crate::sse::MAX_SSE_LINE_BYTES + 1, b'a');
    let r = p_line.feed(&mixed);
    assert!(r.error.is_some());
    assert_eq!(r.events.len(), 1);
    assert_eq!(r.events[0].data, "keep-me");

    // 3. Many `data:` lines without a blank line exceeding MAX_SSE_EVENT_BYTES fails cleanly.
    let mut p_event = crate::sse::SseParser::default();
    let mut line = Vec::with_capacity(6 + 1024 * 1024 + 1);
    line.extend_from_slice(b"data: ");
    line.resize(6 + 1024 * 1024, b'b');
    line.push(b'\n');
    for _ in 0..15 {
        assert!(p_event.feed(&line).error.is_none());
    }
    assert!(p_event.feed(&line).error.is_some());

    // 4. Sticky large `id:` repeated across many small events splits cleanly into
    //    bounded batches instead of aborting the stream, delivering all 16 events.
    let mut p_batch = crate::sse::SseParser::default();
    let mut big_id = b"id: ".to_vec();
    big_id.resize(4 + 2 * 1024 * 1024, b'z');
    big_id.push(b'\n');
    for _ in 0..16 {
        big_id.extend_from_slice(b"data: x\n\n");
    }
    let mut total_events = 0usize;
    let mut batches = 0usize;
    let mut r = p_batch.feed_chunk(&big_id, true);
    loop {
        assert!(r.error.is_none(), "unexpected error: {:?}", r.error);
        assert!(!r.events.is_empty());
        let batch_cost: usize = r
            .events
            .iter()
            .map(|e| {
                e.event
                    .len()
                    .saturating_add(e.data.len())
                    .saturating_add(e.id.as_deref().map_or(0, str::len))
                    .saturating_add(64)
            })
            .sum();
        assert!(
            batch_cost <= crate::sse::MAX_SSE_BATCH_BYTES,
            "SSE batch exceeded limit: {batch_cost} > {}",
            crate::sse::MAX_SSE_BATCH_BYTES
        );
        total_events += r.events.len();
        batches += 1;
        if !r.has_more {
            break;
        }
        r = p_batch.drain_batch(true);
    }
    assert_eq!(total_events, 16);
    assert!(
        batches >= 2,
        "expected multiple bounded batches, got {batches}"
    );

    // 5. Leading UTF-8 BOM is stripped even when the very first chunk carries EOF.
    let mut p_bom_eof = crate::sse::SseParser::default();
    let r_bom = p_bom_eof.feed_chunk(b"\xEF\xBB\xBFdata: bom-eof", true);
    assert!(r_bom.error.is_none());
    assert_eq!(r_bom.events.len(), 1);
    assert_eq!(r_bom.events[0].data, "bom-eof");

    // 6. Invalid low surrogate in JSON response head fails without panic.
    let bad = br#"{"status":200,"url":"https://example.test/\uD800\u0041","headers":[]}"#;
    assert!(decode_response_head(bad).is_none());

    // 7. Only whitespace may follow the response head.
    let head = r#"{"status":200,"url":"","headers":[]}"#;
    assert!(decode_response_head(format!("{head} \n").as_bytes()).is_some());
    assert!(decode_response_head(format!("{head}{{}}").as_bytes()).is_none());
}

#[test]
fn fetch_sse_decodes_chunked_aws_eventstream_and_rejects_truncated_eof() {
    let fake = install();
    let mut fut = pin!(open_sse(
        Method::POST,
        "https://bedrock-runtime.us-east-1.amazonaws.com/model/test/converse-stream".to_string(),
        Vec::new(),
        "{}".to_string(),
        None,
        None,
    ));
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = fake.last().0;
    send(
        op,
        Status::Data,
        &head(
            200,
            &[(
                "content-type",
                "application/vnd.amazon.eventstream; charset=utf-8",
            )],
        ),
    );
    let Poll::Ready(Ok(resp)) = poll_once(fut.as_mut()) else {
        panic!("expected the stream to open");
    };
    let inner = SseReader::new(resp.body, &resp.headers);

    let f1 = crate::sse::encode_test_eventstream_frame(
        &[
            (":event-type", "contentBlockDelta"),
            (":message-type", "event"),
        ],
        br#"{"delta":{"text":"hi"}}"#,
    );
    let f2 = crate::sse::encode_test_eventstream_frame(
        &[
            (":exception-type", "throttlingException"),
            (":message-type", "exception"),
        ],
        br#"{"message":"slow down"}"#,
    );

    // Split frame 1 across two host Data chunks.
    let mut next = Box::pin(inner.next());
    assert!(poll_once(next.as_mut()).is_pending());
    send(op, Status::Data, &f1[..9]);
    assert!(poll_once(next.as_mut()).is_pending());
    send(op, Status::Data, &f1[9..]);
    let Poll::Ready(Ok(Some(batch))) = poll_once(next.as_mut()) else {
        panic!("expected decoded eventstream batch");
    };
    drop(next);
    assert_eq!(
        batch,
        r#"[{"event":"contentBlockDelta","data":"{\"delta\":{\"text\":\"hi\"}}","id":null}]"#
    );

    // Deliver frame 2 followed by a truncated trailing frame and End.
    let mut tail = f2;
    tail.extend_from_slice(&f1[..6]);
    send(op, Status::Data, &tail);
    send(op, Status::End, b"");
    // Valid preceding frame is delivered first.
    assert_eq!(
        ready(inner.next()).unwrap().unwrap(),
        r#"[{"event":"exception:throttlingException","data":"{\"message\":\"slow down\"}","id":null}]"#
    );
    // Then the truncation error surfaces cleanly.
    let err = ready(inner.next()).unwrap_err();
    assert!(
        matches!(err, HttpRequestError::Io(ref msg) if msg.contains("ended inside a frame")),
        "expected truncated stream error, got {err:?}"
    );
    assert_eq!(ready(inner.next()).unwrap(), None);

    // Buffered EventStream body also decodes when Content-Type matches.
    let buffered = SseReader::new(
        BodyState::Buffered(f1),
        &[(
            "content-type".to_string(),
            crate::sse::AWS_EVENTSTREAM_CONTENT_TYPE.to_string(),
        )],
    );
    assert_eq!(
        ready(buffered.next()).unwrap().unwrap(),
        r#"[{"event":"contentBlockDelta","data":"{\"delta\":{\"text\":\"hi\"}}","id":null}]"#
    );
    assert_eq!(ready(buffered.next()).unwrap(), None);
}
