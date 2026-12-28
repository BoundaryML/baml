//! Host-fetch behaviour against a hostile or buggy host: completions out of
//! order, after the end, for aborted operations; malformed heads; chunk
//! boundaries inside UTF-8 sequences and events; concurrent readers.

use std::{
    future::Future,
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use baml_native_rt::host::{self, Host, OpId, Status};

use super::*;

#[derive(Default)]
struct FakeHost {
    started: Mutex<Vec<OpId>>,
    aborted: Mutex<Vec<OpId>>,
}

impl Host for FakeHost {
    fn http_start(&self, op: OpId, _request: &[u8]) {
        self.started.lock().unwrap().push(op);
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
    let guard = super::FAKE_HOST_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fake = Arc::new(FakeHost::default());
    host::set_host(fake.clone());
    InstalledHost {
        fake,
        _guard: guard,
    }
}

fn last_op(fake: &FakeHost) -> OpId {
    *fake.started.lock().unwrap().last().unwrap()
}

fn head(status: serde_json::Value) -> Vec<u8> {
    let mut head = serde_json::Map::new();
    head.insert("status".to_owned(), status);
    head.insert("headers".to_owned(), serde_json::json!([]));
    serde_json::to_vec(&head).unwrap()
}

fn poll_once<F: Future>(fut: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    fut.poll(&mut Context::from_waker(Waker::noop()))
}

fn get() -> impl Future<Output = Result<CompletedHttpResponse, HttpRequestError>> {
    execute_http_request(
        Method::GET,
        "https://example.test/x".to_string(),
        Vec::new(),
        None,
        None,
        None,
    )
}

/// Starts a GET and delivers `messages` before the first poll of the head.
fn response_after(
    fake: &FakeHost,
    messages: &[(Status, Vec<u8>)],
) -> Result<CompletedHttpResponse, HttpRequestError> {
    let mut fut = Box::pin(get());
    assert!(poll_once(fut.as_mut()).is_pending());
    let op = last_op(fake);
    for (status, data) in messages {
        host::complete(op, *status as u32, data.clone());
    }
    match poll_once(fut.as_mut()) {
        Poll::Ready(r) => r,
        Poll::Pending => panic!("head still pending"),
    }
}

fn body_of(resp: CompletedHttpResponse) -> Poll<Result<(Vec<u8>, bool), HttpRequestError>> {
    let mut fut = pin!(consume_response_bytes(Arc::new(Mutex::new(resp.body))));
    poll_once(fut.as_mut())
}

#[test]
fn malformed_heads_fail_the_request_and_abort_it() {
    let fake = install();
    for bad in [
        b"not json".to_vec(),
        b"".to_vec(),
        head(serde_json::json!(99)),
        head(serde_json::json!(1000)),
        head(serde_json::json!("200")),
        head(serde_json::json!(200.5)),
        head(serde_json::json!(null)),
        br#"{"status":200,"headers":{"a":"b"}}"#.to_vec(),
        br#"{"status":200,"headers":[["a"]]}"#.to_vec(),
        br#"{"status":200,"headers":[["a",1]]}"#.to_vec(),
        br#"[200]"#.to_vec(),
    ] {
        let res = response_after(&fake, &[(Status::Data, bad.clone())]);
        let Err(HttpRequestError::Io(msg)) = res else {
            panic!("head {:?} was accepted", String::from_utf8_lossy(&bad));
        };
        assert!(msg.contains("invalid response head"), "{msg}");
        assert_eq!(fake.aborted.lock().unwrap().last(), Some(&last_op(&fake)));
    }
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn boundary_statuses_and_odd_headers_are_accepted() {
    let fake = install();
    for status in [100, 999] {
        let resp =
            response_after(&fake, &[(Status::Data, head(serde_json::json!(status)))]).unwrap();
        assert_eq!(resp.status_code, status);
    }
    let odd = serde_json::to_vec(&serde_json::json!({
        "status": 200,
        "url": "",
        "headers": [["X-Ünïcode", "välue"], ["", ""], ["set-cookie", "a"], ["Set-Cookie", "b"]],
    }))
    .unwrap();
    let resp = response_after(&fake, &[(Status::Data, odd)]).unwrap();
    assert_eq!(resp.url, "https://example.test/x");
    assert!(
        resp.headers
            .iter()
            .any(|(k, v)| k == "set-cookie" && v == "a, b")
    );
}

#[test]
fn end_or_error_before_head() {
    let fake = install();
    let r = response_after(&fake, &[(Status::End, b"body?".to_vec())]);
    assert!(matches!(r, Err(HttpRequestError::Io(m)) if m.contains("without a response")));
    let r = response_after(&fake, &[(Status::Error, vec![0xff, 0xfe])]);
    assert!(matches!(r, Err(HttpRequestError::Io(m)) if m.contains("failed: \u{fffd}")));
    let r = response_after(&fake, &[(Status::Timeout, b"garbage".to_vec())]);
    assert!(matches!(
        r,
        Err(HttpRequestError::Timeout {
            timeout_type: "timeout",
            ..
        })
    ));
    let r = response_after(&fake, &[(Status::Timeout, b"connect_timeout".to_vec())]);
    assert!(matches!(
        r,
        Err(HttpRequestError::Timeout {
            timeout_type: "connect_timeout",
            ..
        })
    ));
    // Unknown status codes are errors.
    let mut fut = Box::pin(get());
    assert!(poll_once(fut.as_mut()).is_pending());
    assert!(host::complete(last_op(&fake), 7, Vec::new()));
    assert!(
        matches!(poll_once(fut.as_mut()), Poll::Ready(Err(HttpRequestError::Io(m))) if m.contains('7'))
    );
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn data_after_end_end_twice_and_completions_for_dead_ops_are_ignored() {
    let fake = install();
    let resp = response_after(
        &fake,
        &[
            (Status::Data, head(serde_json::json!(200))),
            (Status::Data, b"ab".to_vec()),
            (Status::Data, Vec::new()),
            (Status::End, b"c".to_vec()),
        ],
    )
    .unwrap();
    let op = last_op(&fake);
    assert!(!host::complete(op, Status::Data as u32, b"late".to_vec()));
    assert!(!host::complete(op, Status::End as u32, Vec::new()));
    assert!(!host::complete(op, Status::Error as u32, b"late".to_vec()));
    let Poll::Ready(Ok((body, false))) = body_of(resp) else {
        panic!("body not ready");
    };
    assert_eq!(body, b"abc");
    // The operation finished normally: no abort, and its id is gone.
    assert!(fake.aborted.lock().unwrap().is_empty());
    assert!(!host::complete(op, Status::Data as u32, Vec::new()));
    assert!(!host::complete(0, Status::End as u32, Vec::new()));
    assert!(!host::complete(0x7fff_ffff, Status::End as u32, Vec::new()));
    assert_eq!(host::live_op_count(), 0);
}

#[test]
fn reading_a_body_twice_fails_the_second_time() {
    let fake = install();
    let resp = response_after(
        &fake,
        &[
            (Status::Data, head(serde_json::json!(200))),
            (Status::End, b"x".to_vec()),
        ],
    )
    .unwrap();
    let state = Arc::new(Mutex::new(resp.body));
    let mut first = pin!(consume_response_bytes(Arc::clone(&state)));
    assert!(matches!(poll_once(first.as_mut()), Poll::Ready(Ok(_))));
    let mut second = pin!(consume_response_bytes(state));
    assert!(matches!(
        poll_once(second.as_mut()),
        Poll::Ready(Err(HttpRequestError::Io(m))) if m.contains("already been consumed")
    ));
}

#[test]
fn sse_chunks_split_inside_utf8_crlf_and_events() {
    let text = "event: grüße\r\ndata: 日本語\r\nid: 1\r\n\r\ndata: ✓\n\n";
    let bytes = text.as_bytes();
    // Every split into single bytes gives the same events as one chunk.
    let mut whole = SseParser::default();
    let w1 = whole.feed(bytes);
    assert!(w1.error.is_none());
    let mut expected = w1.events;
    let w2 = whole.finish();
    assert!(w2.error.is_none());
    expected.extend(w2.events);
    let mut p = SseParser::default();
    let mut got = Vec::new();
    for b in bytes {
        let r0 = p.feed(&[]);
        assert!(r0.error.is_none());
        got.extend(r0.events);
        let r1 = p.feed(std::slice::from_ref(b));
        assert!(r1.error.is_none());
        got.extend(r1.events);
    }
    let fin = p.finish();
    assert!(fin.error.is_none());
    got.extend(fin.events);
    assert_eq!(got, expected);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].event, "grüße");
    assert_eq!(got[0].data, "日本語");
    assert_eq!(got[1].data, "✓");
    // A stream that ends inside an event and right after a CR.
    let mut p = SseParser::default();
    let r = p.feed(b"data: tail\r");
    assert!(r.error.is_none());
    let mut events = r.events;
    let fin = p.finish();
    assert!(fin.error.is_none());
    events.extend(fin.events);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "tail");
}

struct CountingWaker(AtomicUsize);

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn open_stream(fake: &FakeHost) -> (OpId, Arc<Mutex<SseInner>>) {
    let resp = response_after(fake, &[(Status::Data, head(serde_json::json!(200)))]).unwrap();
    let content_type = crate::sse::content_type_header(&resp.headers).map(str::to_owned);
    (
        last_op(fake),
        Arc::new(Mutex::new(SseInner::new(
            resp.body,
            content_type.as_deref(),
        ))),
    )
}

#[test]
fn two_concurrent_readers_of_one_sse_stream_are_both_woken() {
    // Two tasks call `next()` on the same stream. Both wait; one message
    // arrives (one reader takes it), then the stream ends. The other reader
    // must be woken to see the end, or it waits forever.
    let fake = install();
    let (op, inner) = open_stream(&fake);
    let a_count = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let b_count = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let a_waker = Waker::from(a_count.clone());
    let b_waker = Waker::from(b_count.clone());
    let mut a = Box::pin(next_sse_batch(&inner));
    let mut b = Box::pin(next_sse_batch(&inner));
    assert!(
        a.as_mut()
            .poll(&mut Context::from_waker(&a_waker))
            .is_pending()
    );
    assert!(
        b.as_mut()
            .poll(&mut Context::from_waker(&b_waker))
            .is_pending()
    );
    host::complete(op, Status::Data as u32, b"data: one\n\n".to_vec());
    host::complete(op, Status::End as u32, Vec::new());
    assert!(
        a_count.0.load(Ordering::SeqCst) > 0,
        "the first reader was never woken (lost wake-up)"
    );
    assert!(b_count.0.load(Ordering::SeqCst) > 0);
    let ra = a.as_mut().poll(&mut Context::from_waker(&a_waker));
    let rb = b.as_mut().poll(&mut Context::from_waker(&b_waker));
    assert!(ra.is_ready() && rb.is_ready());
}

#[test]
fn endless_sse_stream_is_aborted_by_close_and_late_data_is_ignored() {
    let fake = install();
    let (op, inner) = open_stream(&fake);
    for i in 0..1000 {
        host::complete(
            op,
            Status::Data as u32,
            format!("data: {i}\n\n").into_bytes(),
        );
        let mut next = pin!(next_sse_batch(&inner));
        let Poll::Ready(Ok(Some(batch))) = poll_once(next.as_mut()) else {
            panic!("no batch");
        };
        assert!(batch.contains(&format!("\"{i}\"")));
    }
    let mut pending = Box::pin(next_sse_batch(&inner));
    assert!(poll_once(pending.as_mut()).is_pending());
    inner.lock().unwrap().close();
    assert_eq!(fake.aborted.lock().unwrap().as_slice(), &[op]);
    assert!(!host::complete(
        op,
        Status::Data as u32,
        b"data: late\n\n".to_vec()
    ));
    assert!(matches!(poll_once(pending.as_mut()), Poll::Ready(Ok(None))));
    assert_eq!(host::live_op_count(), 0);
}
