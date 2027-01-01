//! Process-owned, transport-neutral LSP ingress runtime and the owner loop.
//!
//! One [`IngressScheduler`] behind one shared mutex serves both ingress
//! admission and owner-thread lifecycle queries: each connection submits the
//! same [`lsp_server::Message`] representation and shares session identity,
//! lifecycle state, cancellation (including Salsa snapshot tokens), and
//! outbound-response accounting. Dispatch runs on one dedicated thread — the
//! **owner** (`baml-lsp-owner`), which owns [`GlobalState`] outright: it is
//! moved into the thread and never shared, so every mutation and handler entry
//! happens there, in FIFO order, with no lock around the database.
//! `$/cancelRequest` is processed on the *submitting transport thread* so it
//! can claim a response and cancel the running read's Salsa token while the
//! owner is busy.
//!
//! The owner blocks in one `select!` over three sources and nothing else:
//! the ingress wake channel (drain the scheduler), the owner's event queue
//! ([`OwnerEvent`]s from pool jobs and hosts), and an armed-only timer for
//! debounce tails and saturated-sink retries. There is no idle polling.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;

#[cfg(test)]
use crate::lsp_ingress::IngressLimits;
use crate::{
    discovery::{NativeFs, ProjectFs},
    error::{LspError, ServerError},
    executor::Executors,
    lsp_ingress::{
        AdmissionResult, CancelEffect, ControlAdmission, DispatchItem, IngressScheduler,
        LifecycleState, ProtocolError, ResponseClaim, ResponseOutcome, ResponseSizeError,
        ResponseToken, SchedulerEvent, SessionId, SessionTermination, TerminationReason,
    },
    macros::MacroExpander,
    state::{ClientSender, GlobalState, OwnerEvent, OwnerHandle, Responder},
};

/// How soon the owner retries a response parked behind a saturated sink.
/// Only armed while something is parked, so an idle server never ticks.
const PENDING_RESPONSE_RETRY: Duration = Duration::from_millis(5);

/// Result of a non-blocking transport enqueue attempt.
///
/// Saturation is deliberately distinct from closure: a full bounded queue is
/// a transient backpressure signal and must not tombstone the session sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SinkDelivery {
    Sent,
    Saturated,
    Oversized,
    Closed,
}

pub(crate) type Sink = Arc<dyn Fn(lsp_server::Message) -> SinkDelivery + Send + Sync>;
pub(crate) type Close = Arc<dyn Fn() + Send + Sync>;
/// Runs on the owner thread after a notification was applied, with the
/// state in hand — the hook for host-side follow-ups such as CLI workspace
/// roots after `initialized`.
pub(crate) type NotificationHook =
    Arc<dyn Fn(&mut GlobalState, SessionId, &lsp_server::Notification) + Send + Sync>;

pub(crate) type ServerRequestResponder = Box<dyn FnOnce(lsp_server::Response) + Send>;

/// Connection-owned LSP output. The sink lives behind a tombstone so an
/// asynchronous tail retaining an old session handle cannot write after
/// transport close.
pub(crate) struct RevocableSessionSender {
    sink: Mutex<Option<Sink>>,
}

impl RevocableSessionSender {
    fn new(sink: Sink) -> Self {
        Self {
            sink: Mutex::new(Some(sink)),
        }
    }

    fn revoke(&self) {
        self.sink.lock().take();
    }

    #[cfg(test)]
    fn is_closed(&self) -> bool {
        self.sink.lock().is_none()
    }

    fn send(&self, message: lsp_server::Message) -> Result<(), LspError> {
        let mut sink = self.sink.lock();
        let Some(active) = sink.as_ref() else {
            return Err(LspError::ClientClosed);
        };
        match active(message) {
            SinkDelivery::Sent => Ok(()),
            SinkDelivery::Saturated => Err(LspError::OutboundSaturated),
            SinkDelivery::Oversized => Err(LspError::OutboundOversized),
            SinkDelivery::Closed => {
                sink.take();
                Err(LspError::ClientClosed)
            }
        }
    }
}

impl ClientSender for RevocableSessionSender {
    fn send_notification(&self, method: &str, params: serde_json::Value) -> Result<(), LspError> {
        self.send(lsp_server::Message::Notification(
            lsp_server::Notification::new(method.to_owned(), params),
        ))
    }
}

#[derive(Clone)]
struct Endpoint {
    outbound: Arc<RevocableSessionSender>,
    sink: Sink,
    close: Close,
    after_notification: Option<NotificationHook>,
}

struct PendingResponse {
    token: ResponseToken,
    message: lsp_server::Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitResult {
    Accepted,
    Dropped,
    Backpressure,
    Exited { normal: bool },
    Closed,
}

pub(crate) struct OpenedSession {
    pub(crate) session_id: SessionId,
}

/// Configuration for starting an in-process [`LspServer`].
pub struct ServerConfig {
    pub fs: Arc<dyn ProjectFs>,
    pub stdlib_dir: Option<PathBuf>,
    pub workspace_roots: Vec<PathBuf>,
    pub macros: Option<MacroExpander>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            fs: Arc::new(NativeFs),
            stdlib_dir: None,
            workspace_roots: Vec::new(),
            macros: None,
        }
    }
}

impl ServerConfig {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_fs(mut self, fs: Arc<dyn ProjectFs>) -> Self {
        self.fs = fs;
        self
    }

    #[must_use]
    pub fn with_stdlib_dir(mut self, stdlib_dir: Option<PathBuf>) -> Self {
        self.stdlib_dir = stdlib_dir;
        self
    }

    #[must_use]
    pub fn with_workspace_roots(mut self, workspace_roots: Vec<PathBuf>) -> Self {
        self.workspace_roots = workspace_roots;
        self
    }

    #[must_use]
    pub fn with_macros(mut self, macros: MacroExpander) -> Self {
        self.macros = Some(macros);
        self
    }
}

/// A running in-process BAML language server.
///
/// External callers (embedders and integration tests) interact solely through
/// [`LspServer::open_channel`] by exchanging [`lsp_server::Message`] values.
/// Dropping the last handle (and all open [`LspChannel`]s) shuts down the
/// owner thread cleanly.
pub struct LspServer {
    runtime: Arc<LspRuntime>,
}

impl LspServer {
    pub fn start(config: ServerConfig) -> Result<Self, ServerError> {
        let mut state =
            GlobalState::with_fs(Executors::native_default(), config.stdlib_dir, config.fs);
        if let Some(macros) = config.macros {
            state.set_macro_expander(macros);
        }
        let runtime = LspRuntime::new(state)?;
        if !config.workspace_roots.is_empty() {
            let roots = config.workspace_roots;
            runtime
                .owner()
                .post(OwnerEvent::Call(Box::new(move |state| {
                    for root in &roots {
                        state.add_host_folder(root);
                    }
                })));
        }
        Ok(Self { runtime })
    }

    /// Open a new LSP client session backed by an in-memory message channel.
    #[must_use]
    pub fn open_channel(&self) -> LspChannel {
        let (tx, rx) = crossbeam_channel::unbounded();
        let sink: Sink = Arc::new(move |message| match tx.send(message) {
            Ok(()) => SinkDelivery::Sent,
            Err(_) => SinkDelivery::Closed,
        });
        let session_id = self
            .runtime
            .open_session(sink, Arc::new(|| {}), None)
            .session_id;
        LspChannel {
            runtime: Arc::clone(&self.runtime),
            session_id,
            rx,
            closed: false,
        }
    }
}

/// One client session connected to an [`LspServer`] over an in-memory channel.
pub struct LspChannel {
    runtime: Arc<LspRuntime>,
    session_id: SessionId,
    rx: Receiver<lsp_server::Message>,
    closed: bool,
}

impl LspChannel {
    /// Submit one JSON-RPC message without blocking on transient backpressure.
    pub fn submit(&self, message: lsp_server::Message) -> SubmitResult {
        self.runtime.submit(self.session_id, message)
    }

    /// Submit one JSON-RPC message, retrying briefly if the ingress queue
    /// reports transient backpressure.
    pub fn send(&self, message: &lsp_server::Message) -> SubmitResult {
        loop {
            match self.runtime.submit(self.session_id, message.clone()) {
                SubmitResult::Backpressure => std::thread::sleep(Duration::from_millis(2)),
                other => return other,
            }
        }
    }

    #[must_use]
    pub fn receiver(&self) -> &Receiver<lsp_server::Message> {
        &self.rx
    }

    pub fn recv(&self) -> Result<lsp_server::Message, crossbeam_channel::RecvError> {
        self.rx.recv()
    }

    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<lsp_server::Message, crossbeam_channel::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<lsp_server::Message, crossbeam_channel::TryRecvError> {
        self.rx.try_recv()
    }

    pub fn close(mut self) {
        self.close_inner();
    }

    fn close_inner(&mut self) {
        if !self.closed {
            self.closed = true;
            self.runtime.close_session(self.session_id);
        }
    }
}

impl Drop for LspChannel {
    fn drop(&mut self) {
        self.close_inner();
    }
}

/// One scheduler and one owner thread for every LSP transport in the
/// process. Endpoints are bounded sinks owned by the transport adapters.
///
/// Every field is transport bookkeeping behind short `parking_lot` locks; the
/// database state is *not* here — it lives on the owner thread and is only
/// reachable through [`OwnerEvent::Call`] (posted via `owner`) or as the
/// `&mut GlobalState` the owner passes into [`LspRuntime::drain`].
pub(crate) struct LspRuntime {
    scheduler: Arc<Mutex<IngressScheduler>>,
    endpoints: Mutex<HashMap<SessionId, Endpoint>>,
    pending_responses: Mutex<VecDeque<PendingResponse>>,
    /// Correlation seam for server-initiated requests (workspace/
    /// configuration and friends). This server currently never issues such
    /// requests, so no dispatch path populates the map today; it exists so
    /// client→server responses have a real route instead of being admitted
    /// and then silently lost. Uncorrelated responses are logged and dropped.
    server_requests: Mutex<HashMap<(SessionId, lsp_server::RequestId), ServerRequestResponder>>,
    delivery_gate: Mutex<()>,
    wake_tx: Sender<()>,
    owner: OwnerHandle,
    weak_self: Weak<LspRuntime>,
}

impl LspRuntime {
    pub(crate) fn new(state: GlobalState) -> Result<Arc<Self>, ServerError> {
        let (runtime, wake_rx) = Self::without_worker(&state);
        let weak = Arc::downgrade(&runtime);
        std::thread::Builder::new()
            .name("baml-lsp-owner".to_string())
            .spawn(move || owner_loop(&weak, state, &wake_rx))?;
        Ok(runtime)
    }

    /// The runtime without an owner thread: shares `state`'s single
    /// [`IngressScheduler`] so the caller drives [`LspRuntime::drain`] itself
    /// (tests, embedding).
    pub(crate) fn without_worker(state: &GlobalState) -> (Arc<Self>, Receiver<()>) {
        let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
        let runtime = Arc::new_cyclic(|weak_self| Self {
            scheduler: state.scheduler(),
            endpoints: Mutex::new(HashMap::new()),
            pending_responses: Mutex::new(VecDeque::new()),
            server_requests: Mutex::new(HashMap::new()),
            delivery_gate: Mutex::new(()),
            wake_tx,
            owner: state.handle(),
            weak_self: weak_self.clone(),
        });
        (runtime, wake_rx)
    }

    #[cfg(test)]
    pub(crate) fn with_limits(
        limits: IngressLimits,
        executors: Executors,
        stdlib_dir: Option<PathBuf>,
        fs: Arc<dyn ProjectFs>,
    ) -> Result<(Arc<Self>, GlobalState, Receiver<()>), ServerError> {
        let scheduler = Arc::new(Mutex::new(
            IngressScheduler::new(limits).map_err(|e| ServerError::InvalidLimits(e.to_string()))?,
        ));
        let state = GlobalState::with_fs_and_scheduler(executors, stdlib_dir, fs, scheduler);
        let (runtime, wake_rx) = Self::without_worker(&state);
        Ok((runtime, state, wake_rx))
    }

    pub(crate) fn owner(&self) -> &OwnerHandle {
        &self.owner
    }

    pub(crate) fn open_session(
        &self,
        sink: Sink,
        close: Close,
        after_notification: Option<NotificationHook>,
    ) -> OpenedSession {
        let _delivery = self.delivery_gate.lock();
        let opened = self.scheduler.lock().open_session();
        let outbound = Arc::new(RevocableSessionSender::new(sink.clone()));
        self.endpoints.lock().insert(
            opened.session_id,
            Endpoint {
                outbound,
                sink,
                close,
                after_notification,
            },
        );
        OpenedSession {
            session_id: opened.session_id,
        }
    }

    pub(crate) fn submit(
        &self,
        session_id: SessionId,
        message: lsp_server::Message,
    ) -> SubmitResult {
        let serialized_bytes = serde_json::to_vec(&message).map_or(1, |bytes| bytes.len());
        if let lsp_server::Message::Notification(notification) = &message
            && notification.method == "$/cancelRequest"
        {
            let Some(request_id) = notification
                .params
                .get("id")
                .cloned()
                .and_then(|value| serde_json::from_value::<lsp_server::RequestId>(value).ok())
            else {
                return SubmitResult::Dropped;
            };
            let result =
                self.scheduler
                    .lock()
                    .admit_cancel(session_id, request_id, serialized_bytes);
            return match result {
                ControlAdmission::Admitted => {
                    // Cancellation is a single unified control path on the
                    // submitting transport thread: draining controls claims
                    // response ownership AND cancels the attached Salsa
                    // snapshot token immediately, without synthesizing a
                    // second `$/cancelRequest` notification for the owner.
                    self.drain_controls();
                    SubmitResult::Accepted
                }
                ControlAdmission::Duplicate => SubmitResult::Dropped,
                ControlAdmission::Backpressure => SubmitResult::Backpressure,
                ControlAdmission::Oversized => {
                    tracing::warn!(
                        session = session_id.get(),
                        "dropping $/cancelRequest larger than the control byte budget"
                    );
                    SubmitResult::Dropped
                }
                ControlAdmission::UnknownSession => SubmitResult::Closed,
            };
        }

        let admission = self
            .scheduler
            .lock()
            .admit_message(session_id, message, serialized_bytes);
        match admission {
            AdmissionResult::Admitted { .. } => {
                self.wake();
                SubmitResult::Accepted
            }
            AdmissionResult::Rejected {
                response_token,
                error,
            } => {
                self.send_owned_error(&response_token, error);
                SubmitResult::Accepted
            }
            AdmissionResult::Dropped(reason) => {
                tracing::warn!(
                    session = session_id.get(),
                    ?reason,
                    "dropping LSP message (lifecycle state or permanent oversize)"
                );
                SubmitResult::Dropped
            }
            AdmissionResult::Backpressure(_) => SubmitResult::Backpressure,
            AdmissionResult::UseControlPath => SubmitResult::Dropped,
            AdmissionResult::Exited(termination) => {
                let normal = termination.reason == TerminationReason::NormalExit;
                let _delivery = self.delivery_gate.lock();
                self.finish_termination(&termination);
                SubmitResult::Exited { normal }
            }
            AdmissionResult::UnknownSession => SubmitResult::Closed,
            AdmissionResult::DuplicateRequestId(token) => {
                tracing::warn!(
                    session = token.session_id().get(),
                    request_id = %token.request_id(),
                    "duplicate outstanding LSP request id"
                );
                SubmitResult::Dropped
            }
        }
    }

    /// Registers interest in the client's response to a server-initiated
    /// request. Call this *before* writing the request to the session sink;
    /// the responder runs on the owner thread when the response arrives.
    /// (Correlation seam for a server that starts issuing
    /// `workspace/configuration`-style requests — currently unused.)
    #[cfg(test)]
    pub(crate) fn register_server_request(
        &self,
        session_id: SessionId,
        request_id: lsp_server::RequestId,
        responder: ServerRequestResponder,
    ) {
        self.server_requests
            .lock()
            .insert((session_id, request_id), responder);
    }

    pub(crate) fn close_session(&self, session_id: SessionId) {
        let _delivery = self.delivery_gate.lock();
        self.close_session_under_delivery_gate(session_id);
    }

    fn close_session_under_delivery_gate(&self, session_id: SessionId) {
        if let Some(termination) = self.scheduler.lock().close_session(session_id) {
            self.finish_termination(&termination);
        }
    }

    /// Transport-side teardown of a terminated session, then owner-side
    /// teardown as one posted continuation: `GlobalState::close_session`
    /// directly promotes any surviving session's overlay for shared files
    /// and closes unshared documents.
    fn finish_termination(&self, termination: &SessionTermination) {
        let session_id = termination.session_id;
        self.pending_responses
            .lock()
            .retain(|pending| pending.token.session_id() != session_id);
        self.server_requests
            .lock()
            .retain(|(id, _), _| *id != session_id);
        let endpoint = self.endpoints.lock().remove(&session_id);
        let Some(endpoint) = endpoint else {
            return;
        };
        endpoint.outbound.revoke();
        (endpoint.close)();

        self.owner.post(OwnerEvent::Call(Box::new(move |state| {
            let closed = state.close_session(session_id);
            if !closed.is_empty() {
                tracing::debug!(
                    session = session_id.get(),
                    documents = closed.len(),
                    "closed a terminated session's documents"
                );
            }
        })));
    }

    fn wake(&self) {
        // Bounded(1): a token already in the slot means the owner will drain
        // after this admission anyway, so a full slot is not a lost wakeup.
        let _ = self.wake_tx.try_send(());
    }

    fn drain_controls(&self) {
        loop {
            let effect = self.scheduler.lock().next_control();
            match effect {
                Some(CancelEffect::Respond {
                    response_token,
                    error,
                    ..
                }) => self.send_owned_error(&response_token, error),
                Some(CancelEffect::Noop) => {}
                None => return,
            }
        }
    }

    fn endpoint(&self, session_id: SessionId) -> Option<Endpoint> {
        self.endpoints.lock().get(&session_id).cloned()
    }

    pub(crate) fn drain(self: &Arc<Self>, state: &mut GlobalState) {
        self.drain_pending_responses();
        loop {
            let event = self.scheduler.lock().next_event();
            let Some(event) = event else {
                return;
            };
            match event {
                SchedulerEvent::Control(CancelEffect::Respond {
                    response_token,
                    error,
                    ..
                }) => self.send_owned_error(&response_token, error),
                SchedulerEvent::Control(CancelEffect::Noop) => {}
                SchedulerEvent::Dispatch(item) => self.dispatch(state, item),
            }
        }
    }

    fn dispatch(self: &Arc<Self>, state: &mut GlobalState, item: DispatchItem) {
        let Some(endpoint) = self.endpoint(item.session_id) else {
            return;
        };
        let session = ensure_state_session(state, item.session_id, &endpoint);
        match item.message {
            lsp_server::Message::Request(request) => {
                let Some(token) = item.response_token else {
                    return;
                };
                let responder = GuardedResponder {
                    runtime: self.weak_self.clone(),
                    token: Some(token),
                };
                let respond: Responder = Box::new(move |result| responder.respond(result));
                let method = request.method.clone();
                guarded(&method, || {
                    state.dispatch_request(session, request, item.cancellation, respond);
                });
            }
            lsp_server::Message::Notification(notification) => {
                let tracking = notification.clone();
                let Some(applied) = guarded(&tracking.method, || {
                    state.dispatch_notification(session, notification)
                }) else {
                    return;
                };
                match applied {
                    Ok(()) => {}
                    Err(LspError::NotificationNotSupported(method)) => {
                        tracing::warn!(session = session.get(), %method, "ignoring unsupported notification");
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(session = session.get(), method = %tracking.method, %error, "notification was not applied");
                        return;
                    }
                }
                if self.scheduler.lock().has_session(session) {
                    if let Some(hook) = &endpoint.after_notification {
                        hook(state, session, &tracking);
                    }
                } else {
                    // Transport close won while this notification was applying.
                    // Tear down the owner session immediately (idempotent with
                    // the posted termination continuation) so any surviving
                    // overlay takes over right away.
                    state.close_session(session);
                }
            }
            lsp_server::Message::Response(response) => {
                let responder = self
                    .server_requests
                    .lock()
                    .remove(&(session, response.id.clone()));
                match responder {
                    Some(respond) => respond(response),
                    None => tracing::warn!(
                        session = session.get(),
                        id = %response.id,
                        "dropping client response with no matching server-initiated request"
                    ),
                }
            }
        }
    }

    fn send_handler_result(
        &self,
        token: &ResponseToken,
        result: Result<serde_json::Value, LspError>,
    ) {
        let outcome = if result.is_ok() {
            ResponseOutcome::Success
        } else {
            ResponseOutcome::Error
        };
        let claim = self.scheduler.lock().claim_response(token, outcome);
        if claim != ResponseClaim::Claimed {
            return;
        }
        if let Ok(value) = &result {
            let mut scheduler = self.scheduler.lock();
            if scheduler.lifecycle(token.session_id()) == Some(LifecycleState::InitializeResponding)
            {
                let _ = scheduler.set_negotiated_capabilities(token.session_id(), value.clone());
            }
        }
        let response = match result {
            Ok(value) => lsp_server::Response {
                id: token.request_id().clone(),
                result: Some(value),
                error: None,
            },
            Err(error) => lsp_server::Response {
                id: token.request_id().clone(),
                result: None,
                error: Some(error.to_response_error()),
            },
        };
        self.order_response(token, response);
    }

    fn send_owned_error(&self, token: &ResponseToken, error: ProtocolError) {
        let response = lsp_server::Response {
            id: token.request_id().clone(),
            result: None,
            error: Some(lsp_server::ResponseError {
                code: error.kind.json_rpc_code(),
                message: error.message,
                data: None,
            }),
        };
        self.order_response(token, response);
    }

    fn order_response(&self, token: &ResponseToken, response: lsp_server::Response) {
        let _delivery = self.delivery_gate.lock();
        let mut message = lsp_server::Message::Response(response);
        let bytes = serde_json::to_vec(&message).map_or(usize::MAX, |value| value.len());
        match self.scheduler.lock().validate_response_size(token, bytes) {
            Ok(()) => {}
            Err(ResponseSizeError::UnknownOrSuperseded) => return,
            Err(ResponseSizeError::ExceedsReservation) => {
                // An oversized payload fails only its own request: the
                // replacement error is a few hundred bytes and always fits
                // the reservation, so the session survives instead of being
                // deterministically closed.
                tracing::warn!(
                    session = token.session_id().get(),
                    request_id = %token.request_id(),
                    bytes,
                    "replacing an LSP response that exceeds its reservation"
                );
                message = lsp_server::Message::Response(lsp_server::Response {
                    id: token.request_id().clone(),
                    result: None,
                    error: Some(lsp_server::ResponseError {
                        code: lsp_server::ErrorCode::RequestFailed as i32,
                        message: "response exceeds the transport's per-response reservation"
                            .to_string(),
                        data: None,
                    }),
                });
            }
        }
        let mut pending = self.pending_responses.lock();
        if pending
            .iter()
            .any(|response| response.token.session_id() == token.session_id())
        {
            pending.push_back(PendingResponse {
                token: token.clone(),
                message,
            });
            return;
        }
        drop(pending);
        let Some(endpoint) = self.endpoint(token.session_id()) else {
            return;
        };
        match (endpoint.sink)(message.clone()) {
            SinkDelivery::Sent => {
                let _ = self.scheduler.lock().response_ordered(token);
            }
            SinkDelivery::Saturated => {
                self.pending_responses.lock().push_back(PendingResponse {
                    token: token.clone(),
                    message,
                });
                // A parked response may have been produced off the owner
                // thread (admission rejection, cancellation); the owner arms
                // the retry timer once it wakes.
                self.wake();
            }
            SinkDelivery::Oversized | SinkDelivery::Closed => {
                self.close_session_under_delivery_gate(token.session_id());
            }
        }
    }

    fn has_pending_responses(&self) -> bool {
        !self.pending_responses.lock().is_empty()
    }

    fn pending_response_retry_at(&self) -> Option<Instant> {
        self.has_pending_responses()
            .then(|| Instant::now() + PENDING_RESPONSE_RETRY)
    }

    /// Retry each session's oldest response once without allowing one slow
    /// transport to head-of-line block unrelated sessions. A response keeps
    /// its scheduler reservation until it is actually accepted by the sink.
    fn drain_pending_responses(&self) {
        let _delivery = self.delivery_gate.lock();
        let pending = std::mem::take(&mut *self.pending_responses.lock());
        if pending.is_empty() {
            return;
        }

        let mut blocked_sessions = HashSet::new();
        let mut retry = VecDeque::new();
        for pending in pending {
            let session_id = pending.token.session_id();
            if blocked_sessions.contains(&session_id) {
                retry.push_back(pending);
                continue;
            }
            let Some(endpoint) = self.endpoint(session_id) else {
                continue;
            };
            match (endpoint.sink)(pending.message.clone()) {
                SinkDelivery::Sent => {
                    let _ = self.scheduler.lock().response_ordered(&pending.token);
                }
                SinkDelivery::Saturated => {
                    blocked_sessions.insert(session_id);
                    retry.push_back(pending);
                }
                SinkDelivery::Oversized | SinkDelivery::Closed => {
                    self.close_session_under_delivery_gate(session_id);
                }
            }
        }
        self.pending_responses.lock().extend(retry);
    }
}

/// Owns a request's response until the handler answers.
///
/// The protocol layer promises to call its responder exactly once, but a
/// panicking handler unwinds past that promise, and a discarded owner
/// continuation drops it unrun. Either way the responder is dropped without
/// being called — and a request that never answers leaks its outbound
/// response reservation ([`IngressLimits::response_reservation_bytes`])
/// until the session ends; enough leaks exhaust the outbound budget and
/// backpressure every later request. The drop path converts that leak into
/// an `InternalError` response, which releases the reservation through the
/// normal claim/order path. `send_handler_result` claims through the
/// scheduler, so a response that already went out (or was claimed by
/// cancellation) makes the drop a no-op — double-responding is impossible.
struct GuardedResponder {
    runtime: Weak<LspRuntime>,
    token: Option<ResponseToken>,
}

impl GuardedResponder {
    fn respond(mut self, result: Result<serde_json::Value, LspError>) {
        if let (Some(runtime), Some(token)) = (self.runtime.upgrade(), self.token.take()) {
            runtime.send_handler_result(&token, result);
        }
    }
}

impl Drop for GuardedResponder {
    fn drop(&mut self) {
        let Some(token) = self.token.take() else {
            return;
        };
        let Some(runtime) = self.runtime.upgrade() else {
            return;
        };
        runtime.send_handler_result(
            &token,
            Err(LspError::Internal(
                "the request was dropped without a response (its handler likely panicked)"
                    .to_owned(),
            )),
        );
    }
}

/// The owner-side session entry for a transport session, opened on first use.
///
/// Opening lazily on the owner thread, immediately before the first dispatch
/// for the session, means the owner session exists exactly when the first
/// message can reach it — with no ordering assumption between the wake
/// channel and the owner's event queue.
fn ensure_state_session(
    state: &mut GlobalState,
    session_id: SessionId,
    endpoint: &Endpoint,
) -> SessionId {
    if state.session(session_id).is_err() {
        let sender: Arc<dyn ClientSender> = endpoint.outbound.clone();
        state.open_session(session_id, sender);
    }
    session_id
}

fn owner_loop(runtime: &Weak<LspRuntime>, mut state: GlobalState, wake_rx: &Receiver<()>) {
    enum Wake {
        Ingress,
        Event(OwnerEvent),
        Tick,
        Stop,
    }
    let events = state.events().clone();
    loop {
        // The strong reference is dropped before blocking: an owner parked
        // on `select!` must not keep the runtime alive.
        let deadline = {
            let Some(runtime) = runtime.upgrade() else {
                return;
            };
            [state.next_deadline(), runtime.pending_response_retry_at()]
                .into_iter()
                .flatten()
                .min()
        };
        let timer = deadline.map_or_else(crossbeam_channel::never, crossbeam_channel::at);
        let wake = crossbeam_channel::select! {
            recv(wake_rx) -> wake => wake.map_or(Wake::Stop, |()| Wake::Ingress),
            recv(events) -> event => event.map_or(Wake::Stop, Wake::Event),
            recv(timer) -> _ => Wake::Tick,
        };
        match wake {
            Wake::Ingress => {
                let Some(runtime) = runtime.upgrade() else {
                    return;
                };
                runtime.drain(&mut state);
            }
            Wake::Event(event) => {
                guarded("owner event", || state.handle_event(event));
            }
            Wake::Tick => {
                let now = Instant::now();
                guarded("owner tick", || state.on_tick(now));
                if let Some(runtime) = runtime.upgrade() {
                    runtime.drain_pending_responses();
                }
            }
            Wake::Stop => return,
        }
    }
}

/// Run one owner-thread step under `catch_unwind`: a panic in a handler or
/// event is logged and the loop continues. Every database `set_*` is atomic,
/// so the state is never structurally corrupt after an unwind; a request
/// whose [`GuardedResponder`] is dropped by the unwind answers
/// `InternalError` from the drop, so its response reservation is released.
/// (The process panic hook has already logged the payload, location, and
/// backtrace; the message here ties them to the LSP method.)
fn guarded<R>(what: &str, step: impl FnOnce() -> R) -> Option<R> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)) {
        Ok(result) => Some(result),
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_owned());
            tracing::error!(%what, %message, "owner-thread step panicked; continuing");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use lsp_server::{Message, Notification, Request, RequestId};

    use super::*;
    use crate::{
        discovery::NoFs,
        executor::{Executor, Executors, Inline, Job},
        lsp_ingress::ProtocolErrorKind,
    };

    fn capturing_sink(messages: Arc<Mutex<Vec<Message>>>) -> Sink {
        Arc::new(move |message| {
            messages.lock().push(message);
            SinkDelivery::Sent
        })
    }

    fn scripted_sink(
        deliveries: impl IntoIterator<Item = SinkDelivery>,
        messages: Arc<Mutex<Vec<Message>>>,
    ) -> Sink {
        let deliveries = Arc::new(Mutex::new(deliveries.into_iter().collect::<VecDeque<_>>()));
        Arc::new(move |message| {
            messages.lock().push(message);
            deliveries.lock().pop_front().unwrap_or(SinkDelivery::Sent)
        })
    }

    fn runtime_without_worker() -> (Arc<LspRuntime>, GlobalState) {
        runtime_without_worker_with_limits(IngressLimits::runtime_default())
    }

    fn runtime_without_worker_with_limits(limits: IngressLimits) -> (Arc<LspRuntime>, GlobalState) {
        let (runtime, state, _wake_rx) =
            LspRuntime::with_limits(limits, Executors::inline(), None, Arc::new(NoFs)).unwrap();
        (runtime, state)
    }

    fn pump_owner_events(state: &mut GlobalState) {
        let events = state.events().clone();
        while let Ok(event) = events.try_recv() {
            state.handle_event(event);
        }
    }

    fn request(id: i32, method: &str, params: serde_json::Value) -> Message {
        Message::Request(Request {
            id: RequestId::from(id),
            method: method.to_string(),
            params,
        })
    }

    fn notification(method: &str, params: serde_json::Value) -> Message {
        Message::Notification(Notification::new(method.to_string(), params))
    }

    fn initialize(runtime: &Arc<LspRuntime>, state: &mut GlobalState, session_id: SessionId) {
        assert_eq!(
            runtime.submit(
                session_id,
                request(
                    1,
                    "initialize",
                    serde_json::json!({ "processId": null, "capabilities": {} }),
                ),
            ),
            SubmitResult::Accepted
        );
        runtime.drain(state);
        assert_eq!(
            runtime.submit(
                session_id,
                notification("initialized", serde_json::json!({}))
            ),
            SubmitResult::Accepted
        );
        runtime.drain(state);
    }

    fn cancel(id: i32) -> Message {
        notification("$/cancelRequest", serde_json::json!({ "id": id }))
    }

    fn responses_for(messages: &Arc<Mutex<Vec<Message>>>, id: i32) -> Vec<lsp_server::Response> {
        messages
            .lock()
            .iter()
            .filter_map(|message| match message {
                Message::Response(response) if response.id == RequestId::from(id) => {
                    Some(response.clone())
                }
                Message::Response(_) | Message::Request(_) | Message::Notification(_) => None,
            })
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn multi_session_overlay_handoff_resolves_symlink_uri_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        let alias = temp.path().join("alias");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let real_file = real.join("main.baml");
        std::fs::write(&real_file, "class Disk { d: int }\n").unwrap();

        let real_uri = lsp_types::Url::from_file_path(&real_file).unwrap();
        let alias_uri = lsp_types::Url::from_file_path(alias.join("main.baml")).unwrap();
        assert_ne!(real_uri, alias_uri);

        let state = GlobalState::with_fs(Executors::inline(), None, Arc::new(NativeFs));
        let (runtime, _wake_rx) = LspRuntime::without_worker(&state);
        let mut state = state;

        let m1 = Arc::new(Mutex::new(Vec::new()));
        let m2 = Arc::new(Mutex::new(Vec::new()));
        let s1 = runtime
            .open_session(capturing_sink(m1), Arc::new(|| {}), None)
            .session_id;
        let s2 = runtime
            .open_session(capturing_sink(m2), Arc::new(|| {}), None)
            .session_id;
        initialize(&runtime, &mut state, s1);
        initialize(&runtime, &mut state, s2);

        let canonical = crate::paths::canonical_physical_path(&real_file);
        runtime.submit(
            s1,
            notification(
                "textDocument/didOpen",
                serde_json::json!({
                    "textDocument": {
                        "uri": real_uri,
                        "languageId": "baml",
                        "version": 1,
                        "text": "class FromS1 { a: int }\n",
                    }
                }),
            ),
        );
        runtime.drain(&mut state);
        pump_owner_events(&mut state);
        assert_eq!(
            state.file_text(&canonical).as_deref(),
            Some("class FromS1 { a: int }\n")
        );

        runtime.submit(
            s2,
            notification(
                "textDocument/didOpen",
                serde_json::json!({
                    "textDocument": {
                        "uri": alias_uri,
                        "languageId": "baml",
                        "version": 5,
                        "text": "class FromS2 { b: int }\n",
                    }
                }),
            ),
        );
        runtime.drain(&mut state);
        pump_owner_events(&mut state);
        assert_eq!(
            state.file_text(&canonical).as_deref(),
            Some("class FromS2 { b: int }\n")
        );

        // Terminating s2 hands the document directly back to s1's surviving
        // overlay without closing the file or replaying a synthetic didOpen.
        runtime.close_session(s2);
        pump_owner_events(&mut state);
        assert_eq!(
            state.file_text(&canonical).as_deref(),
            Some("class FromS1 { a: int }\n")
        );
        let active = state.open_document(&canonical).expect("s1 still owns it");
        assert_eq!(active.session, s1);
        assert_eq!(active.version, Some(1));

        // Closing s1 drops the last overlay and reconciles with disk.
        runtime.submit(
            s1,
            notification(
                "textDocument/didClose",
                serde_json::json!({ "textDocument": { "uri": real_uri } }),
            ),
        );
        runtime.drain(&mut state);
        pump_owner_events(&mut state);
        assert!(state.open_document(&canonical).is_none());
    }

    #[test]
    fn transient_sink_saturation_does_not_revoke_session_sender() {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let sender = RevocableSessionSender::new(scripted_sink(
            [SinkDelivery::Saturated, SinkDelivery::Sent],
            messages.clone(),
        ));

        let saturated = sender.send_notification("test/first", serde_json::Value::Null);
        assert!(matches!(saturated, Err(LspError::OutboundSaturated)));
        assert!(!sender.is_closed());
        assert!(
            sender
                .send_notification("test/second", serde_json::Value::Null)
                .is_ok(),
            "the live sink must remain installed after transient backpressure"
        );
        assert_eq!(messages.lock().len(), 2);
    }

    #[test]
    fn closed_sink_revokes_session_sender() {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let sender = RevocableSessionSender::new(scripted_sink(
            [SinkDelivery::Closed, SinkDelivery::Sent],
            messages.clone(),
        ));

        assert!(matches!(
            sender.send_notification("test/closed", serde_json::Value::Null),
            Err(LspError::ClientClosed)
        ));
        assert!(sender.is_closed());
        assert!(matches!(
            sender.send_notification("test/late", serde_json::Value::Null),
            Err(LspError::ClientClosed)
        ));
        assert_eq!(
            messages.lock().len(),
            1,
            "a closed sink is tombstoned after the first failed delivery"
        );
    }

    #[test]
    fn saturated_response_remains_reserved_until_retry_is_ordered() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(
            scripted_sink(
                [SinkDelivery::Saturated, SinkDelivery::Sent],
                messages.clone(),
            ),
            Arc::new(|| {}),
            None,
        );

        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(
                    1,
                    "initialize",
                    serde_json::json!({ "processId": null, "capabilities": {} }),
                ),
            ),
            SubmitResult::Accepted
        );
        runtime.drain(&mut state);

        assert_eq!(runtime.pending_responses.lock().len(), 1);
        assert!(
            runtime.pending_response_retry_at().is_some(),
            "a parked response arms the owner's retry timer"
        );
        assert_eq!(
            runtime.scheduler.lock().lifecycle(opened.session_id),
            Some(LifecycleState::InitializeResponding),
            "lifecycle must not advance before the response reaches the sink"
        );
        assert!(runtime.endpoint(opened.session_id).is_some());

        runtime.drain_pending_responses();

        assert!(runtime.pending_responses.lock().is_empty());
        assert!(
            runtime.pending_response_retry_at().is_none(),
            "nothing parked, no timer"
        );
        assert_eq!(
            runtime.scheduler.lock().lifecycle(opened.session_id),
            Some(LifecycleState::InitializeResponded)
        );
        assert_eq!(messages.lock().len(), 2);
    }

    #[test]
    fn oversized_response_payload_fails_only_its_own_request() {
        let limits = IngressLimits {
            response_reservation_bytes: 256,
            ..IngressLimits::default()
        };
        let (runtime, mut state) = runtime_without_worker_with_limits(limits);
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages.clone()), Arc::new(|| {}), None);

        // `initialize` response is ~1 KiB of capabilities, exceeding the 256-byte
        // per-response reservation. Only that request fails; the session stays alive.
        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(
                    1,
                    "initialize",
                    serde_json::json!({ "processId": null, "capabilities": {} }),
                ),
            ),
            SubmitResult::Accepted
        );
        runtime.drain(&mut state);

        let responses = responses_for(&messages, 1);
        assert_eq!(responses.len(), 1);
        let error = responses[0]
            .error
            .as_ref()
            .expect("must be an error response");
        assert_eq!(error.code, ProtocolErrorKind::RequestFailed.json_rpc_code());
        assert!(runtime.endpoint(opened.session_id).is_some());
    }

    #[test]
    fn client_response_routes_through_the_server_request_seam() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        let observed = Arc::new(Mutex::new(None));
        let observed_in_responder = observed.clone();
        runtime.register_server_request(
            opened.session_id,
            RequestId::from(41),
            Box::new(move |response| {
                *observed_in_responder.lock() = Some(response);
            }),
        );

        assert_eq!(
            runtime.submit(
                opened.session_id,
                Message::Response(lsp_server::Response {
                    id: RequestId::from(99),
                    result: Some(serde_json::Value::Null),
                    error: None,
                }),
            ),
            SubmitResult::Accepted
        );
        assert_eq!(
            runtime.submit(
                opened.session_id,
                Message::Response(lsp_server::Response {
                    id: RequestId::from(41),
                    result: Some(serde_json::json!({ "answer": 42 })),
                    error: None,
                }),
            ),
            SubmitResult::Accepted
        );
        runtime.drain(&mut state);

        let observed = observed.lock();
        let response = observed.as_ref().expect("responder must run");
        assert_eq!(response.id, RequestId::from(41));
        assert_eq!(response.result, Some(serde_json::json!({ "answer": 42 })));
        assert!(runtime.server_requests.lock().is_empty());
    }

    #[test]
    fn execute_command_cancel_before_dispatch_owns_response() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages.clone()), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(2, "workspace/executeCommand", serde_json::Value::Null),
            ),
            SubmitResult::Accepted
        );
        // Cancel before the owner drains the queued command.
        assert_eq!(
            runtime.submit(opened.session_id, cancel(2)),
            SubmitResult::Accepted
        );
        runtime.drain(&mut state);

        let responses = responses_for(&messages, 2);
        assert_eq!(responses.len(), 1, "cancel must answer exactly once");
        assert_eq!(
            responses[0].error.as_ref().map(|e| e.code),
            Some(ProtocolErrorKind::RequestCanceled.json_rpc_code()),
            "queued command canceled before dispatch must report RequestCanceled"
        );
    }

    #[test]
    fn execute_command_cancel_after_dispatch_leaves_normal_response_owner() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages.clone()), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(2, "workspace/executeCommand", serde_json::Value::Null),
            ),
            SubmitResult::Accepted
        );
        // Dispatch the command through the scheduler, simulating an in-flight
        // side-effecting handler that has not answered yet.
        let Some(SchedulerEvent::Dispatch(dispatch)) = runtime.scheduler.lock().next_event() else {
            panic!("executeCommand must transition to running");
        };
        let token = dispatch.response_token.expect("request has response token");
        assert!(!dispatch.cancellation.unwrap().is_cancelled());

        assert_eq!(
            runtime.submit(opened.session_id, cancel(2)),
            SubmitResult::Accepted
        );
        assert!(
            responses_for(&messages, 2).is_empty(),
            "cancel after dispatch must not emit RequestCanceled for a running side effect"
        );

        runtime.send_handler_result(&token, Ok(serde_json::json!("committed")));
        let responses = responses_for(&messages, 2);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].result, Some(serde_json::json!("committed")));
        assert!(responses[0].error.is_none());
    }

    #[test]
    fn cancel_request_unwinds_running_read_directly_without_owner_forwarding() {
        #[derive(Default)]
        struct Manual(Mutex<Vec<Job>>);
        impl Executor for Manual {
            fn spawn_job(&self, job: Job) {
                self.0.lock().push(job);
            }
        }
        let manual = Arc::new(Manual::default());
        let executors = Executors {
            requests: Arc::clone(&manual) as Arc<dyn Executor>,
            diagnostics: Arc::new(Inline),
            macros: Arc::new(Inline),
            io: Arc::new(Inline),
        };
        let (runtime, mut state, _wake_rx) = LspRuntime::with_limits(
            IngressLimits::runtime_default(),
            executors,
            None,
            Arc::new(NoFs),
        )
        .unwrap();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages.clone()), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        let uri = lsp_types::Url::parse("file:///ws/main.baml").unwrap();
        runtime.submit(
            opened.session_id,
            notification(
                "textDocument/didOpen",
                serde_json::json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": "baml",
                        "version": 1,
                        "text": "class A { x: int }\n",
                    }
                }),
            ),
        );
        runtime.drain(&mut state);
        pump_owner_events(&mut state);

        // Submit and dispatch hover so it parks on the manual request pool.
        runtime.submit(
            opened.session_id,
            request(
                9,
                "textDocument/hover",
                serde_json::json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": 0, "character": 7 },
                }),
            ),
        );
        runtime.drain(&mut state);
        assert_eq!(manual.0.lock().len(), 1);

        // Cancel from the transport thread: immediately sends RequestCanceled
        // AND cancels the Salsa token without posting any owner event.
        assert_eq!(
            runtime.submit(opened.session_id, cancel(9)),
            SubmitResult::Accepted
        );
        let responses = responses_for(&messages, 9);
        assert_eq!(responses.len(), 1);
        assert_eq!(
            responses[0].error.as_ref().map(|e| e.code),
            Some(ProtocolErrorKind::RequestCanceled.json_rpc_code())
        );

        // Running the parked job unwinds cleanly and does not emit a duplicate response.
        let job = manual.0.lock().pop().unwrap();
        job();
        pump_owner_events(&mut state);
        assert_eq!(responses_for(&messages, 9).len(), 1);
    }

    #[test]
    fn protocol_session_opens_on_first_dispatch_and_closes_on_termination() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages), Arc::new(|| {}), None);
        assert!(state.session(opened.session_id).is_err());

        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(
                    1,
                    "initialize",
                    serde_json::json!({ "processId": null, "capabilities": {} }),
                ),
            ),
            SubmitResult::Accepted
        );
        runtime.drain(&mut state);
        assert!(
            state.session(opened.session_id).is_ok(),
            "first dispatch opens the session"
        );

        runtime.close_session(opened.session_id);
        pump_owner_events(&mut state);
        assert!(
            state.session(opened.session_id).is_err(),
            "termination closes the session"
        );
        assert!(runtime.endpoint(opened.session_id).is_none());
    }

    #[test]
    fn dropped_responder_answers_internal_error_and_releases_the_reservation() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages.clone()), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        assert_eq!(
            runtime.submit(
                opened.session_id,
                request(2, "workspace/executeCommand", serde_json::Value::Null),
            ),
            SubmitResult::Accepted
        );
        let Some(SchedulerEvent::Dispatch(dispatch)) = runtime.scheduler.lock().next_event() else {
            panic!("executeCommand must dispatch");
        };
        let token = dispatch.response_token.expect("request has token");
        let responder = GuardedResponder {
            runtime: Arc::downgrade(&runtime),
            token: Some(token.clone()),
        };
        drop(responder);

        let responses = responses_for(&messages, 2);
        assert_eq!(responses.len(), 1, "the drop must answer the request");
        let error = responses[0]
            .error
            .as_ref()
            .expect("must be an error response");
        assert_eq!(error.code, ProtocolErrorKind::InternalError.json_rpc_code());
        assert_eq!(runtime.scheduler.lock().outstanding_state(&token), None);
    }

    #[test]
    fn leaked_responders_do_not_exhaust_the_outbound_budget() {
        let (runtime, mut state) = runtime_without_worker();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let opened = runtime.open_session(capturing_sink(messages), Arc::new(|| {}), None);
        initialize(&runtime, &mut state, opened.session_id);

        let limits = IngressLimits::runtime_default();
        let budget_exhausting =
            2 + limits.outbound_response_bytes / limits.response_reservation_bytes;
        for index in 0..budget_exhausting {
            let id = i32::try_from(index).unwrap() + 2;
            assert_eq!(
                runtime.submit(
                    opened.session_id,
                    request(id, "workspace/executeCommand", serde_json::Value::Null),
                ),
                SubmitResult::Accepted
            );
            let Some(SchedulerEvent::Dispatch(dispatch)) = runtime.scheduler.lock().next_event()
            else {
                panic!("executeCommand must dispatch");
            };
            drop(GuardedResponder {
                runtime: Arc::downgrade(&runtime),
                token: dispatch.response_token,
            });
        }
    }

    #[test]
    fn owner_thread_exits_when_the_runtime_is_dropped() {
        let state = GlobalState::new(Executors::inline(), None);
        let (runtime, wake_rx) = LspRuntime::without_worker(&state);
        let weak = Arc::downgrade(&runtime);
        let owner = std::thread::Builder::new()
            .name("baml-lsp-owner-test".to_string())
            .spawn(move || owner_loop(&weak, state, &wake_rx))
            .unwrap();
        drop(runtime);
        owner.join().expect("owner loop must return cleanly");
    }
}
