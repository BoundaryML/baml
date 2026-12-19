#![allow(unsafe_code)]

use std::{
    cell::RefCell,
    collections::HashMap,
    pin::Pin,
    sync::{
        Arc, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures::stream::Stream;
use js_sys::Promise;

use crate::send_wrapper::SendWrapper;

struct ResponseEntry {
    body_promise: Option<SendWrapper<Promise>>,
}

enum RegistryEntry {
    Response(ResponseEntry),
}

pub(crate) struct WasmRegistry {
    next_key: AtomicUsize,
    entries: RwLock<HashMap<usize, RegistryEntry>>,
}

impl WasmRegistry {
    pub(crate) fn new() -> Self {
        Self {
            next_key: AtomicUsize::new(1),
            entries: RwLock::new(HashMap::new()),
        }
    }

    pub(crate) fn store_body_promise(&self, body_promise: Promise) -> usize {
        let key = self.next_key.fetch_add(1, Ordering::SeqCst);
        let entry = ResponseEntry {
            body_promise: Some(SendWrapper::new(body_promise)),
        };
        self.entries
            .write()
            .unwrap()
            .insert(key, RegistryEntry::Response(entry));
        key
    }

    pub(crate) fn take_body_promise(&self, key: usize) -> Option<Promise> {
        let mut entries = self.entries.write().unwrap();
        match entries.get_mut(&key) {
            Some(RegistryEntry::Response(r)) => r
                .body_promise
                .take()
                .map(super::send_wrapper::SendWrapper::into_inner),
            _ => None,
        }
    }

    pub(crate) fn remove(&self, key: usize) {
        self.entries.write().unwrap().remove(&key);
    }
}

pub(crate) struct WasmResponseBody {
    pub(crate) registry: Arc<WasmRegistry>,
    pub(crate) key: usize,
}

impl Drop for WasmResponseBody {
    fn drop(&mut self) {
        self.registry.remove(self.key);
    }
}

pub(crate) type ByteStream = Pin<Box<dyn Stream<Item = Result<bytes::Bytes, reqwest::Error>>>>;

pub(crate) type SseEventReceiver =
    futures::channel::mpsc::UnboundedReceiver<Result<sys_types::sse::SseEvent, String>>;

pub(crate) struct WasmSseStreamHandle {
    receiver: SendWrapper<RefCell<Option<SseEventReceiver>>>,
    retained: Arc<sys_types::RetainedBytes>,
}

unsafe impl Send for WasmSseStreamHandle {}
unsafe impl Sync for WasmSseStreamHandle {}

impl WasmSseStreamHandle {
    pub(crate) fn new(receiver: SseEventReceiver, retained: Arc<sys_types::RetainedBytes>) -> Self {
        Self {
            receiver: SendWrapper::new(RefCell::new(Some(receiver))),
            retained,
        }
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained.get()
    }

    pub(crate) fn received(&self, event: &sys_types::sse::SseEvent) {
        self.retained.sub(event.retained_bytes());
    }

    pub(crate) fn is_done(&self) -> bool {
        self.receiver.borrow().is_none()
    }

    pub(crate) fn mark_done(&self) {
        self.receiver.borrow_mut().take();
        self.retained.set(0);
    }

    pub(crate) fn receiver_ref(&self) -> &RefCell<Option<SseEventReceiver>> {
        self.receiver.inner()
    }
}
