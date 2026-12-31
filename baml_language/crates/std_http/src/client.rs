//! The HTTP client of every target: which requests go out, what a redirect
//! does to one, when it has taken too long, and how a body becomes bytes or
//! events. A [`Transport`] only sends one request and hands back what arrives.

use std::{
    future::{Future, poll_fn},
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

use std_net_policy::{Instant, Url, check_fits, check_header, is_credential_header};

use crate::{
    LiveBody,
    messages::{self, SSE_ERROR_BODY_LIMIT},
    sse::{SseEvent, SseFeedResult, StreamDecoder, content_type_header, encode_sse_batch},
};

/// Request and response bytes. `Bytes` clones without copying, for redirects
/// that repeat the body and for frames hyper still owns.
#[cfg(not(target_family = "wasm"))]
pub(crate) type Blob = bytes::Bytes;
#[cfg(target_family = "wasm")]
pub(crate) type Blob = Vec<u8>;

type Headers = Vec<(String, String)>;

const MAX_REDIRECTS: usize = 10;

/// Reserved up front for a body that says how long it is. A peer can claim any
/// length, so a longer one grows as it arrives.
const MAX_RESERVED_BODY: usize = 1024 * 1024;

// ── What a transport does ───────────────────────────────────────────────────

/// Sends single requests. It follows no redirects and changes no headers.
pub(crate) trait Transport: Sync {
    /// A proxy a request goes through. Equal ones may see the same
    /// `Proxy-Authorization`.
    type Proxy: PartialEq + Send + Sync;

    /// The proxy for `url`. None sends straight to its origin.
    fn proxy(&self, url: &Url) -> Result<Option<Self::Proxy>, String>;

    fn send(
        &self,
        hop: Hop<'_, Self::Proxy>,
    ) -> impl Future<Output = Result<HopResponse, SendError>> + Send;
}

/// One request, ready to send.
pub(crate) struct Hop<'a, P> {
    pub(crate) method: &'a str,
    pub(crate) url: &'a Url,
    pub(crate) headers: Headers,
    pub(crate) body: &'a Blob,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(crate) proxy: Option<&'a P>,
    /// The caller's `Proxy-Authorization`. Only for `proxy`, never the origin.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(crate) proxy_authorization: Option<String>,
    /// What is left of the total limit, which bounds the body too.
    pub(crate) timeout: Option<Duration>,
    pub(crate) connect_timeout: Option<Duration>,
}

pub(crate) struct HopResponse {
    pub(crate) status: u16,
    /// Where it came from, if the host says: one may follow redirects itself.
    pub(crate) url: Option<String>,
    pub(crate) headers: Headers,
    pub(crate) body: LiveBody,
}

pub(crate) enum SendError {
    /// The whole message.
    Io(String),
    ConnectTimeout,
    Timeout,
}

/// The body of a response, as it arrives.
pub(crate) trait BodyStream {
    /// The next bytes, or `None` after the last. Wakes only the last task that
    /// polled it.
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Blob, StreamError>>>;

    /// Whether the last chunk is known to have arrived.
    fn is_done(&self) -> bool;

    /// How many bytes are still to come, if the peer said.
    fn len_hint(&self) -> Option<u64>;
}

#[derive(Debug)]
pub(crate) enum StreamError {
    Io(String),
    /// The total limit of the request passed.
    Timeout,
}

// ── Requests ────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HttpRequestError {
    Io(String),
    Timeout {
        message: String,
        duration: Option<Duration>,
        timeout_type: &'static str,
    },
}

/// A request as the program made it. The method went through
/// [`std_net_policy::check_method`].
pub(crate) struct ClientRequest {
    pub(crate) method: String,
    pub(crate) url: String,
    pub(crate) headers: Headers,
    pub(crate) body: String,
    pub(crate) timeout: Option<Duration>,
    pub(crate) connect_timeout: Option<Duration>,
}

pub(crate) struct ClientResponse {
    pub(crate) status_code: i64,
    pub(crate) headers: Headers,
    pub(crate) url: String,
    pub(crate) body: BodyState,
}

/// Sends `request` and follows redirects until a response is not one.
pub(crate) async fn execute(
    transport: &impl Transport,
    request: ClientRequest,
) -> Result<ClientResponse, HttpRequestError> {
    let ClientRequest {
        method,
        url,
        headers,
        body,
        timeout,
        connect_timeout,
    } = request;
    let url = Url::parse(&url).map_err(|e| {
        HttpRequestError::Io(format!(
            "Failed to build HTTP request for '{}': {}",
            e.shown, e.reason
        ))
    })?;
    check_scheme(&url)?;
    let requested = url.to_string();
    let deadline = timeout.map(|limit| Instant::now() + limit);
    let timed_out = || HttpRequestError::Timeout {
        message: format!("HTTP request to '{requested}' timed out"),
        duration: timeout,
        timeout_type: "timeout",
    };
    let proxy_for = |url: &Url| {
        transport.proxy(url).map_err(|e| {
            HttpRequestError::Io(format!("HTTP proxy configuration for '{url}' failed: {e}"))
        })
    };

    let mut proxy = proxy_for(&url)?;
    let mut next = NextRequest {
        method,
        url,
        headers,
        body: Blob::from(body.into_bytes()),
    };
    let mut redirects = 0;
    loop {
        let (headers, proxy_authorization) = next.wire_headers(proxy.is_some())?;
        let started = Instant::now();
        if deadline.is_some_and(|deadline| deadline <= started) {
            return Err(timed_out());
        }
        let response = transport
            .send(Hop {
                method: &next.method,
                url: &next.url,
                headers,
                body: &next.body,
                proxy: proxy.as_ref(),
                proxy_authorization,
                timeout: deadline.map(|d| d.saturating_duration_since(started)),
                connect_timeout,
            })
            .await
            .map_err(|e| match (e, connect_timeout, deadline) {
                (SendError::Io(message), ..) => HttpRequestError::Io(message),
                (SendError::Timeout, ..) => timed_out(),
                // Both limits had passed by the time this task ran: report
                // the one that passed first.
                (SendError::ConnectTimeout, Some(connect), Some(deadline))
                    if deadline <= started + connect =>
                {
                    timed_out()
                }
                (SendError::ConnectTimeout, ..) => HttpRequestError::Timeout {
                    message: format!("HTTP request to '{}' timed out", next.url),
                    duration: connect_timeout,
                    timeout_type: "connect_timeout",
                },
            })?;

        if let Some(url) = response.url
            && url != next.url.request_target()
            && let Ok(url) = Url::parse(&url)
        {
            // The transport followed a redirect itself.
            if !next.url.same_origin(&url) {
                next.headers.retain(|(name, _)| !belongs_to_origin(name));
            }
            next.url = url;
        }
        // A redirect to nowhere, or to what is not a URL, is an answer.
        let target = matches!(response.status, 301 | 302 | 303 | 307 | 308)
            .then(|| header(&response.headers, "location"))
            .flatten()
            .filter(|location| !location.is_empty())
            .and_then(|location| next.url.join(location));
        let Some(target) = target else {
            return Ok(ClientResponse {
                status_code: i64::from(response.status),
                headers: group_headers(response.headers),
                url: next.url.to_string(),
                body: BodyState::Live {
                    stream: response.body,
                    total_timeout: timeout,
                },
            });
        };
        if redirects == MAX_REDIRECTS {
            return Err(HttpRequestError::Io(format!(
                "HTTP request to '{}' exceeded maximum redirects ({MAX_REDIRECTS})",
                next.url
            )));
        }
        redirects += 1;
        check_scheme(&target)?;
        let target_proxy = proxy_for(&target)?;
        next.redirect(response.status, target, target_proxy == proxy)?;
        proxy = target_proxy;
    }
}

fn check_scheme(url: &Url) -> Result<(), HttpRequestError> {
    match url.scheme() {
        "http" | "https" => Ok(()),
        other => Err(HttpRequestError::Io(format!(
            "HTTP request to '{url}' failed: unsupported URL scheme '{other}'"
        ))),
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Whether a request header is meant for one origin, and no other may see it.
fn belongs_to_origin(name: &str) -> bool {
    name.eq_ignore_ascii_case("host") || is_credential_header(name)
}

/// Lower-cases header names and joins repeated headers with `", "`.
fn group_headers(headers: Headers) -> Headers {
    let mut grouped: Headers = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let name = name.to_lowercase();
        if let Some((_, joined)) = grouped.iter_mut().find(|(k, _)| *k == name) {
            joined.push_str(", ");
            joined.push_str(&value);
        } else {
            grouped.push((name, value));
        }
    }
    grouped
}

/// The request to send next: the program's, then what each redirect made of it.
struct NextRequest {
    method: String,
    url: Url,
    headers: Headers,
    body: Blob,
}

impl NextRequest {
    /// The headers to send, and apart from them the `Proxy-Authorization`,
    /// which only a proxy may see. Names that differ in case are one header.
    fn wire_headers(&self, proxied: bool) -> Result<(Headers, Option<String>), HttpRequestError> {
        let mut wire: Headers = Vec::with_capacity(self.headers.len() + 2);
        let mut proxy_authorization = None;
        for (name, value) in &self.headers {
            let for_proxy = name.eq_ignore_ascii_case("proxy-authorization");
            if for_proxy && !proxied {
                continue;
            }
            check_header("Invalid HTTP", name, value).map_err(HttpRequestError::Io)?;
            if for_proxy {
                proxy_authorization.get_or_insert_with(|| value.clone());
            } else if let Some((_, joined)) =
                wire.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name))
            {
                let cookie = name.eq_ignore_ascii_case("cookie");
                joined.push_str(if cookie { "; " } else { ", " });
                joined.push_str(value);
            } else {
                wire.push((name.clone(), value.clone()));
            }
        }
        if header(&wire, "accept").is_none() {
            // Some servers refuse a request without one.
            wire.push(("accept".to_string(), "*/*".to_string()));
        }
        if header(&wire, "authorization").is_none()
            && let Some(basic) = self.url.basic_auth()
        {
            wire.push(("authorization".to_string(), basic));
        }
        Ok((wire, proxy_authorization))
    }

    /// Turns this into the request a `status` redirect to `target` asks for.
    fn redirect(
        &mut self,
        status: u16,
        target: Url,
        same_proxy: bool,
    ) -> Result<(), HttpRequestError> {
        let refused = |why: &str| {
            Err(HttpRequestError::Io(format!(
                "HTTP request to '{}' refused {why}",
                self.url
            )))
        };
        if self.url.scheme() == "https" && target.scheme() == "http" {
            return refused("HTTPS-to-HTTP redirect");
        }
        let cross_origin = !self.url.same_origin(&target);
        if self.url.scheme() == "http" && target.scheme() == "http" {
            if self.url.is_cloud_metadata() && !target.is_loopback() && !target.is_cloud_metadata()
            {
                return refused(
                    "redirect from link-local metadata endpoint to non-allowlisted HTTP host",
                );
            }
            if self.url.is_local_listener() && cross_origin && !target.is_loopback() {
                return refused("loopback-HTTP redirect to non-loopback HTTP host");
            }
        }

        // RFC 9110 §15.4: 303 turns everything but HEAD into a GET, 301 and
        // 302 do so for POST, and 307 and 308 repeat the request.
        let drop_body = status == 303 || (matches!(status, 301 | 302) && self.method == "POST");
        if drop_body {
            if self.method != "HEAD" {
                self.method = "GET".to_string();
            }
            self.body = Blob::new();
        }
        // What the URL's credentials authorize outlives the URL, which a
        // `Location` seldom repeats them in.
        if header(&self.headers, "authorization").is_none()
            && target.basic_auth().is_none()
            && let Some(basic) = self.url.basic_auth()
        {
            self.headers.push(("authorization".to_string(), basic));
        }
        self.headers.retain(|(name, _)| {
            let is = |other: &str| name.eq_ignore_ascii_case(other);
            // The referer is that of the page that redirected, added below.
            !(is("referer")
                || drop_body
                    && [
                        "content-length",
                        "content-type",
                        "content-encoding",
                        "content-language",
                        "content-location",
                        "transfer-encoding",
                    ]
                    .into_iter()
                    .any(is)
                || if is("proxy-authorization") {
                    !same_proxy
                } else {
                    cross_origin && belongs_to_origin(name)
                })
        });
        // Another origin only learns this one, since the path and query can
        // hold secrets.
        let referer = if cross_origin {
            self.url.origin()
        } else {
            self.url.request_target()
        };
        self.headers.push(("referer".to_string(), referer));
        self.url = target;
        Ok(())
    }
}

// ── Bodies ──────────────────────────────────────────────────────────────────

pub(crate) enum BodyState {
    Live {
        stream: LiveBody,
        total_timeout: Option<Duration>,
    },
    /// Built by `Response.new`.
    Buffered(Vec<u8>),
    /// Built by `Response.new_streaming`, for `Server` to send.
    #[cfg(not(target_family = "wasm"))]
    Streaming(crate::native::StreamingBody),
    Consumed,
}

/// Takes the body out for its one reader.
fn take_body(state: &Mutex<BodyState>) -> Result<BodyState, HttpRequestError> {
    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
    let message = match &*state {
        BodyState::Consumed => messages::BODY_CONSUMED,
        // It stays as it is: `write`, `end` and the server taking it must
        // never see it in another state.
        #[cfg(not(target_family = "wasm"))]
        BodyState::Streaming(_) => {
            "a streaming response body cannot be read with bytes()/text(); \
             it is written with write()/end()"
        }
        _ => return Ok(std::mem::replace(&mut *state, BodyState::Consumed)),
    };
    Err(HttpRequestError::Io(message.to_string()))
}

fn body_error(what: &str, err: StreamError, total_timeout: Option<Duration>) -> HttpRequestError {
    match err {
        StreamError::Io(e) => HttpRequestError::Io(format!("Failed to read {what}: {e}")),
        StreamError::Timeout => HttpRequestError::Timeout {
            message: format!("{what} read timed out"),
            duration: total_timeout,
            timeout_type: "timeout",
        },
    }
}

const RESPONSE_BODY: &str = "HTTP response body";
const SSE_STREAM: &str = "SSE stream";

/// Reads the whole body. Also says whether it was built by the program rather
/// than received.
pub(crate) async fn read_body(
    state: &Mutex<BodyState>,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let (mut stream, total_timeout) = match take_body(state)? {
        BodyState::Live {
            stream,
            total_timeout,
        } => (stream, total_timeout),
        BodyState::Buffered(bytes) => return Ok((bytes, true)),
        _ => return Ok((Vec::new(), true)),
    };
    let failed = |e| body_error(RESPONSE_BODY, e, total_timeout);
    let expected = stream
        .len_hint()
        .and_then(|len| usize::try_from(len).ok())
        .unwrap_or(0);
    // Said to be too long already: do not receive it first.
    check_fits("a body", expected).map_err(|e| failed(StreamError::Io(e)))?;
    let mut body = Vec::with_capacity(expected.min(MAX_RESERVED_BODY));
    while let Some(chunk) = poll_fn(|cx| stream.poll_chunk(cx)).await {
        let chunk = chunk.map_err(failed)?;
        check_fits("a body", body.len() + chunk.len()).map_err(|e| failed(StreamError::Io(e)))?;
        body.extend_from_slice(&chunk);
    }
    Ok((body, false))
}

/// The start of a body to quote in an error, and whether there was more.
async fn read_preview(body: BodyState, limit: usize) -> Result<(Vec<u8>, bool), HttpRequestError> {
    let BodyState::Live {
        mut stream,
        total_timeout,
    } = body
    else {
        return Ok((Vec::new(), false));
    };
    let mut preview = Vec::new();
    while let Some(chunk) = poll_fn(|cx| stream.poll_chunk(cx)).await {
        let chunk = chunk.map_err(|e| body_error(RESPONSE_BODY, e, total_timeout))?;
        let room = limit - preview.len();
        if chunk.len() > room {
            preview.extend_from_slice(&chunk[..room]);
            return Ok((preview, true));
        }
        preview.extend_from_slice(&chunk);
        if preview.len() == limit {
            // Do not wait for a chunk that an open body may never send.
            return Ok((preview, !stream.is_done()));
        }
    }
    Ok((preview, false))
}

// ── Server-sent events ──────────────────────────────────────────────────────

/// Sends the request for an event stream. A status outside 2xx is an `Io`
/// error quoting the start of the body.
pub(crate) async fn open_sse(
    transport: &impl Transport,
    request: ClientRequest,
) -> Result<ClientResponse, HttpRequestError> {
    let response = execute(transport, request).await?;
    if (200..300).contains(&response.status_code) {
        return Ok(response);
    }
    let quoted = match read_preview(response.body, SSE_ERROR_BODY_LIMIT).await {
        Ok((bytes, more)) => {
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            if more {
                text.push_str("... (truncated)");
            }
            text
        }
        Err(err @ HttpRequestError::Timeout { .. }) => return Err(err),
        Err(HttpRequestError::Io(_)) => "<could not read body>".to_string(),
    };
    Err(HttpRequestError::Io(messages::sse_status_error(
        response.status_code,
        &quoted,
    )))
}

/// The tasks waiting in `next`. A body wakes one task, so it is given this
/// one, which wakes them all.
#[derive(Default)]
struct Waiters(Mutex<Vec<Waker>>);

impl Waiters {
    fn add(&self, waker: &Waker) {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !waiting.iter().any(|w| w.will_wake(waker)) {
            waiting.push(waker.clone());
        }
    }
}

impl Wake for Waiters {
    fn wake(self: Arc<Self>) {
        let waiting = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        waiting.into_iter().for_each(Waker::wake);
    }
}

/// Where the bytes still to be parsed are.
enum SseSource {
    /// More may arrive from the body. `paused`: the decoder stopped at a full
    /// batch and has more of what already arrived.
    Live {
        stream: LiveBody,
        paused: bool,
    },
    /// The body ended, but the decoder holds more than a batch.
    Draining,
    Done,
}

struct SseInner {
    source: SseSource,
    total_timeout: Option<Duration>,
    decoder: StreamDecoder,
    pending: Vec<SseEvent>,
    /// What ended the stream, raised once the events before it were returned.
    error: Option<HttpRequestError>,
}

/// An open event stream, behind `SseStream`.
pub(crate) struct SseReader {
    inner: Mutex<SseInner>,
    waiters: Arc<Waiters>,
}

impl SseReader {
    pub(crate) fn new(body: BodyState, headers: &[(String, String)]) -> Self {
        let mut inner = SseInner {
            source: SseSource::Done,
            total_timeout: None,
            decoder: StreamDecoder::for_content_type(content_type_header(headers)),
            pending: Vec::new(),
            error: None,
        };
        match body {
            BodyState::Live {
                stream,
                total_timeout,
            } => {
                inner.total_timeout = total_timeout;
                inner.source = SseSource::Live {
                    stream,
                    paused: false,
                };
            }
            BodyState::Buffered(bytes) => {
                let decoded = inner.decoder.feed_chunk(&bytes, true);
                inner.absorb(decoded, true);
            }
            _ => {}
        }
        Self {
            inner: Mutex::new(inner),
            waiters: Arc::default(),
        }
    }

    /// Waits for the next batch of events, as the JSON array `SseStream.next`
    /// returns. `None` once the stream ended or was closed.
    pub(crate) async fn next(&self) -> Result<Option<String>, HttpRequestError> {
        poll_fn(|cx| {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if !matches!(inner.source, SseSource::Done) {
                // Before reading, so what arrives in between is not missed.
                self.waiters.add(cx.waker());
            }
            let waker = Waker::from(Arc::clone(&self.waiters));
            inner.poll_batch(&mut Context::from_waker(&waker))
        })
        .await
    }

    /// Ends the stream and the request, and every `next` that waits for it.
    pub(crate) fn close(&self) {
        {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner.pending.clear();
            inner.end(None);
        }
        Arc::clone(&self.waiters).wake();
    }
}

#[cfg(all(test, unix))]
impl SseReader {
    /// Adds an event as if it had been parsed.
    pub(crate) fn push_parsed(&self, event: SseEvent) {
        self.inner.lock().unwrap().pending.push(event);
    }
}

impl SseInner {
    /// Ends the stream, keeping the events decoded before. A partial one is
    /// dropped.
    fn end(&mut self, error: Option<HttpRequestError>) {
        self.source = SseSource::Done;
        self.decoder.reset();
        self.error = error;
    }

    fn absorb(&mut self, decoded: SseFeedResult, at_end: bool) {
        self.pending.extend(decoded.events);
        if let Some(message) = decoded.error {
            self.end(Some(HttpRequestError::Io(message)));
        } else if !at_end {
            if let SseSource::Live { paused, .. } = &mut self.source {
                *paused = decoded.has_more;
            }
        } else if decoded.has_more {
            self.source = SseSource::Draining;
        } else {
            self.end(None);
        }
    }

    fn poll_batch(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Result<Option<String>, HttpRequestError>> {
        loop {
            if !self.pending.is_empty() {
                let batch = encode_sse_batch(&std::mem::take(&mut self.pending));
                return Poll::Ready(match check_fits("a batch of events", batch.len()) {
                    Ok(()) => Ok(Some(batch)),
                    Err(e) => Err(HttpRequestError::Io(format!(
                        "Failed to read {SSE_STREAM}: {e}"
                    ))),
                });
            }
            let (decoded, at_end) = match &mut self.source {
                SseSource::Done => return Poll::Ready(self.error.take().map_or(Ok(None), Err)),
                SseSource::Draining => (self.decoder.drain_batch(true), true),
                SseSource::Live { paused: true, .. } => (self.decoder.drain_batch(false), false),
                SseSource::Live { stream, .. } => match stream.poll_chunk(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Some(Ok(chunk))) => (self.decoder.feed_chunk(&chunk, false), false),
                    Poll::Ready(None) => (self.decoder.finish(), true),
                    Poll::Ready(Some(Err(e))) => {
                        self.end(Some(body_error(SSE_STREAM, e, self.total_timeout)));
                        continue;
                    }
                },
            };
            self.absorb(decoded, at_end);
        }
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
