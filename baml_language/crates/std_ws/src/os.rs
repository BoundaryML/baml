//! `baml.ws` on the operating system: tungstenite over `bex2_async_io` TCP and rustls.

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

use baml_native_rt::{Any, AsyncCx, AsyncRoot, BigInt, Shared, ValueKind};
use bex2_async_io::{
    AsyncTcpStream, ConnectDeadline, MaybeTlsStream, NativeTaskHandle, TlsStream,
    proxy::{
        ProxyMatcher, establish_http_proxy_tunnel, format_host_port, resolve_proxy, sanitize_url,
    },
    server_name_from_host, spawn_native,
};
use hyper::{
    rt::{Read as HyperRead, ReadBuf, Write as HyperWrite},
    upgrade::Upgraded,
};
use rustls::{ClientConfig, RootCertStore};
use tungstenite::{
    Error as WsError, HandshakeError, Message as WsMessage, WebSocket as TungsteniteWs,
    client::IntoClientRequest as _,
    protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
};

use crate::{
    MAX_MESSAGE_BYTES,
    bindings::{
        AsyncGcThrow, AsyncPanic, OwnedThrow,
        errors::{InvalidArgument, Io, Timeout},
        http::_Upgraded,
        panics::Unreachable,
        ws::{CloseEvent, ConnectError, WebSocket as WebSocketBindings},
    },
    check_close_args, close_event, duration_to_owned, optional_timeout_from_le_bytes,
    redact_ws_url, validate_ws_headers, validate_ws_url,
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

/// A connection a WebSocket runs over: one `baml.ws.connect` opened, or one
/// `baml.http.Server` upgraded.
trait WsIo: HyperRead + HyperWrite + Send + Unpin {}

impl<S: HyperRead + HyperWrite + Send + Unpin> WsIo for S {}

type WsTransport = Box<dyn WsIo>;

/// What `baml.http.Server` makes a `baml.http._Upgraded` of: the connection
/// it upgraded, until `_accept_upgraded` takes it. `std_http` spells the same
/// type; see [`Shared`] for why it is not a type of its own.
type UpgradedConn = Shared<Mutex<Option<Upgraded>>, _Upgraded::Instance>;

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

/// Writes everything queued up to the reply to the peer's close. As a server,
/// tungstenite reports `ConnectionClosed` once it has handed the reply to the
/// transport, without flushing that, and TLS may still hold it. Called again
/// after that, it reports `AlreadyClosed`.
fn flush_close<S: HyperRead + HyperWrite + Unpin>(
    ws: &mut TungsteniteWs<AsyncIoBridge<S>>,
) -> Result<(), WsError> {
    match ws.flush() {
        Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
            io::Write::flush(ws.get_mut()).map_err(WsError::Io)
        }
        result => result,
    }
}

/// How long the reply to the peer's close may take to write. A peer that closes
/// and then stops reading would otherwise keep the caller from the close event.
const CLOSE_REPLY_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// Ends the driver after the peer's `close`. `flushed`: everything sent before
/// it was written.
fn finish_close(
    state: &WebSocketShared,
    close: CloseEvent::Owned,
    in_flight_ack: Option<Arc<SendResultSlot>>,
    flushed: bool,
) {
    if let Some(ack) = in_flight_ack {
        ack.complete(if flushed {
            Ok(())
        } else {
            Err("WebSocket send failed: the connection is closed".to_string())
        });
    }
    state.finish_driver(close, None);
}

async fn run_ws_driver(
    mut ws: TungsteniteWs<AsyncIoBridge<WsTransport>>,
    state: Arc<WebSocketShared>,
) {
    let mut pending_flush = false;
    let mut in_flight_ack: Option<Arc<SendResultSlot>> = None;
    // The peer's close and the time left to reply, while the reply to it is
    // still being written.
    let mut closing: Option<(CloseEvent::Owned, Pin<Box<bex2_async_io::BexSleep>>)> = None;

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

        if let Some((close, mut expired)) = closing.take() {
            let flush_res = flush_close(&mut ws);
            ws.get_mut().clear_cx();
            if flush_res.as_ref().is_err_and(is_would_block)
                && expired.as_mut().poll(cx).is_pending()
            {
                closing = Some((close, expired));
                // `WebSocketHandle::drop` sets this before it takes the waker.
                let mut g = state.chan.lock().unwrap_or_else(PoisonError::into_inner);
                if g.handle_dropped {
                    cx.waker().wake_by_ref();
                } else {
                    g.driver_waker = Some(cx.waker().clone());
                }
                return Poll::Pending;
            }
            finish_close(&state, close, in_flight_ack.take(), flush_res.is_ok());
            return Poll::Ready(());
        }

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
                // Still touch the connection: it is how a closed one is
                // noticed, and what registers this task to be woken by it.
                if !pending_flush {
                    match ws.flush() {
                        Ok(()) => {}
                        Err(e) if is_would_block(&e) => pending_flush = true,
                        Err(_) => {
                            ws.get_mut().clear_cx();
                            state.finish_driver(close_event(1006, String::new()), None);
                            return Poll::Ready(());
                        }
                    }
                }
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
                        // tungstenite queued the reply; the connection is
                        // done once it is written.
                        let flush_res = flush_close(&mut ws);
                        ws.get_mut().clear_cx();
                        if flush_res.as_ref().is_err_and(is_would_block) {
                            let expired = Box::pin(bex2_async_io::sleep(CLOSE_REPLY_TIMEOUT));
                            closing = Some((close, expired));
                            cx.waker().wake_by_ref();
                            return Poll::Pending;
                        }
                        finish_close(&state, close, in_flight_ack.take(), flush_res.is_ok());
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
    use super::WebSocketHandle;

    pub(crate) enum WebSocketInner {
        Os(WebSocketHandle),
        Host(crate::web::Socket),
    }

    pub struct WebSocket {
        pub(crate) inner: WebSocketInner,
    }

    impl WebSocket {
        pub(crate) fn new(inner: WebSocketHandle) -> Self {
            Self {
                inner: WebSocketInner::Os(inner),
            }
        }

        pub(crate) fn from_host(inner: crate::web::Socket) -> Self {
            Self {
                inner: WebSocketInner::Host(inner),
            }
        }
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
            tungstenite::client::client_with_config(req, io, Some(ws_config()))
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

/// One limit however the message is framed, since a host's `WebSocket` does not
/// show the frames.
fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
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
    baml_native_rt::sysop::require(baml_native_rt::sysop::WEBSOCKET, "websocket")?;
    let (parsed, use_tls, host) = validate_ws_url(&url_str)?;
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if use_tls { 443 } else { 80 });

    let clean_url = sanitize_url(&parsed);
    let mut request = clean_url
        .as_str()
        .into_client_request()
        .map_err(|error| format!("invalid WebSocket URL '{clean_url}': {error}"))?;

    let validated = validate_ws_headers(&headers, &parsed)?;
    let caller_proxy_auth = validated.proxy_auth;
    for (name, value) in validated.headers {
        request.headers_mut().insert(name, value);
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

    let mut proxy_io = if let Some(proxy_cfg) = proxy.as_ref()
        && proxy_cfg.use_tls
    {
        let proxy_sn = server_name_from_host(&proxy_cfg.host).map_err(|e| {
            format!(
                "WebSocket invalid proxy TLS server name '{}': {e}",
                proxy_cfg.host
            )
        })?;
        let tls_cfg = options
            .tls_config
            .as_ref()
            .map_or_else(tls_client_config, Arc::clone);
        let tls = TlsStream::connect(tcp, proxy_sn, tls_cfg)
            .await
            .map_err(|e| format!("WebSocket proxy TLS handshake failed: {e}"))?;
        MaybeTlsStream::Tls(Box::new(tls))
    } else {
        MaybeTlsStream::Plain(tcp)
    };

    if let Some(proxy_cfg) = proxy.as_ref() {
        let proxy_auth = caller_proxy_auth
            .as_deref()
            .or(proxy_cfg.basic_auth.as_deref());
        establish_http_proxy_tunnel(&mut proxy_io, &target_addr, proxy_auth)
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
        let tls = TlsStream::connect(proxy_io, server_name, tls_cfg)
            .await
            .map_err(|e| format!("WebSocket TLS handshake failed: {e}"))?;
        MaybeTlsStream::Tls(Box::new(tls))
    } else {
        MaybeTlsStream::Plain(proxy_io)
    };

    let ws = perform_client_handshake(request, Box::new(transport))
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
                let shown = validate_ws_url(&url)
                    .map_or_else(|_| String::new(), |(parsed, ..)| redact_ws_url(&parsed));
                return Err(WsConnectError::Timeout {
                    message: format!("Connecting WebSocket to '{shown}' timed out"),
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
    #[allow(clippy::unused_async_trait_impl)]
    async fn _accept_upgraded<'s>(
        cx: &mut AsyncCx<'s>,
        conn: AsyncRoot<'s, _Upgraded::Instance>,
    ) -> Result<AsyncRoot<'s, WebSocketBindings::Instance>, AsyncPanic<'s>> {
        let io = cx.with_gc(|gc| {
            gc.rust_arc::<UpgradedConn>(&conn)
                .get()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        let Some(io) = io else {
            return Err(AsyncPanic::Unreachable(cx.with_gc(|gc| {
                gc.alloc_async(Unreachable::Owned {
                    message: "baml.ws._accept_upgraded: the connection was already taken"
                        .to_string(),
                })
            })));
        };
        // The server already answered the handshake, so the socket starts open.
        let ws = TungsteniteWs::from_raw_socket(
            AsyncIoBridge::new(Box::new(io) as WsTransport),
            Role::Server,
            Some(ws_config()),
        );
        let socket = crate::ws::WebSocket::new(WebSocketHandle::new_with_ws(ws));
        Ok(cx.with_gc(|gc| {
            let local = WebSocketBindings::instance(gc, socket);
            gc.promote(local)
        }))
    }

    async fn _connect(
        url: String,
        headers: Vec<(String, String)>,
        timeout_nanos: BigInt,
    ) -> Result<crate::ws::WebSocket, ConnectError> {
        let limit = optional_timeout_from_le_bytes(&timeout_nanos.0);

        match baml_native_rt::sysop::policy(baml_native_rt::sysop::WEBSOCKET) {
            baml_native_rt::sysop::Policy::Native => match connect_ws_async(url, headers, limit)
                .await
            {
                Ok(ws) => Ok(ws),
                Err(WsConnectError::Io(message)) => Err(ConnectError::Io(Io::Owned { message })),
                Err(WsConnectError::Timeout { message, duration }) => {
                    Err(ConnectError::Timeout(Timeout::Owned {
                        message,
                        duration: Some(duration_to_owned(duration)),
                        timeout_type: "timeout".to_string(),
                    }))
                }
            },
            baml_native_rt::sysop::Policy::HostDelegated => {
                match crate::web::connect(url, headers, limit).await {
                    Ok(ws) => Ok(crate::ws::WebSocket::from_host(ws.inner)),
                    Err(crate::web::WsConnectError::Io(message)) => {
                        Err(ConnectError::Io(Io::Owned { message }))
                    }
                    Err(crate::web::WsConnectError::Timeout { message, duration }) => {
                        Err(ConnectError::Timeout(Timeout::Owned {
                            message,
                            duration: Some(duration_to_owned(duration)),
                            timeout_type: "timeout".to_string(),
                        }))
                    }
                    Err(crate::web::WsConnectError::Unavailable) => Err(ConnectError::Panic(
                        crate::bindings::OwnedPanic::HostUnavailable(
                            crate::bindings::panics::HostUnavailable::Owned {
                                resource: "websocket".to_string(),
                                message: "baml.ws.connect needs a WebSocket implementation, and \
                                          this host has none"
                                    .to_string(),
                            },
                        ),
                    )),
                }
            }
            baml_native_rt::sysop::Policy::Denied => Err(ConnectError::Io(Io::Owned {
                message: "sysop 'websocket' is disabled by host policy".to_string(),
            })),
        }
    }
}

impl crate::bindings::ws::WebSocket::Rust for crate::ws::WebSocket {
    async fn send<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        data: AsyncRoot<'s, Any>,
    ) -> Result<(), AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        match &self.inner {
            ws::WebSocketInner::Os(handle) => {
                let frame = cx.with_gc(|gc| match gc.borrow(&data).kind() {
                    ValueKind::Str(s) => Ok(WsMessage::text(s.to_owned())),
                    ValueKind::Bytes(bytes) => Ok(WsMessage::binary(bytes.to_vec())),
                    _ => {
                        Err("WebSocket send failed: data must be string or uint8array".to_string())
                    }
                });

                let frame = match frame {
                    Ok(frame) => frame,
                    Err(message) => {
                        return Err(AsyncGcThrow::Error(
                            cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                        ));
                    }
                };

                match send_ws_frame(Arc::clone(&handle.shared), frame).await {
                    Ok(()) => Ok(()),
                    Err(message) => Err(AsyncGcThrow::Error(
                        cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                    )),
                }
            }
            ws::WebSocketInner::Host(socket) => {
                let res = cx.with_gc(|gc| match gc.borrow(&data).kind() {
                    ValueKind::Str(s) => socket.send(false, s.as_bytes()),
                    ValueKind::Bytes(bytes) => socket.send(true, &bytes),
                    _ => {
                        Err("WebSocket send failed: data must be string or uint8array".to_string())
                    }
                });
                res.map_err(|message| {
                    AsyncGcThrow::Error(cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })))
                })
            }
        }
    }

    async fn next<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>> {
        match &self.inner {
            ws::WebSocketInner::Os(handle) => match next_ws_frame(Arc::clone(&handle.shared)).await
            {
                Ok(WsNextItem::Text(text)) => Ok(cx.with_gc(|gc| gc.alloc_async(text).into_any())),
                Ok(WsNextItem::Binary(bytes)) => {
                    Ok(cx.with_gc(|gc| gc.alloc_async(bytes).into_any()))
                }
                Ok(WsNextItem::Close(close)) => {
                    Ok(cx.with_gc(|gc| gc.alloc_async(close).into_any()))
                }
                Err(message) => Err(AsyncGcThrow::Error(
                    cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                )),
            },
            ws::WebSocketInner::Host(socket) => match socket.next().await {
                Ok(crate::web::WsEvent::Text(text)) => {
                    Ok(cx.with_gc(|gc| gc.alloc_async(text).into_any()))
                }
                Ok(crate::web::WsEvent::Binary(bytes)) => {
                    Ok(cx.with_gc(|gc| gc.alloc_async(bytes).into_any()))
                }
                Ok(crate::web::WsEvent::Close { code, reason }) => {
                    let close = close_event(code, reason);
                    Ok(cx.with_gc(|gc| gc.alloc_async(close).into_any()))
                }
                Err(message) => Err(AsyncGcThrow::Error(
                    cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
                )),
            },
        }
    }

    async fn close(
        &self,
        code: i64,
        reason: String,
    ) -> Result<(), OwnedThrow<InvalidArgument::Owned>> {
        match &self.inner {
            ws::WebSocketInner::Os(handle) => {
                let close_code =
                    CloseCode::from(check_close_args(code, &reason).map_err(|message| {
                        OwnedThrow::Error(InvalidArgument::Owned { message })
                    })?);

                let _ = send_ws_frame(
                    Arc::clone(&handle.shared),
                    WsMessage::Close(Some(CloseFrame {
                        code: close_code,
                        reason: reason.into(),
                    })),
                )
                .await;

                Ok(())
            }
            ws::WebSocketInner::Host(socket) => socket
                .close(code, &reason)
                .map_err(|message| OwnedThrow::Error(InvalidArgument::Owned { message })),
        }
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

    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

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
            let _stop = StopOnDrop(stop_root_bg);
            let val = fut.await;
            {
                let (lock, cv) = &*done_bg;
                *lock.lock().unwrap() = Some(val);
                cv.notify_all();
            }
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
        let mut pending_start = Some(AsyncIoBridge::new(
            Box::new(MaybeTlsStream::Plain(stream)) as WsTransport
        ));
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

    /// A server-side transport: reads give out `input`, then wait; `gate`
    /// decides what writes and flushes do.
    struct ScriptedIo {
        gate: Arc<Mutex<Gate>>,
    }

    #[allow(clippy::struct_excessive_bools)]
    #[derive(Default)]
    struct Gate {
        /// What is left to read.
        input: Vec<u8>,
        blocked: bool,
        /// Holds back flushes only, as TLS does with ciphertext it has buffered.
        flush_blocked: bool,
        closed: bool,
        written: Vec<u8>,
        waker: Option<Waker>,
        dropped: bool,
    }

    impl Gate {
        fn poll(&mut self, cx: &Context<'_>) -> Poll<io::Result<()>> {
            self.waker = Some(cx.waker().clone());
            if self.closed {
                Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
            } else if self.blocked {
                Poll::Pending
            } else {
                Poll::Ready(Ok(()))
            }
        }
    }

    impl Drop for ScriptedIo {
        fn drop(&mut self) {
            self.gate.lock().unwrap().dropped = true;
        }
    }

    impl HyperRead for ScriptedIo {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            mut buf: hyper::rt::ReadBufCursor<'_>,
        ) -> Poll<io::Result<()>> {
            let mut gate = self.gate.lock().unwrap();
            let n = buf.remaining().min(gate.input.len());
            if n == 0 {
                gate.waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            buf.put_slice(&gate.input[..n]);
            gate.input.drain(..n);
            Poll::Ready(Ok(()))
        }
    }

    impl HyperWrite for ScriptedIo {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let mut gate = self.gate.lock().unwrap();
            std::task::ready!(gate.poll(cx))?;
            gate.written.extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            let mut gate = self.gate.lock().unwrap();
            if gate.flush_blocked {
                gate.waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            gate.poll(cx)
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// A client frame with an all-zero mask, so its payload is as written.
    fn client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let len = u8::try_from(payload.len()).unwrap();
        assert!(len < 126);
        let mut frame = vec![0x80 | opcode, 0x80 | len, 0, 0, 0, 0];
        frame.extend_from_slice(payload);
        frame
    }

    fn scripted_socket(input: Vec<u8>, blocked: bool) -> (WebSocketHandle, Arc<Mutex<Gate>>) {
        let gate = Arc::new(Mutex::new(Gate {
            input,
            blocked,
            ..Gate::default()
        }));
        let io = ScriptedIo {
            gate: Arc::clone(&gate),
        };
        let ws = TungsteniteWs::from_raw_socket(
            AsyncIoBridge::new(Box::new(io) as WsTransport),
            Role::Server,
            None,
        );
        (WebSocketHandle::new_with_ws(ws), gate)
    }

    /// Changes the gate, and wakes whoever waits on it.
    fn set_gate(gate: &Mutex<Gate>, change: impl FnOnce(&mut Gate)) {
        let waker = {
            let mut gate = gate.lock().unwrap();
            change(&mut gate);
            gate.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Waits up to 5 seconds for the driver to let go of its connection.
    async fn connection_dropped(gate: &Mutex<Gate>) -> bool {
        for _ in 0..500 {
            if gate.lock().unwrap().dropped {
                return true;
            }
            bex2_async_io::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// `baml.http.Server` closes a socket by closing its connection. The
    /// driver must notice even while a full receive queue stops its reads.
    #[test]
    fn ws_closed_connection_ends_a_driver_with_a_full_queue() {
        run_on_bex_scheduler(2, async {
            let frames = client_frame(1, b"hi").repeat(MAX_INCOMING_QUEUE + 8);
            let (socket, gate) = scripted_socket(frames, false);
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            let queued = socket.shared.chan.lock().unwrap().incoming.len();
            assert_eq!(queued, MAX_INCOMING_QUEUE);
            assert!(!gate.lock().unwrap().dropped);

            set_gate(&gate, |gate| gate.closed = true);
            assert!(connection_dropped(&gate).await, "the driver kept running");
        });
    }

    #[test]
    fn ws_close_reply_is_sent_once_the_connection_is_writable() {
        run_on_bex_scheduler(2, async {
            let code = 1000u16.to_be_bytes();
            let (socket, gate) = scripted_socket(client_frame(8, &code), true);
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            assert!(!gate.lock().unwrap().dropped, "the reply is still unsent");

            set_gate(&gate, |gate| gate.blocked = false);
            assert!(connection_dropped(&gate).await, "the driver kept running");
            assert_eq!(gate.lock().unwrap().written, [0x88, 2, code[0], code[1]]);
            let close = socket.shared.close.get().expect("the close is recorded");
            assert_eq!(close.code, 1000);
        });
    }

    /// A peer that closes but never reads the reply does not hold up the close.
    #[test]
    fn ws_close_is_reported_when_the_reply_cannot_be_sent() {
        run_on_bex_scheduler(2, async {
            let code = 1000u16.to_be_bytes();
            let (socket, gate) = scripted_socket(client_frame(8, &code), true);
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            assert!(!gate.lock().unwrap().dropped, "the reply got no time");
            assert!(connection_dropped(&gate).await, "the driver kept running");
            let close = socket.shared.close.get().expect("the close is recorded");
            assert_eq!(close.code, 1000);
        });
    }

    /// A send the peer's close overtakes succeeds if it was written, and the
    /// connection stays until the transport has let go of every byte.
    #[test]
    fn ws_close_waits_for_the_transport_and_acknowledges_the_send() {
        run_on_bex_scheduler(2, async {
            let code = 1000u16.to_be_bytes();
            let (socket, gate) = scripted_socket(Vec::new(), false);
            set_gate(&gate, |gate| gate.flush_blocked = true);
            let sent = Arc::new(Mutex::new(None));
            let sent_bg = Arc::clone(&sent);
            let shared = Arc::clone(&socket.shared);
            let _send = spawn_native(async move {
                let result = send_ws_frame(shared, WsMessage::Text("hi".into())).await;
                *sent_bg.lock().unwrap() = Some(result);
            });
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            set_gate(&gate, |gate| gate.input = client_frame(8, &code));
            bex2_async_io::sleep(Duration::from_millis(100)).await;
            {
                let gate = gate.lock().unwrap();
                let frames = [0x81, 2, b'h', b'i', 0x88, 2, code[0], code[1]];
                assert_eq!(gate.written, frames);
                assert!(!gate.dropped, "the reply is still buffered");
            }

            set_gate(&gate, |gate| gate.flush_blocked = false);
            assert!(connection_dropped(&gate).await, "the driver kept running");
            bex2_async_io::sleep(Duration::from_millis(50)).await;
            assert_eq!(*sent.lock().unwrap(), Some(Ok(())));
        });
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
            let client = connect_ws_async_with_options(
                url,
                Vec::new(),
                Some(Duration::from_secs(5)),
                WsTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().build(),
                    tls_config: None,
                },
            )
            .await
            .unwrap_or_else(|_| panic!("WS connect failed"));

            // Invalid close code and overlong reason fail validation.
            assert!(client.close(1006, String::new()).await.is_err());
            assert!(client.close(1000, "x".repeat(124)).await.is_err());

            let client_shared = match &client.inner {
                ws::WebSocketInner::Os(h) => Arc::clone(&h.shared),
                ws::WebSocketInner::Host(_) => panic!("expected OS WebSocket"),
            };

            send_ws_frame(Arc::clone(&client_shared), WsMessage::text("hello ws"))
                .await
                .unwrap();
            match next_ws_frame(Arc::clone(&client_shared)).await.unwrap() {
                WsNextItem::Text(t) => assert_eq!(t, "hello ws"),
                _ => panic!("expected text frame"),
            }

            send_ws_frame(
                Arc::clone(&client_shared),
                WsMessage::binary(vec![1_u8, 2, 3]),
            )
            .await
            .unwrap();
            match next_ws_frame(Arc::clone(&client_shared)).await.unwrap() {
                WsNextItem::Binary(b) => assert_eq!(b, vec![1_u8, 2, 3]),
                _ => panic!("expected binary frame"),
            }

            client.close(1000, "bye".to_string()).await.unwrap();
            match next_ws_frame(Arc::clone(&client_shared)).await.unwrap() {
                WsNextItem::Close(ev) => {
                    assert_eq!(ev.code, 1000);
                    assert_eq!(ev.reason, "bye");
                }
                _ => panic!("expected close event"),
            }
            // Repeated next after close returns the same CloseEvent.
            match next_ws_frame(Arc::clone(&client_shared)).await.unwrap() {
                WsNextItem::Close(ev) => assert_eq!(ev.code, 1000),
                _ => panic!("expected repeated close event"),
            }

            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
        });
    }

    async fn read_http_headers(stream: &AsyncTcpStream) -> String {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            assert!(stream.read(&mut byte).await.unwrap() > 0, "unexpected EOF");
            buf.push(byte[0]);
        }
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn ws_connect_proxy_and_userinfo_auth() {
        let (connects, upgrades) = run_on_bex_scheduler(2, async {
            let proxy_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_addr = proxy_listener.local_addr().unwrap();

            let captured = Arc::new(Mutex::new((Vec::<String>::new(), Vec::<String>::new())));
            let captured_bg = Arc::clone(&captured);
            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);

            let proxy = spawn_native(async move {
                let _done = StopOnDrop(done_bg);
                for _ in 0..2 {
                    let (s, _) = proxy_listener.accept().await.unwrap();
                    let conn = read_http_headers(&s).await;
                    s.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                    // Read raw WS HTTP upgrade headers, then close (we only inspect headers).
                    let upgrade = read_http_headers(&s).await;
                    let mut g = captured_bg.lock().unwrap();
                    g.0.push(conn);
                    g.1.push(upgrade);
                }
            });

            let proxy_url = format!("http://puser:ppass@{proxy_addr}");
            // 1. Caller Proxy-Authorization wins on CONNECT and is stripped from upgrade;
            //    URL userinfo synthesizes Authorization on upgrade.
            let _ = connect_ws_async_with_options(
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
            .await;

            // 2. Proxy URL Basic auth used on CONNECT; explicit Authorization overrides URL userinfo.
            let _ = connect_ws_async_with_options(
                "ws://wsuser:wspass@origin.ws:8080/override".to_string(),
                vec![("Authorization".to_string(), "Bearer override".to_string())],
                Some(Duration::from_secs(5)),
                WsTransportOptions {
                    proxy_matcher: ProxyMatcher::builder().http(&proxy_url).build(),
                    tls_config: None,
                },
            )
            .await;

            let wait_start = std::time::Instant::now();
            while !done.load(Ordering::Acquire) && wait_start.elapsed() < Duration::from_secs(2) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
            proxy.cancel();
            captured.lock().unwrap().clone()
        });

        assert!(connects[0].starts_with("CONNECT origin.ws:8080 HTTP/1.1\r\n"));
        assert!(
            connects[0]
                .to_ascii_lowercase()
                .contains("proxy-authorization: basic c2vjcmv0onbyb3h5")
        );
        assert!(
            upgrades[0]
                .to_ascii_lowercase()
                .contains("authorization: basic d3n1c2vyondzcgfzcw==")
        );
        assert!(
            !upgrades[0]
                .to_ascii_lowercase()
                .contains("proxy-authorization:")
        );

        assert!(
            connects[1]
                .to_ascii_lowercase()
                .contains("proxy-authorization: basic chvzzxi6chbhc3m=")
        );
        assert!(
            upgrades[1]
                .to_ascii_lowercase()
                .contains("authorization: bearer override")
        );
    }
}
