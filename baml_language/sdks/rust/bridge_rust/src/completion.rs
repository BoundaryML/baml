use std::{
    collections::HashMap,
    ffi::c_char,
    sync::{Arc, Condvar, Mutex, OnceLock},
    task::{Poll, Waker},
};

use prost::Message;

use crate::capi;

enum State {
    Pending,
    PendingWithWaker(Waker),
    Ready(Vec<u8>),
    Abandoned,
}

struct Slot {
    state: Mutex<State>,
    ready: Condvar,
}

pub(crate) struct Receiver {
    dispatch_id: u32,
    call_id: Option<u64>,
    slot: Arc<Slot>,
}

fn registry() -> &'static Mutex<HashMap<u32, Arc<Slot>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<u32, Arc<Slot>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn register(api: &'static capi::Api) -> Receiver {
    static CALLBACK_REGISTERED: OnceLock<()> = OnceLock::new();
    static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

    CALLBACK_REGISTERED.get_or_init(|| {
        #[expect(unsafe_code)]
        unsafe {
            (api.register_callback)(trampoline);
        }
    });

    let dispatch_id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    let slot = Arc::new(Slot {
        state: Mutex::new(State::Pending),
        ready: Condvar::new(),
    });
    registry()
        .lock()
        .expect("completion registry poisoned")
        .insert(dispatch_id, Arc::clone(&slot));
    Receiver {
        dispatch_id,
        call_id: None,
        slot,
    }
}

impl Receiver {
    pub(crate) fn bind_call_id(&mut self, id: u64) {
        self.call_id = Some(id);
    }
    pub(crate) fn dispatch_id(&self) -> u32 {
        self.dispatch_id
    }

    pub(crate) fn wait_blocking(self) -> Vec<u8> {
        let mut state = self.slot.state.lock().expect("completion slot poisoned");
        loop {
            match std::mem::replace(&mut *state, State::Pending) {
                State::Ready(bytes) => {
                    *state = State::Abandoned;
                    drop(state);
                    return bytes;
                }
                other => {
                    *state = other;
                    state = self
                        .slot
                        .ready
                        .wait(state)
                        .expect("completion slot poisoned");
                }
            }
        }
    }

    pub(crate) async fn wait(self) -> Vec<u8> {
        struct WaitFuture(Receiver);
        impl Future for WaitFuture {
            type Output = Vec<u8>;

            fn poll(
                self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> Poll<Vec<u8>> {
                let mut state = self.0.slot.state.lock().expect("completion slot poisoned");
                match std::mem::replace(&mut *state, State::Pending) {
                    State::Ready(bytes) => {
                        *state = State::Abandoned;
                        Poll::Ready(bytes)
                    }
                    State::Pending | State::PendingWithWaker(_) => {
                        *state = State::PendingWithWaker(cx.waker().clone());
                        Poll::Pending
                    }
                    State::Abandoned => unreachable!("completion polled after abandonment"),
                }
            }
        }
        WaitFuture(self).await
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        registry()
            .lock()
            .expect("completion registry poisoned")
            .remove(&self.dispatch_id);
        let mut state = self.slot.state.lock().expect("completion slot poisoned");
        let pending = matches!(*state, State::Pending | State::PendingWithWaker(_));
        let previous = std::mem::replace(&mut *state, State::Abandoned);
        drop(state);
        if let State::Ready(bytes) = previous {
            release_result(&bytes);
        }
        if pending {
            if let (Some(id), Ok(api)) = (self.call_id, capi::api()) {
                #[expect(unsafe_code)]
                unsafe {
                    (api.cancel_function_call)(id);
                }
            }
        }
    }
}

extern "C" fn trampoline(call_id: u32, content: *const c_char, length: usize) {
    let caught = std::panic::catch_unwind(|| {
        let bytes = if content.is_null() {
            Vec::new()
        } else {
            #[expect(unsafe_code)]
            unsafe { std::slice::from_raw_parts(content.cast::<u8>(), length) }.to_vec()
        };
        let slot = registry()
            .lock()
            .expect("completion registry poisoned")
            .remove(&call_id);
        if let Some(slot) = slot {
            let mut state = slot.state.lock().expect("completion slot poisoned");
            match &*state {
                State::Pending | State::PendingWithWaker(_) => {
                    let previous = std::mem::replace(&mut *state, State::Ready(bytes));
                    drop(state);
                    if let State::PendingWithWaker(waker) = previous {
                        waker.wake();
                    } else {
                        slot.ready.notify_all();
                    }
                }
                State::Abandoned | State::Ready(_) => {
                    drop(state);
                    release_result(&bytes);
                }
            }
        } else {
            release_result(&bytes);
        }
    });
    if caught.is_err() {
        log::error!("baml_bridge internal error: completion callback panicked");
    }
}

fn release_result(bytes: &[u8]) {
    use crate::wire::baml_outbound_result::Result;
    let Ok(result) = crate::wire::BamlOutboundResult::decode(bytes) else {
        return;
    };
    let value = match result.result {
        Some(Result::Ok(value)) => Some(value),
        Some(Result::Error(error)) => error.value,
        Some(Result::Panic(panic)) => panic.value,
        None => None,
    };
    if let Some(value) = value {
        let _pins = crate::outbound::Pins::of([&value]);
        crate::outbound::release(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register() -> Receiver {
        crate::test_support::locate_dev_engine();
        super::register(capi::api().expect("engine library loads"))
    }

    fn fulfill(id: u32, payload: &[u8]) {
        trampoline(id, payload.as_ptr().cast(), payload.len());
    }

    #[test]
    fn blocking_receive_gets_the_payload() {
        let receiver = register();
        let id = receiver.dispatch_id();
        let handle = std::thread::spawn(move || receiver.wait_blocking());
        std::thread::yield_now();
        fulfill(id, b"hello");
        assert_eq!(handle.join().unwrap(), b"hello");
    }

    #[test]
    fn fulfill_before_wait_is_immediate() {
        let receiver = register();
        fulfill(receiver.dispatch_id(), b"early");
        assert_eq!(receiver.wait_blocking(), b"early");
    }

    #[test]
    fn dropped_receiver_reclaims_its_entry_and_discards_the_result() {
        let receiver = register();
        let id = receiver.dispatch_id();
        drop(receiver);
        assert!(!registry().lock().unwrap().contains_key(&id));
        fulfill(id, b"late");
    }

    #[test]
    fn async_receive_gets_the_payload() {
        let receiver = register();
        let id = receiver.dispatch_id();
        let handle = std::thread::spawn(move || minimal_block_on(receiver.wait()));
        std::thread::yield_now();
        fulfill(id, b"async");
        assert_eq!(handle.join().unwrap(), b"async");
    }

    fn minimal_block_on<F: Future>(future: F) -> F::Output {
        use std::{
            sync::mpsc,
            task::{Context, Wake},
        };

        struct ThreadWaker(mpsc::Sender<()>);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                let _ = self.0.send(());
            }
        }

        let (tx, rx) = mpsc::channel();
        let waker = std::task::Waker::from(Arc::new(ThreadWaker(tx)));
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(value) => return value,
                Poll::Pending => {
                    rx.recv().expect("waker channel closed");
                }
            }
        }
    }
}
