use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

use bytes::Bytes;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkEventKind {
    Connection {
        status: u16,
        headers: Vec<(String, String)>,
    },
    Body(Bytes),
    SseEvent {
        event: Option<String>,
        data: String,
        id: Option<String>,
    },
    StreamEnd,
    Await,
    Close,
    Drop,
    Complete { error: Option<NetworkError> },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkError {
    pub message: String,
    pub timeout: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkEvent {
    pub span: u64,
    pub at_ticks: u64,
    pub kind: NetworkEventKind,
}

#[derive(Debug, Default)]
pub struct NetworkQueue(Mutex<Queue>);

#[derive(Default)]
struct Queue {
    events: Vec<Queued>,
    active: HashMap<u64, Weak<Lifecycle>>,
    recorder: Option<Arc<dyn Fn(NetworkEvent) + Send + Sync>>,
    sealed: bool,
}

const OPEN: u8 = 0;
const CLOSED: u8 = 1;
const ABANDONED: u8 = 2;
const COMPLETED: u8 = 3;

struct Lifecycle {
    state: AtomicU8,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    owner_lost: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    awaited: AtomicBool,
}

impl std::fmt::Debug for Lifecycle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lifecycle")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Queued {
    event: NetworkEvent,
    open: Option<Arc<Lifecycle>>,
}

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queue")
            .field("events", &self.events)
            .finish_non_exhaustive()
    }
}

impl Queue {
    fn emit(&mut self, queued: Queued) {
        if self.sealed {
            return;
        }
        if let Some(record) = &self.recorder {
            record(queued.event);
        } else {
            self.events.push(queued);
        }
    }
}

impl NetworkQueue {
    pub fn set_recorder(&self, record: Arc<dyn Fn(NetworkEvent) + Send + Sync>) {
        let mut queue = self.queue();
        for queued in std::mem::take(&mut queue.events) {
            record(queued.event);
        }
        queue.recorder = Some(record);
    }

    pub fn seal(&self) {
        let record = {
            let mut queue = self.queue();
            queue.sealed = true;
            queue.recorder.take()
        };
        drop(record);
    }

    pub fn push(&self, event: NetworkEvent) {
        self.queue().emit(Queued { event, open: None });
    }

    pub fn drain(&self) -> Vec<NetworkEvent> {
        let mut queue = self.queue();
        queue.active.retain(|_, weak| {
            weak.upgrade()
                .is_some_and(|life| life.state.load(Ordering::Acquire) == OPEN)
        });
        std::mem::take(&mut queue.events)
            .into_iter()
            .filter(|queued| {
                queued
                    .open
                    .as_ref()
                    .is_none_or(|open| open.state.load(Ordering::Acquire) != CLOSED)
            })
            .map(|queued| queued.event)
            .collect()
    }

    pub fn abandon_open(&self) {
        let mut queue = self.queue();
        let active = std::mem::take(&mut queue.active);
        for (span, weak) in active {
            if let Some(life) = weak.upgrade() {
                Self::abandon(&mut queue, span, &life);
            }
        }
    }

    fn abandon(queue: &mut Queue, span: u64, life: &Arc<Lifecycle>) {
        if life
            .state
            .compare_exchange(OPEN, ABANDONED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            queue.emit(Queued {
                event: NetworkEvent {
                    span,
                    at_ticks: (life.now)(),
                    kind: NetworkEventKind::Drop,
                },
                open: Some(Arc::clone(life)),
            });
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub struct NetworkContext {
    pub span: u64,
    pub now: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub sink: Arc<NetworkQueue>,
    open: Arc<Lifecycle>,
    response_url: Arc<OnceLock<String>>,
}

impl NetworkContext {
    pub fn new(
        span: u64,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
        sink: Arc<NetworkQueue>,
    ) -> Self {
        let open = Arc::new(Lifecycle {
            state: AtomicU8::new(OPEN),
            now: Arc::clone(&now),
            owner_lost: Mutex::new(None),
            awaited: AtomicBool::new(false),
        });
        sink.queue().active.insert(span, Arc::downgrade(&open));
        Self {
            span,
            now,
            sink,
            open,
            response_url: Arc::new(OnceLock::new()),
        }
    }

    pub fn set_response_url(&self, url: String) {
        let _ = self.response_url.set(url);
    }

    pub fn response_url(&self) -> Option<&str> {
        self.response_url.get().map(String::as_str)
    }

    pub fn push(&self, kind: NetworkEventKind) {
        let mut queue = self.sink.queue();
        if !self.is_open() {
            return;
        }
        queue.emit(Queued {
            event: NetworkEvent {
                span: self.span,
                at_ticks: (self.now)(),
                kind,
            },
            open: Some(Arc::clone(&self.open)),
        });
    }

    pub fn on_owner_lost(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        *self
            .open
            .owner_lost
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(notify);
    }

    pub fn abandon(&self) {
        NetworkQueue::abandon(&mut self.sink.queue(), self.span, &self.open);
    }

    pub fn complete(&self, body: Option<Bytes>, error: Option<NetworkError>) {
        let at_ticks = (self.now)();
        if self
            .open
            .state
            .compare_exchange(OPEN, COMPLETED, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let mut queue = self.sink.queue();
        if let Some(body) = body {
            queue.emit(Queued {
                event: NetworkEvent {
                    span: self.span,
                    at_ticks,
                    kind: NetworkEventKind::Body(body),
                },
                open: None,
            });
        }
        queue.emit(Queued {
            event: NetworkEvent {
                span: self.span,
                at_ticks,
                kind: NetworkEventKind::Complete { error },
            },
            open: None,
        });
    }

    pub fn cancel_read(&self) {
        let at_ticks = (self.now)();
        if self
            .open
            .state
            .compare_exchange(OPEN, COMPLETED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.sink.queue().emit(Queued {
                event: NetworkEvent {
                    span: self.span,
                    at_ticks,
                    kind: NetworkEventKind::Cancelled,
                },
                open: None,
            });
        }
    }

    pub fn application_await(&self) {
        let mut queue = self.sink.queue();
        if self.open.state.load(Ordering::Acquire) == COMPLETED
            && !self.open.awaited.swap(true, Ordering::AcqRel)
        {
            queue.emit(Queued {
                event: NetworkEvent {
                    span: self.span,
                    at_ticks: (self.now)(),
                    kind: NetworkEventKind::Await,
                },
                open: None,
            });
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.state.load(Ordering::Acquire) == OPEN
    }

    pub fn close(&self) -> bool {
        self.open
            .state
            .compare_exchange(OPEN, CLOSED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

impl std::fmt::Debug for NetworkContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkContext")
            .field("span", &self.span)
            .finish_non_exhaustive()
    }
}

pub struct NetworkCarrier {
    network: NetworkContext,
}

impl Drop for NetworkCarrier {
    fn drop(&mut self) {
        let notify = self
            .network
            .open
            .owner_lost
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(notify) = notify {
            notify();
        } else {
            self.network.abandon();
        }
    }
}

impl NetworkCarrier {
    pub fn new(network: NetworkContext) -> Self {
        Self { network }
    }

    pub fn network(&self) -> &NetworkContext {
        &self.network
    }

    pub fn take_span(&self) -> Option<u64> {
        self.network.close().then_some(self.network.span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(sink: &Arc<NetworkQueue>) -> NetworkContext {
        let ticks = Arc::new(std::sync::atomic::AtomicU64::new(10));
        NetworkContext::new(
            7,
            Arc::new(move || ticks.fetch_add(1, Ordering::Relaxed)),
            Arc::clone(sink),
        )
    }

    #[test]
    fn events_drain_in_push_order_with_their_own_times() {
        let sink = Arc::new(NetworkQueue::default());
        let network = context(&sink);
        network.push(NetworkEventKind::Connection {
            status: 200,
            headers: vec![("content-type".into(), "text/plain".into())],
        });
        network.push(NetworkEventKind::Body(Bytes::from_static(b"hi")));
        let events = sink.drain();
        assert_eq!(
            events
                .iter()
                .map(|event| (event.span, event.at_ticks))
                .collect::<Vec<_>>(),
            [(7, 10), (7, 11)]
        );
        assert_eq!(
            events[1].kind,
            NetworkEventKind::Body(Bytes::from_static(b"hi"))
        );
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn a_carrier_gives_its_span_once() {
        let sink = Arc::new(NetworkQueue::default());
        let carrier = NetworkCarrier::new(context(&sink));
        assert_eq!(carrier.network().span, 7);
        assert_eq!(carrier.take_span(), Some(7));
        assert_eq!(carrier.take_span(), None);
    }

    #[test]
    fn last_carrier_drop_preserves_connection_and_ignores_io_context_clones() {
        let sink = Arc::new(NetworkQueue::default());
        let network = context(&sink);
        let io = network.clone();
        network.push(NetworkEventKind::Connection {
            status: 504,
            headers: vec![],
        });
        let body = Arc::new(NetworkCarrier::new(network));
        let alias = Arc::clone(&body);
        drop(body);
        assert!(io.is_open());
        drop(alias);
        assert!(!io.is_open());
        io.push(NetworkEventKind::StreamEnd);
        assert!(!io.close());
        sink.abandon_open();
        let events = sink.drain();
        assert_eq!(
            events.iter().map(|event| &event.kind).collect::<Vec<_>>(),
            [
                &NetworkEventKind::Connection {
                    status: 504,
                    headers: vec![]
                },
                &NetworkEventKind::Drop,
            ]
        );
        assert_eq!(events[1].at_ticks, 11);
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn shutdown_abandons_retained_carriers_once() {
        let sink = Arc::new(NetworkQueue::default());
        let body = NetworkCarrier::new(context(&sink));
        sink.abandon_open();
        sink.abandon_open();
        drop(body);
        assert_eq!(
            sink.drain()
                .iter()
                .map(|event| &event.kind)
                .collect::<Vec<_>>(),
            [&NetworkEventKind::Drop]
        );
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn completed_body_drop_never_queues_a_terminal_event() {
        let sink = Arc::new(NetworkQueue::default());
        let body = NetworkCarrier::new(context(&sink));
        assert_eq!(body.take_span(), Some(7));
        drop(body);
        sink.abandon_open();
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn native_completion_records_immediately_and_survives_drop_and_shutdown() {
        let sink = Arc::new(NetworkQueue::default());
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&recorded);
        sink.set_recorder(Arc::new(move |event| output.lock().unwrap().push(event)));
        let network = context(&sink);
        let body = NetworkCarrier::new(network.clone());
        network.push(NetworkEventKind::Connection {
            status: 500,
            headers: vec![],
        });
        network.complete(Some(Bytes::from_static(b"error body")), None);
        network.complete(
            None,
            Some(NetworkError {
                message: "late".into(),
                timeout: true,
            }),
        );
        drop(body);
        sink.abandon_open();
        assert!(!network.close());
        let events = recorded.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[1].at_ticks, events[2].at_ticks);
        assert_eq!(events[2].kind, NetworkEventKind::Complete { error: None });
        drop(events);
        assert!(sink.drain().is_empty());
        sink.seal();
        network.application_await();
        assert_eq!(recorded.lock().unwrap().len(), 3);
    }

    #[test]
    fn an_ended_span_records_nothing_more() {
        let sink = Arc::new(NetworkQueue::default());
        let network = context(&sink);
        let reader = network.clone();
        let other = context(&sink);
        network.push(NetworkEventKind::Connection {
            status: 200,
            headers: Vec::new(),
        });
        reader.push(NetworkEventKind::StreamEnd);
        other.push(NetworkEventKind::StreamEnd);
        let traced = NetworkCarrier::new(network);
        assert_eq!(traced.take_span(), Some(7));
        assert!(!reader.is_open());
        assert!(!reader.close());
        reader.push(NetworkEventKind::Body(Bytes::from_static(b"late")));
        sink.push(NetworkEvent {
            span: 9,
            at_ticks: 1,
            kind: NetworkEventKind::Await,
        });
        assert_eq!(
            sink.drain()
                .into_iter()
                .map(|event| event.kind)
                .collect::<Vec<_>>(),
            [NetworkEventKind::StreamEnd, NetworkEventKind::Await]
        );
    }
}
