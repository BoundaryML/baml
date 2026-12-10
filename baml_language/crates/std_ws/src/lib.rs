#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::ws::WebSocket {
        type Marker = crate::bindings::ws::WebSocket::Instance;
    }
}

use std::{
    collections::VecDeque,
    future::poll_fn,
    io,
    pin::Pin,
    ptr,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt, ValueKind};
use bex2_async_io::{
    AsyncTcpStream, ConnectDeadline, NativeTaskHandle, TlsStream,
    proxy::{
        ProxyMatcher, basic_auth_from_url, establish_http_proxy_tunnel, format_host_port,
        resolve_proxy, sanitize_url,
    },
    server_name_from_host, spawn_native,
};
use http::{
    HeaderName, HeaderValue,
    header::{AUTHORIZATION, PROXY_AUTHORIZATION},
};
use hyper::rt::{Read as HyperRead, ReadBuf, ReadBufCursor, Write as HyperWrite};
use rustls::{ClientConfig, RootCertStore};
use tungstenite::{
    Error as WsError, HandshakeError, Message as WsMessage, WebSocket as TungsteniteWs,
    client::IntoClientRequest as _,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

use crate::bindings::{
    AsyncGcThrow, OwnedThrow,
    errors::{InvalidArgument, Io, Timeout},
    time::Duration as BamlDuration,
    ws::{CloseEvent, ConnectError},
};

const MAX_INCOMING_QUEUE: usize = 64;

pub struct Natives;

// ============================================================================
// TLS Client Config (aws_lc_rs + Native OS Roots + WebPKI Fallback)
// ============================================================================

static WS_TLS_CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

fn tls_client_config() -> Arc<ClientConfig> {
    Arc::clone(WS_TLS_CONFIG.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut root_store = RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for cert in native.certs {
            let _ = root_store.add(cert);
        }
        if root_store.is_empty() {
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let config = ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        Arc::new(config)
    }))
}

// ============================================================================
// Sans-IO Bridge: `hyper::rt::{Read, Write}` <-> `std::io::{Read, Write}`
// ============================================================================

enum WsTransport {
    Plain(AsyncTcpStream),
    Tls(Box<TlsStream<AsyncTcpStream>>),
}

impl HyperRead for WsTransport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(&mut **s).poll_read(cx, buf),
        }
    }
}

impl HyperWrite for WsTransport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(&mut **s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(&mut **s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(&mut **s).poll_shutdown(cx),
        }
    }
}

/// Bridges a non-blocking `hyper::rt::{Read, Write}` transport to `tungstenite`'s
/// `std::io::{Read, Write}` interface, mapping `Poll::Pending` to `WouldBlock`.
#[allow(unsafe_code)]
struct AsyncIoBridge<S> {
    stream: S,
    cx: *mut Context<'static>,
}

// SAFETY: `cx` is ALWAYS null whenever `AsyncIoBridge` is not actively being polled on the
// current thread; `S` is `Send`.
#[allow(unsafe_code)]
unsafe impl<S: Send> Send for AsyncIoBridge<S> {}

#[allow(unsafe_code)]
impl<S> AsyncIoBridge<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            cx: ptr::null_mut(),
        }
    }

    fn set_cx(&mut self, cx: &mut Context<'_>) {
        // SAFETY: Erased lifetime is strictly scoped to the current poll call and cleared
        // via `clear_cx()` before returning.
        self.cx = ptr::from_mut(cx).cast::<Context<'static>>();
    }

    fn clear_cx(&mut self) {
        self.cx = ptr::null_mut();
    }
}

#[allow(unsafe_code)]
impl<S: HyperRead + Unpin> io::Read for AsyncIoBridge<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cx.is_null() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // SAFETY: Valid active poll `Context` installed by the driver around this call.
        let cx = unsafe { &mut *self.cx };
        let mut rbuf = ReadBuf::new(buf);
        match Pin::new(&mut self.stream).poll_read(cx, rbuf.unfilled()) {
            Poll::Ready(Ok(())) => Ok(rbuf.filled().len()),
            Poll::Ready(Err(e)) => Err(e),
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

#[allow(unsafe_code)]
impl<S: HyperWrite + Unpin> io::Write for AsyncIoBridge<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cx.is_null() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // SAFETY: Valid active poll `Context` installed by the driver around this call.
        let cx = unsafe { &mut *self.cx };
        match Pin::new(&mut self.stream).poll_write(cx, buf) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.cx.is_null() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // SAFETY: Valid active poll `Context` installed by the driver around this call.
        let cx = unsafe { &mut *self.cx };
        match Pin::new(&mut self.stream).poll_flush(cx) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

// ============================================================================
// Full-Duplex NativeFutureTask WebSocket Driver (Zero Tokio, Zero Deadlock!)
// ============================================================================

type SendResultState = (Option<Result<(), String>>, Option<Waker>);

struct SendResultSlot {
    done: Mutex<SendResultState>,
}

impl SendResultSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: Mutex::new((None, None)),
        })
    }

    fn complete(&self, res: Result<(), String>) {
        let waker = {
            let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            g.0 = Some(res);
            g.1.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    async fn wait(&self) -> Result<(), String> {
        poll_fn(|cx| {
            let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(res) = g.0.take() {
                return Poll::Ready(res);
            }
            g.1 = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

struct OutgoingItem {
    msg: WsMessage,
    ack: Arc<SendResultSlot>,
}

enum WsNextItem {
    Text(String),
    Binary(Vec<u8>),
    Close(CloseEvent::Owned),
}

struct WsChannelInner {
    outgoing: VecDeque<OutgoingItem>,
    incoming: VecDeque<Result<WsNextItem, String>>,
    driver_waker: Option<Waker>,
    reader_wakers: VecDeque<(u64, Waker)>,
    next_reader_id: u64,
    send_closed: bool,
    recv_closed: bool,
    handle_dropped: bool,
}

/// Shared channel state referenced by BOTH [`WebSocketHandle`] and the background
/// `run_ws_driver` task. Does NOT hold `NativeTaskHandle` (`NB-64`: zero `Arc` cycle!).
pub(crate) struct WebSocketShared {
    chan: Mutex<WsChannelInner>,
    close: OnceLock<CloseEvent::Owned>,
}

/// Exclusive user-facing handle owning the driver's [`NativeTaskHandle`] (`NB-64`).
/// Dropping `WebSocketHandle` marks the connection closed, wakes the driver & all
/// waiting readers, and cancels the driver task so the socket and state are reclaimed!
pub(crate) struct WebSocketHandle {
    pub(crate) shared: Arc<WebSocketShared>,
    driver: Mutex<Option<NativeTaskHandle>>,
}

impl Drop for WebSocketHandle {
    fn drop(&mut self) {
        let (pending_sends, reader_wakers, driver_waker) = {
            let mut g = self
                .shared
                .chan
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            g.handle_dropped = true;
            g.send_closed = true;
            g.recv_closed = true;
            let sends: Vec<OutgoingItem> = g.outgoing.drain(..).collect();
            let readers: Vec<Waker> = g.reader_wakers.drain(..).map(|(_, w)| w).collect();
            let dw = g.driver_waker.take();
            (sends, readers, dw)
        };
        for item in pending_sends {
            item.ack.complete(Err(
                "WebSocket send failed: the connection is closed".to_string()
            ));
        }
        for w in reader_wakers {
            w.wake();
        }
        if let Some(w) = driver_waker {
            w.wake();
        }
        if let Some(handle) = self
            .driver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.cancel();
        }
    }
}

impl WebSocketHandle {
    fn new_with_ws(ws: TungsteniteWs<AsyncIoBridge<WsTransport>>) -> Self {
        let shared = Arc::new(WebSocketShared {
            chan: Mutex::new(WsChannelInner {
                outgoing: VecDeque::new(),
                incoming: VecDeque::new(),
                driver_waker: None,
                reader_wakers: VecDeque::new(),
                next_reader_id: 1,
                send_closed: false,
                recv_closed: false,
                handle_dropped: false,
            }),
            close: OnceLock::new(),
        });
        let driver_shared = Arc::clone(&shared);
        let handle = spawn_native(async move {
            run_ws_driver(ws, driver_shared).await;
        });
        Self {
            shared,
            driver: Mutex::new(Some(handle)),
        }
    }
}

impl WebSocketShared {
    fn record_close(&self, ev: CloseEvent::Owned) -> &CloseEvent::Owned {
        self.close.get_or_init(|| ev)
    }

    fn finish_driver(&self, close_ev: CloseEvent::Owned, final_err: Option<String>) {
        let ev = self.record_close(close_ev).clone();
        let (pending_sends, reader_wakers) = {
            let mut g = self.chan.lock().unwrap_or_else(PoisonError::into_inner);
            g.send_closed = true;
            g.recv_closed = true;
            if let Some(err) = final_err {
                g.incoming.push_back(Err(err));
            } else {
                g.incoming.push_back(Ok(WsNextItem::Close(ev)));
            }
            let sends: Vec<OutgoingItem> = g.outgoing.drain(..).collect();
            let readers: Vec<Waker> = g.reader_wakers.drain(..).map(|(_, w)| w).collect();
            (sends, readers)
        };
        for item in pending_sends {
            item.ack.complete(Err(
                "WebSocket send failed: the connection is closed".to_string()
            ));
        }
        for w in reader_wakers {
            w.wake();
        }
    }
}

fn is_would_block(err: &WsError) -> bool {
    matches!(err, WsError::Io(e) if e.kind() == io::ErrorKind::WouldBlock)
}

async fn run_ws_driver(
    mut ws: TungsteniteWs<AsyncIoBridge<WsTransport>>,
    state: Arc<WebSocketShared>,
) {
    let mut pending_flush = false;
    let mut in_flight_ack: Option<Arc<SendResultSlot>> = None;

    poll_fn(|cx| {
        if state
            .chan
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .handle_dropped
        {
            if let Some(ack) = in_flight_ack.take() {
                ack.complete(Err(
                    "WebSocket send failed: the connection is closed".to_string()
                ));
            }
            state.finish_driver(close_event(1006, String::new()), None);
            return Poll::Ready(());
        }

        ws.get_mut().set_cx(cx);
        let mut made_progress = true;
        let mut read_skipped = false;
        while made_progress {
            made_progress = false;
            read_skipped = false;

            // 1. Flush any previously buffered outgoing frame.
            if pending_flush {
                match ws.flush() {
                    Ok(()) => {
                        pending_flush = false;
                        if let Some(ack) = in_flight_ack.take() {
                            ack.complete(Ok(()));
                        }
                        made_progress = true;
                    }
                    Err(e) if is_would_block(&e) => {}
                    Err(e) => {
                        ws.get_mut().clear_cx();
                        if let Some(ack) = in_flight_ack.take() {
                            ack.complete(Err(format!("WebSocket send failed: {e}")));
                        }
                        state.finish_driver(close_event(1006, String::new()), None);
                        return Poll::Ready(());
                    }
                }
            }

            // 2. Drain queued outgoing messages when write buffer is clear.
            if !pending_flush {
                let next_out = {
                    let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                    g.outgoing.pop_front()
                };
                if let Some(item) = next_out {
                    let OutgoingItem { msg, ack } = item;
                    let is_close = matches!(msg, WsMessage::Close(_));
                    match ws.write(msg) {
                        Ok(()) => {
                            if is_close {
                                state
                                    .chan
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .send_closed = true;
                            }
                            match ws.flush() {
                                Ok(()) => {
                                    ack.complete(Ok(()));
                                    made_progress = true;
                                }
                                Err(e) if is_would_block(&e) => {
                                    pending_flush = true;
                                    in_flight_ack = Some(ack);
                                }
                                Err(e) => {
                                    ws.get_mut().clear_cx();
                                    ack.complete(Err(format!("WebSocket send failed: {e}")));
                                    state.finish_driver(close_event(1006, String::new()), None);
                                    return Poll::Ready(());
                                }
                            }
                        }
                        Err(WsError::WriteBufferFull(returned_msg)) => {
                            let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                            g.outgoing.push_front(OutgoingItem {
                                msg: *returned_msg,
                                ack,
                            });
                            pending_flush = true;
                        }
                        Err(e) if is_would_block(&e) => {
                            pending_flush = true;
                            in_flight_ack = Some(ack);
                        }
                        Err(e) => {
                            ack.complete(Err(format!("WebSocket send failed: {e}")));
                            if matches!(e, WsError::ConnectionClosed | WsError::AlreadyClosed) {
                                ws.get_mut().clear_cx();
                                state.finish_driver(close_event(1006, String::new()), None);
                                return Poll::Ready(());
                            }
                        }
                    }
                }
            }

            // 3. Pump incoming frames while bounded queue has room (independent of send!).
            let can_read = {
                let g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                g.incoming.len() < MAX_INCOMING_QUEUE
            };
            if !can_read {
                read_skipped = true;
            } else {
                match ws.read() {
                    Ok(WsMessage::Text(text)) => {
                        let waker = {
                            let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                            g.incoming
                                .push_back(Ok(WsNextItem::Text(text.as_str().to_string())));
                            g.reader_wakers.pop_front().map(|(_, w)| w)
                        };
                        if let Some(w) = waker {
                            w.wake();
                        }
                        made_progress = true;
                    }
                    Ok(WsMessage::Binary(bytes)) => {
                        let waker = {
                            let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                            g.incoming.push_back(Ok(WsNextItem::Binary(bytes.to_vec())));
                            g.reader_wakers.pop_front().map(|(_, w)| w)
                        };
                        if let Some(w) = waker {
                            w.wake();
                        }
                        made_progress = true;
                    }
                    Ok(WsMessage::Close(frame)) => {
                        let close = frame.map_or_else(
                            || close_event(1005, String::new()),
                            |f| close_event(u16::from(f.code), f.reason.as_str().to_string()),
                        );
                        // Best-effort flush any queued close-echo frame.
                        let flush_res = ws.flush();
                        ws.get_mut().clear_cx();
                        if let Some(ack) = in_flight_ack.take() {
                            match flush_res {
                                Ok(()) => ack.complete(Ok(())),
                                Err(_) => ack.complete(Err(
                                    "WebSocket send failed: the connection is closed".to_string(),
                                )),
                            }
                        }
                        state.finish_driver(close, None);
                        return Poll::Ready(());
                    }
                    Ok(WsMessage::Ping(_)) => {
                        // Tungstenite automatically queues a Pong; flush best-effort.
                        if let Err(e) = ws.flush()
                            && is_would_block(&e)
                        {
                            pending_flush = true;
                        }
                        made_progress = true;
                    }
                    Ok(WsMessage::Pong(_) | WsMessage::Frame(_)) => {
                        made_progress = true;
                    }
                    Err(e) if is_would_block(&e) => {}
                    Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                        ws.get_mut().clear_cx();
                        if let Some(ack) = in_flight_ack.take() {
                            ack.complete(Err(
                                "WebSocket send failed: the connection is closed".to_string()
                            ));
                        }
                        state.finish_driver(close_event(1006, String::new()), None);
                        return Poll::Ready(());
                    }
                    Err(e) => {
                        ws.get_mut().clear_cx();
                        if let Some(ack) = in_flight_ack.take() {
                            ack.complete(Err(format!("WebSocket send failed: {e}")));
                        }
                        state.finish_driver(
                            close_event(1006, String::new()),
                            Some(format!("WebSocket receive failed: {e}")),
                        );
                        return Poll::Ready(());
                    }
                }
            }
        }

        ws.get_mut().clear_cx();
        // Register driver waker and re-check outgoing queue / handle_dropped so a racing
        // `send()` or `WebSocketHandle::drop` never misses us!
        let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
        if g.handle_dropped {
            drop(g);
            if let Some(ack) = in_flight_ack.take() {
                ack.complete(Err(
                    "WebSocket send failed: the connection is closed".to_string()
                ));
            }
            state.finish_driver(close_event(1006, String::new()), None);
            return Poll::Ready(());
        }
        if (!pending_flush && !g.outgoing.is_empty())
            || (read_skipped && g.incoming.len() < MAX_INCOMING_QUEUE)
        {
            cx.waker().wake_by_ref();
        } else {
            g.driver_waker = Some(cx.waker().clone());
        }
        Poll::Pending
    })
    .await;
}

pub mod ws {
    use crate::WebSocketHandle;

    pub struct WebSocket {
        pub(crate) inner: WebSocketHandle,
    }

    impl WebSocket {
        pub(crate) fn new(inner: WebSocketHandle) -> Self {
            Self { inner }
        }
    }
}

fn optional_timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
    let &last = bytes.last()?;
    if (last & 0x80) != 0 {
        return None;
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Some(Duration::from_nanos(u64::MAX));
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    let val = u64::from_le_bytes(buf);
    (val > 0).then(|| Duration::from_nanos(val))
}

fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

fn close_event(code: u16, reason: String) -> CloseEvent::Owned {
    CloseEvent::Owned {
        code: i64::from(code),
        reason,
    }
}

enum WsConnectError {
    Io(String),
    Timeout { message: String, duration: Duration },
}

async fn perform_client_handshake(
    request: tungstenite::handshake::client::Request,
    transport: WsTransport,
) -> Result<TungsteniteWs<AsyncIoBridge<WsTransport>>, WsError> {
    let mut pending_start = Some((request, AsyncIoBridge::new(transport)));
    let mut mid_opt: Option<
        tungstenite::handshake::MidHandshake<
            tungstenite::ClientHandshake<AsyncIoBridge<WsTransport>>,
        >,
    > = None;

    poll_fn(|cx| {
        let res = if let Some((req, mut io)) = pending_start.take() {
            io.set_cx(cx);
            tungstenite::client(req, io)
        } else if let Some(mut mid) = mid_opt.take() {
            mid.get_mut().get_mut().set_cx(cx);
            mid.handshake()
        } else {
            unreachable!("WebSocket client handshake polled after completion");
        };

        match res {
            Ok((mut ws, _resp)) => {
                ws.get_mut().clear_cx();
                Poll::Ready(Ok(ws))
            }
            Err(HandshakeError::Interrupted(mut mid)) => {
                mid.get_mut().get_mut().clear_cx();
                mid_opt = Some(mid);
                Poll::Pending
            }
            Err(HandshakeError::Failure(err)) => Poll::Ready(Err(err)),
        }
    })
    .await
}

struct WsTransportOptions {
    proxy_matcher: ProxyMatcher,
    tls_config: Option<Arc<ClientConfig>>,
}

async fn connect_ws_inner_with_options(
    url_str: String,
    headers: Vec<(String, String)>,
    options: WsTransportOptions,
) -> Result<crate::ws::WebSocket, String> {
    let parsed =
        url::Url::parse(&url_str).map_err(|e| format!("invalid WebSocket URL '{url_str}': {e}"))?;
    let scheme = parsed.scheme();
    let use_tls = match scheme {
        "ws" => false,
        "wss" => true,
        other => {
            return Err(format!(
                "invalid WebSocket URL '{url_str}': unsupported scheme '{other}'"
            ));
        }
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("invalid WebSocket URL '{url_str}': missing host"))?
        .to_string();
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if use_tls { 443 } else { 80 });

    let clean_url = sanitize_url(&parsed);
    let mut request = clean_url
        .as_str()
        .into_client_request()
        .map_err(|error| format!("invalid WebSocket URL '{url_str}': {error}"))?;

    let mut has_authorization = false;
    let mut caller_proxy_auth: Option<String> = None;
    for (name, value) in &headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| format!("invalid WebSocket header name '{name}': {error}"))?;
        let value = HeaderValue::from_str(value)
            .map_err(|error| format!("invalid WebSocket header value for '{name}': {error}"))?;
        if name == PROXY_AUTHORIZATION {
            // Keep caller's Proxy-Authorization for CONNECT, never forward to origin.
            if caller_proxy_auth.is_none()
                && let Ok(v) = value.to_str()
            {
                caller_proxy_auth = Some(v.to_string());
            }
            continue;
        }
        if name == AUTHORIZATION {
            has_authorization = true;
        }
        request.headers_mut().insert(name, value);
    }

    if !has_authorization && let Some(basic_auth) = basic_auth_from_url(&parsed) {
        let hv = HeaderValue::from_str(&basic_auth)
            .map_err(|e| format!("invalid WebSocket Authorization header: {e}"))?;
        request.headers_mut().insert(AUTHORIZATION, hv);
    }

    let target_addr = format_host_port(&host, port);
    let proxy = resolve_proxy(&parsed, &options.proxy_matcher)
        .map_err(|e| format!("WebSocket proxy configuration failed: {e}"))?;
    let tcp_addr = proxy
        .as_ref()
        .map_or(target_addr.as_str(), |p| p.connect_addr.as_str());

    let tcp = AsyncTcpStream::connect(tcp_addr)
        .await
        .map_err(|e| format!("WebSocket connect failed: {e}"))?;

    if let Some(proxy_cfg) = proxy.as_ref() {
        let proxy_auth = caller_proxy_auth
            .as_deref()
            .or(proxy_cfg.basic_auth.as_deref());
        establish_http_proxy_tunnel(&tcp, &target_addr, proxy_auth)
            .await
            .map_err(|e| format!("WebSocket proxy CONNECT failed: {e}"))?;
    }

    let transport = if use_tls {
        let server_name = server_name_from_host(&host)
            .map_err(|e| format!("WebSocket invalid TLS server name '{host}': {e}"))?;
        let tls_cfg = options
            .tls_config
            .as_ref()
            .map_or_else(tls_client_config, Arc::clone);
        let tls = TlsStream::connect(tcp, server_name, tls_cfg)
            .await
            .map_err(|e| format!("WebSocket TLS handshake failed: {e}"))?;
        WsTransport::Tls(Box::new(tls))
    } else {
        WsTransport::Plain(tcp)
    };

    let ws = perform_client_handshake(request, transport)
        .await
        .map_err(|e| format!("WebSocket connect failed: {e}"))?;
    Ok(crate::ws::WebSocket::new(WebSocketHandle::new_with_ws(ws)))
}

async fn connect_ws_async_with_options(
    url: String,
    headers: Vec<(String, String)>,
    limit_opt: Option<Duration>,
    options: WsTransportOptions,
) -> Result<crate::ws::WebSocket, WsConnectError> {
    let fut = connect_ws_inner_with_options(url.clone(), headers, options);
    let res = match limit_opt {
        Some(duration) => match ConnectDeadline::start(duration).run(fut).await {
            Ok(result) => result,
            Err(_) => {
                return Err(WsConnectError::Timeout {
                    message: format!("Connecting WebSocket to '{url}' timed out"),
                    duration,
                });
            }
        },
        None => fut.await,
    };
    res.map_err(WsConnectError::Io)
}

async fn connect_ws_async(
    url: String,
    headers: Vec<(String, String)>,
    limit_opt: Option<Duration>,
) -> Result<crate::ws::WebSocket, WsConnectError> {
    let options = WsTransportOptions {
        proxy_matcher: ProxyMatcher::from_env(),
        tls_config: None,
    };
    connect_ws_async_with_options(url, headers, limit_opt, options).await
}

struct NextWsFrameFuture {
    inner: Arc<WebSocketShared>,
    reader_id: Option<u64>,
}

impl std::future::Future for NextWsFrameFuture {
    type Output = Result<WsNextItem, String>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut g = this
            .inner
            .chan
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(item) = g.incoming.pop_front() {
            if let Some(id) = this.reader_id.take()
                && let Some(pos) = g.reader_wakers.iter().position(|(wid, _)| *wid == id)
            {
                g.reader_wakers.remove(pos);
            }
            if let Some(dw) = g.driver_waker.take() {
                drop(g);
                dw.wake();
            }
            return Poll::Ready(item);
        }
        if g.recv_closed {
            if let Some(id) = this.reader_id.take()
                && let Some(pos) = g.reader_wakers.iter().position(|(wid, _)| *wid == id)
            {
                g.reader_wakers.remove(pos);
            }
            let close = this
                .inner
                .close
                .get()
                .cloned()
                .unwrap_or_else(|| close_event(1006, String::new()));
            return Poll::Ready(Ok(WsNextItem::Close(close)));
        }
        // Register or update this reader's waker in `reader_wakers` (`NB-51`: multi-reader safe).
        if let Some(id) = this.reader_id {
            if let Some((_, existing)) = g.reader_wakers.iter_mut().find(|(wid, _)| *wid == id) {
                existing.clone_from(cx.waker());
            } else {
                g.reader_wakers.push_back((id, cx.waker().clone()));
            }
        } else {
            let id = g.next_reader_id;
            g.next_reader_id = g.next_reader_id.wrapping_add(1).max(1);
            this.reader_id = Some(id);
            g.reader_wakers.push_back((id, cx.waker().clone()));
        }
        let dw = g.driver_waker.take();
        drop(g);
        if let Some(w) = dw {
            w.wake();
        }
        Poll::Pending
    }
}

impl Drop for NextWsFrameFuture {
    fn drop(&mut self) {
        if let Some(id) = self.reader_id.take() {
            let next_waker = {
                let mut g = self
                    .inner
                    .chan
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(pos) = g.reader_wakers.iter().position(|(wid, _)| *wid == id) {
                    g.reader_wakers.remove(pos);
                    None
                } else if !g.incoming.is_empty() || g.recv_closed {
                    // Our waiter was already popped to consume a frame/close; relay wakeup to
                    // the next waiting reader so it does not stall.
                    g.reader_wakers.pop_front().map(|(_, w)| w)
                } else {
                    None
                }
            };
            if let Some(w) = next_waker {
                w.wake();
            }
        }
    }
}

async fn next_ws_frame(inner: Arc<WebSocketShared>) -> Result<WsNextItem, String> {
    NextWsFrameFuture {
        inner,
        reader_id: None,
    }
    .await
}

async fn send_ws_frame(inner: Arc<WebSocketShared>, frame: WsMessage) -> Result<(), String> {
    let ack = SendResultSlot::new();
    let driver_waker = {
        let mut g = inner.chan.lock().unwrap_or_else(PoisonError::into_inner);
        if g.send_closed {
            return Err("WebSocket send failed: the connection is closed".to_string());
        }
        g.outgoing.push_back(OutgoingItem {
            msg: frame,
            ack: Arc::clone(&ack),
        });
        g.driver_waker.take()
    };
    if let Some(w) = driver_waker {
        w.wake();
    }
    ack.wait().await
}

impl crate::bindings::ws::Rust for Natives {
    async fn _connect(
        url: String,
        headers: Vec<(String, String)>,
        timeout_nanos: BigInt,
    ) -> Result<crate::ws::WebSocket, ConnectError> {
        let limit = optional_timeout_from_le_bytes(&timeout_nanos.0);

        match connect_ws_async(url, headers, limit).await {
            Ok(ws) => Ok(ws),
            Err(WsConnectError::Io(message)) => Err(ConnectError::Io(Io::Owned { message })),
            Err(WsConnectError::Timeout { message, duration }) => {
                Err(ConnectError::Timeout(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                }))
            }
        }
    }
}

impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
    async fn send<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        data: AsyncRoot<'s, Any>,
    ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        let frame = cx.with_gc(|gc| match gc.borrow(&data).kind() {
            ValueKind::Str(s) => Ok(WsMessage::text(s.to_owned())),
            ValueKind::Bytes(bytes) => Ok(WsMessage::binary(bytes.to_vec())),
            _ => Err("WebSocket send failed: data must be string or uint8array".to_string()),
        });

        let frame = match frame {
            Ok(frame) => frame,
            Err(message) => {
                return Err(AsyncGcThrow::Error(
                    cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                ));
            }
        };

        match send_ws_frame(Arc::clone(&self.inner.shared), frame).await {
            Ok(()) => Ok(()),
            Err(message) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
        }
    }

    async fn next<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        match next_ws_frame(Arc::clone(&self.inner.shared)).await {
            Ok(WsNextItem::Text(text)) => Ok(cx.with_gc(|gc| gc.alloc_async(text).into_any())),
            Ok(WsNextItem::Binary(bytes)) => Ok(cx.with_gc(|gc| gc.alloc_async(bytes).into_any())),
            Ok(WsNextItem::Close(close)) => Ok(cx.with_gc(|gc| gc.alloc_async(close).into_any())),
            Err(message) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
        }
    }

    async fn close(
        &self,
        code: i64,
        reason: String,
    ) -> Result<(), OwnedThrow<InvalidArgument::Owned>> {
        // RFC 6455 §7.4: only codes an endpoint may send are valid.
        let close_code = match u16::try_from(code).map(CloseCode::from) {
            Ok(close_code) if close_code.is_allowed() => close_code,
            Ok(_) | Err(_) => {
                return Err(OwnedThrow::Error(InvalidArgument::Owned {
                    message: format!("{code} is not a valid WebSocket close code"),
                }));
            }
        };

        // RFC 6455 §5.5: close frame payload max 125 bytes (2 for status code, 123 for reason).
        if reason.len() > 123 {
            return Err(OwnedThrow::Error(InvalidArgument::Owned {
                message: format!(
                    "WebSocket close reason is {} bytes; a close frame carries at most 123",
                    reason.len()
                ),
            }));
        }

        let _ = send_ws_frame(
            Arc::clone(&self.inner.shared),
            WsMessage::Close(Some(CloseFrame {
                code: close_code,
                reason: reason.into(),
            })),
        )
        .await;

        Ok(())
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::items_after_statements, unsafe_code)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        future::Future,
        sync::{
            Condvar,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    use bex2_abi::{OSWorker, Runtime};
    use bex2_async_io::AsyncTcpListener;
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};

    use super::*;
    use crate::bindings::ws::WebSocket::Rust as _;

    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    fn run_on_bex_scheduler<F, T>(workers: usize, fut: F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let _guard = TEST_SCHED_LOCK.lock().unwrap();
        let _ = bex2_netpoll::BexNetPoller::global();

        let done = Arc::new((Mutex::new(None::<T>), Condvar::new()));
        let done_bg = Arc::clone(&done);
        let stop_root = Arc::new(AtomicBool::new(false));
        let stop_root_bg = Arc::clone(&stop_root);

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), workers);
        let mut main_worker = OSWorker::new(Arc::clone(&rt));

        let _handle = sched.spawn_native_future(async move {
            let val = fut.await;
            {
                let (lock, cv) = &*done_bg;
                *lock.lock().unwrap() = Some(val);
                cv.notify_all();
            }
            stop_root_bg.store(true, Ordering::Release);
        });

        STOP_FLAG_PTR.store(Arc::as_ptr(&stop_root) as usize, Ordering::Release);

        unsafe extern "C" fn wait_root(
            mut worker: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            let flag = unsafe { &*(STOP_FLAG_PTR.load(Ordering::Acquire) as *const AtomicBool) };
            while !flag.load(Ordering::Acquire) {
                worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
            }
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            worker
        }

        let _ = unsafe { sched.run_rust_root_task(&mut main_worker, wait_root, ptr::null(), 0) };

        let (lock, _) = &*done;
        lock.lock()
            .unwrap()
            .take()
            .expect("future completed before root exited")
    }

    async fn accept_ws_server(
        stream: AsyncTcpStream,
    ) -> Result<TungsteniteWs<AsyncIoBridge<WsTransport>>, WsError> {
        let mut pending_start = Some(AsyncIoBridge::new(WsTransport::Plain(stream)));
        let mut mid_opt: Option<
            tungstenite::handshake::MidHandshake<
                tungstenite::ServerHandshake<
                    AsyncIoBridge<WsTransport>,
                    tungstenite::handshake::server::NoCallback,
                >,
            >,
        > = None;
        poll_fn(|cx| {
            let res = if let Some(mut io) = pending_start.take() {
                io.set_cx(cx);
                tungstenite::accept(io)
            } else if let Some(mut mid) = mid_opt.take() {
                mid.get_mut().get_mut().set_cx(cx);
                mid.handshake()
            } else {
                unreachable!("server handshake polled after completion");
            };
            match res {
                Ok(mut ws) => {
                    ws.get_mut().clear_cx();
                    Poll::Ready(Ok(ws))
                }
                Err(HandshakeError::Interrupted(mut mid)) => {
                    mid.get_mut().get_mut().clear_cx();
                    mid_opt = Some(mid);
                    Poll::Pending
                }
                Err(HandshakeError::Failure(e)) => Poll::Ready(Err(e)),
            }
        })
        .await
    }

    #[test]
    fn ws_loopback_text_binary_and_close_handshake() {
        run_on_bex_scheduler(2, async {
            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server_done = Arc::new(AtomicBool::new(false));
            let server_done_bg = Arc::clone(&server_done);
            let _server = spawn_native(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = accept_ws_server(stream).await.unwrap();
                poll_fn(|cx| {
                    ws.get_mut().set_cx(cx);
                    loop {
                        match ws.read() {
                            Ok(WsMessage::Text(t)) => {
                                let _ = ws.write(WsMessage::text(t));
                                let _ = ws.flush();
                            }
                            Ok(WsMessage::Binary(b)) => {
                                let _ = ws.write(WsMessage::binary(b));
                                let _ = ws.flush();
                            }
                            Ok(WsMessage::Close(_)) => {
                                let _ = ws.flush();
                                ws.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                            Ok(_) => {}
                            Err(e) if is_would_block(&e) => {
                                let _ = ws.flush();
                                ws.get_mut().clear_cx();
                                return Poll::Pending;
                            }
                            Err(_) => {
                                ws.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                        }
                    }
                })
                .await;
                server_done_bg.store(true, Ordering::Release);
            });

            let url = format!("ws://{addr}/ws");
            let client = connect_ws_async(url, Vec::new(), Some(Duration::from_secs(5)))
                .await
                .unwrap_or_else(|_| panic!("WS connect failed"));

            // Invalid close code and overlong reason fail validation.
            assert!(client.close(1006, String::new()).await.is_err());
            assert!(client.close(1000, "x".repeat(124)).await.is_err());

            send_ws_frame(
                Arc::clone(&client.inner.shared),
                WsMessage::text("hello ws"),
            )
            .await
            .unwrap();
            match next_ws_frame(Arc::clone(&client.inner.shared))
                .await
                .unwrap()
            {
                WsNextItem::Text(t) => assert_eq!(t, "hello ws"),
                _ => panic!("expected text frame"),
            }

            send_ws_frame(
                Arc::clone(&client.inner.shared),
                WsMessage::binary(vec![1_u8, 2, 3]),
            )
            .await
            .unwrap();
            match next_ws_frame(Arc::clone(&client.inner.shared))
                .await
                .unwrap()
            {
                WsNextItem::Binary(b) => assert_eq!(b, vec![1_u8, 2, 3]),
                _ => panic!("expected binary frame"),
            }

            client.close(1000, "bye".to_string()).await.unwrap();
            match next_ws_frame(Arc::clone(&client.inner.shared))
                .await
                .unwrap()
            {
                WsNextItem::Close(ev) => {
                    assert_eq!(ev.code, 1000);
                    assert_eq!(ev.reason, "bye");
                }
                _ => panic!("expected close event"),
            }
            // Repeated next after close returns the same CloseEvent.
            match next_ws_frame(Arc::clone(&client.inner.shared))
                .await
                .unwrap()
            {
                WsNextItem::Close(ev) => assert_eq!(ev.code, 1000),
                _ => panic!("expected repeated close event"),
            }

            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
        });
    }

    const TEST_CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBczCCARqgAwIBAgIUJAdJRAqrXGAa3I7HDs5+ocwAbbgwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAXMRUwEwYDVQQDDAxCZXgyIFRlc3QgQ0EwWTATBgcqhkjOPQIB\n\
BggqhkjOPQMBBwNCAAQ7oc2TDXhyBhXS21NI/ogIiDVCi6UQedYHV9QQNyFo2/TA\n\
Eh4rrgp83OSIImd8xbfaWxI65/uDCWFtgWDhCH2Ao0IwQDAdBgNVHQ4EFgQUvWfv\n\
QTNLbgSIhLbyOjUv1BK2DqswDwYDVR0TAQH/BAUwAwEB/zAOBgNVHQ8BAf8EBAMC\n\
AQYwCgYIKoZIzj0EAwIDRwAwRAIgGISEluzQTIDCtGaCNBOcdzuPIgXFuq5WfcF2\n\
HPwoGz4CIGNltnXdvgNg5iEV8hKCxwRxYOYpmq0TBqkDJ7TQaHkR\n\
-----END CERTIFICATE-----\n";

    const TEST_LEAF_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBgDCCASagAwIBAgIUUD8G5pQq26RarFcZTiEWQNm4N4AwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggq\n\
hkjOPQMBBwNCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0XJ+GE2IsGud30OukgIn/\n\
nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3o1EwTzAMBgNVHRMBAf8EAjAAMA4G\n\
A1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARggls\n\
b2NhbGhvc3SHBH8AAAEwCgYIKoZIzj0EAwIDSAAwRQIgSsIx2WWailIcH+omQNKf\n\
mEUvEJgBk1rfLe+J0DR3ZYoCIQCgQGBIqkCD+r8w5VP4nWGLGp0TAjOi0OCq6fi8\n\
8p5VwA==\n\
-----END CERTIFICATE-----\n";

    const TEST_LEAF_KEY_PEM: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgLOeiCPn5XT/HUgct\n\
JT/fPR6CiYaD7c9JszOrQ9SQ7OShRANCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0\n\
XJ+GE2IsGud30OukgIn/nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3\n\
-----END PRIVATE KEY-----\n";

    fn load_test_tls_configs() -> (Arc<rustls::ServerConfig>, Arc<ClientConfig>) {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut ca_reader = std::io::Cursor::new(TEST_CA_CERT_PEM.as_bytes());
        let ca_certs: Vec<_> = rustls_pemfile::certs(&mut ca_reader)
            .collect::<Result<_, _>>()
            .expect("parse test CA PEM");
        let mut leaf_reader = std::io::Cursor::new(TEST_LEAF_CERT_PEM.as_bytes());
        let leaf_certs: Vec<_> = rustls_pemfile::certs(&mut leaf_reader)
            .collect::<Result<_, _>>()
            .expect("parse test leaf PEM");
        let mut key_reader = std::io::Cursor::new(TEST_LEAF_KEY_PEM.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader)
            .expect("parse test key PEM")
            .expect("missing test key");

        let server_cfg = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("server TLS versions")
            .with_no_client_auth()
            .with_single_cert(leaf_certs, key)
            .expect("server TLS cert");

        let mut roots = RootCertStore::empty();
        for cert in &ca_certs {
            roots.add(cert.clone()).expect("add test root CA cert");
        }
        let client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("client TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();

        (Arc::new(server_cfg), Arc::new(client_cfg))
    }

    async fn read_http_headers(stream: &AsyncTcpStream) -> String {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).await.unwrap();
            assert!(n > 0, "unexpected EOF while reading CONNECT headers");
            buf.push(byte[0]);
        }
        String::from_utf8(buf).unwrap()
    }

    struct CaptureHeadersCallback(Arc<Mutex<Vec<(String, String)>>>);

    impl tungstenite::handshake::server::Callback for CaptureHeadersCallback {
        fn on_request(
            self,
            req: &tungstenite::handshake::server::Request,
            resp: tungstenite::handshake::server::Response,
        ) -> Result<
            tungstenite::handshake::server::Response,
            tungstenite::handshake::server::ErrorResponse,
        > {
            let mut list = Vec::new();
            for (k, v) in req.headers() {
                if let Ok(val) = v.to_str() {
                    list.push((k.as_str().to_ascii_lowercase(), val.to_string()));
                }
            }
            *self.0.lock().unwrap() = list;
            Ok(resp)
        }
    }

    async fn accept_ws_server_capturing_headers(
        transport: WsTransport,
        captured_headers: Arc<Mutex<Vec<(String, String)>>>,
    ) -> Result<TungsteniteWs<AsyncIoBridge<WsTransport>>, WsError> {
        let mut pending_start = Some(AsyncIoBridge::new(transport));
        let mut mid_opt: Option<
            tungstenite::handshake::MidHandshake<
                tungstenite::ServerHandshake<AsyncIoBridge<WsTransport>, CaptureHeadersCallback>,
            >,
        > = None;
        let mut cb_opt = Some(CaptureHeadersCallback(captured_headers));
        poll_fn(|cx| {
            let res = if let Some(mut io) = pending_start.take() {
                io.set_cx(cx);
                tungstenite::accept_hdr(io, cb_opt.take().unwrap())
            } else if let Some(mut mid) = mid_opt.take() {
                mid.get_mut().get_mut().set_cx(cx);
                mid.handshake()
            } else {
                unreachable!("server handshake polled after completion");
            };
            match res {
                Ok(mut ws) => {
                    ws.get_mut().clear_cx();
                    Poll::Ready(Ok(ws))
                }
                Err(HandshakeError::Interrupted(mut mid)) => {
                    mid.get_mut().get_mut().clear_cx();
                    mid_opt = Some(mid);
                    Poll::Pending
                }
                Err(HandshakeError::Failure(e)) => Poll::Ready(Err(e)),
            }
        })
        .await
    }

    #[test]
    fn ws_ipv6_bracketed_tls_server_name_parsing() {
        let parsed = url::Url::parse("wss://[::1]:9443/ws").unwrap();
        assert_eq!(parsed.host_str(), Some("[::1]"));
        let sn = server_name_from_host(parsed.host_str().unwrap()).unwrap();
        assert_eq!(
            sn,
            rustls_pki_types::ServerName::IpAddress(
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST).into()
            )
        );
    }

    #[test]
    fn ws_proxy_env_and_no_proxy_resolution() {
        let matcher = ProxyMatcher::builder()
            .http("http://puser:ppass@proxy.ws:8080")
            .https("http://proxy.wss:8443")
            .no("::1, .bypass.test")
            .build();

        let ws_proxy = resolve_proxy(&url::Url::parse("ws://echo.test/ws").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(ws_proxy.connect_addr, "proxy.ws:8080");
        assert_eq!(
            ws_proxy.basic_auth.as_deref(),
            Some("Basic cHVzZXI6cHBhc3M=")
        );

        let wss_proxy = resolve_proxy(&url::Url::parse("wss://echo.test/ws").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(wss_proxy.connect_addr, "proxy.wss:8443");

        assert!(
            resolve_proxy(&url::Url::parse("wss://[::1]:9443/ws").unwrap(), &matcher)
                .unwrap()
                .is_none()
        );
        assert!(
            resolve_proxy(
                &url::Url::parse("ws://sub.bypass.test/ws").unwrap(),
                &matcher
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn ws_and_wss_loopback_via_connect_proxy_and_userinfo_basic_auth() {
        run_on_bex_scheduler(2, async {
            let (server_tls, client_tls) = load_test_tls_configs();
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let captured_connect_ws = Arc::new(Mutex::new(String::new()));
            let captured_connect_ws_bg = Arc::clone(&captured_connect_ws);
            let captured_headers_ws = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
            let captured_headers_ws_bg = Arc::clone(&captured_headers_ws);

            let captured_connect_wss = Arc::new(Mutex::new(String::new()));
            let captured_connect_wss_bg = Arc::clone(&captured_connect_wss);
            let captured_headers_wss = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
            let captured_headers_wss_bg = Arc::clone(&captured_headers_wss);

            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);

            let _proxy = spawn_native(async move {
                // Connection 1: plain `ws://` through HTTP CONNECT proxy
                let (s1, _) = proxy_listener.accept().await.unwrap();
                let c1 = read_http_headers(&s1).await;
                *captured_connect_ws_bg.lock().unwrap() = c1;
                s1.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let mut ws1 = accept_ws_server_capturing_headers(
                    WsTransport::Plain(s1),
                    captured_headers_ws_bg,
                )
                .await
                .unwrap();
                poll_fn(|cx| {
                    ws1.get_mut().set_cx(cx);
                    loop {
                        match ws1.read() {
                            Ok(WsMessage::Text(t)) => {
                                let _ = ws1.write(WsMessage::text(format!("echo:{t}")));
                                let _ = ws1.flush();
                            }
                            Ok(WsMessage::Close(_)) => {
                                let _ = ws1.flush();
                                ws1.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                            Ok(_) => {}
                            Err(e) if is_would_block(&e) => {
                                let _ = ws1.flush();
                                ws1.get_mut().clear_cx();
                                return Poll::Pending;
                            }
                            Err(_) => {
                                ws1.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                        }
                    }
                })
                .await;

                // Connection 2: `wss://` through HTTP CONNECT proxy + TLS
                let (s2, _) = proxy_listener.accept().await.unwrap();
                let c2 = read_http_headers(&s2).await;
                *captured_connect_wss_bg.lock().unwrap() = c2;
                s2.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let tls = TlsStream::accept(s2, server_tls).await.unwrap();
                let mut ws2 = accept_ws_server_capturing_headers(
                    WsTransport::Tls(Box::new(tls)),
                    captured_headers_wss_bg,
                )
                .await
                .unwrap();
                poll_fn(|cx| {
                    ws2.get_mut().set_cx(cx);
                    loop {
                        match ws2.read() {
                            Ok(WsMessage::Text(t)) => {
                                let _ = ws2.write(WsMessage::text(format!("tls:{t}")));
                                let _ = ws2.flush();
                            }
                            Ok(WsMessage::Close(_)) => {
                                let _ = ws2.flush();
                                ws2.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                            Ok(_) => {}
                            Err(e) if is_would_block(&e) => {
                                let _ = ws2.flush();
                                ws2.get_mut().clear_cx();
                                return Poll::Pending;
                            }
                            Err(_) => {
                                ws2.get_mut().clear_cx();
                                return Poll::Ready(());
                            }
                        }
                    }
                })
                .await;

                done_bg.store(true, Ordering::Release);
            });

            let proxy_url = format!("http://puser:ppass@{proxy_addr}");

            // 1. Plain WS with URL userinfo via CONNECT proxy
            let c1 = connect_ws_async_with_options(
                "ws://wsuser:wspass@origin.ws:8080/chat".to_string(),
                vec![(
                    "Proxy-Authorization".to_string(),
                    "Basic c2VjcmV0OnByb3h5".to_string(),
                )],
                Some(Duration::from_secs(5)),
                WsTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().http(&proxy_url).build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("WS via proxy failed"));
            send_ws_frame(Arc::clone(&c1.inner.shared), WsMessage::text("hi"))
                .await
                .unwrap();
            match next_ws_frame(Arc::clone(&c1.inner.shared)).await.unwrap() {
                WsNextItem::Text(t) => assert_eq!(t, "echo:hi"),
                _ => panic!("expected echo text"),
            }
            c1.close(1000, String::new()).await.unwrap();
            let _ = next_ws_frame(Arc::clone(&c1.inner.shared)).await;

            // 2. Secure WSS with explicit Authorization header beating URL userinfo via CONNECT proxy
            let c2 = connect_ws_async_with_options(
                "wss://wsuser:wspass@localhost:443/secure".to_string(),
                vec![("Authorization".to_string(), "Bearer override".to_string())],
                Some(Duration::from_secs(5)),
                WsTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().https(&proxy_url).build(),
                    tls_config: Some(client_tls),
                },
            )
            .await
            .unwrap_or_else(|_| panic!("WSS via proxy failed"));
            send_ws_frame(Arc::clone(&c2.inner.shared), WsMessage::text("secret"))
                .await
                .unwrap();
            match next_ws_frame(Arc::clone(&c2.inner.shared)).await.unwrap() {
                WsNextItem::Text(t) => assert_eq!(t, "tls:secret"),
                _ => panic!("expected tls echo text"),
            }
            c2.close(1000, String::new()).await.unwrap();
            let _ = next_ws_frame(Arc::clone(&c2.inner.shared)).await;

            while !done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }

            let conn1 = captured_connect_ws.lock().unwrap().clone();
            assert!(conn1.starts_with("CONNECT origin.ws:8080 HTTP/1.1\r\n"));
            assert!(
                conn1
                    .to_ascii_lowercase()
                    .contains("proxy-authorization: basic c2vjcmv0onbyb3h5")
            );
            let hdrs1 = captured_headers_ws.lock().unwrap().clone();
            assert!(
                hdrs1
                    .iter()
                    .any(|(k, v)| k == "authorization" && v == "Basic d3N1c2VyOndzcGFzcw=="),
                "expected synthesized WS Basic auth, got {hdrs1:?}"
            );
            assert!(
                !hdrs1.iter().any(|(k, _)| k == "proxy-authorization"),
                "Proxy-Authorization must not reach WS origin: {hdrs1:?}"
            );

            let conn2 = captured_connect_wss.lock().unwrap().clone();
            assert!(conn2.starts_with("CONNECT localhost:443 HTTP/1.1\r\n"));
            assert!(
                conn2
                    .to_ascii_lowercase()
                    .contains("proxy-authorization: basic chvzzxi6chbhc3m=")
            );
            let hdrs2 = captured_headers_wss.lock().unwrap().clone();
            assert!(
                hdrs2
                    .iter()
                    .any(|(k, v)| k == "authorization" && v == "Bearer override"),
                "expected explicit Authorization override, got {hdrs2:?}"
            );
        });
    }
}
