//! Deadlines (`timeout_ms`): one timer thread that cancels a call with
//! cause `TimedOut` (`engine::CallCtl::cancel(engine, CAUSE_TIMED_OUT)`).
//!
//! **Seam.** Track B owns this file. Ported from the old `deadline.rs`
//! (2d7a79548e): an ordered map of `(deadline, seq) → call` entries and a
//! condition variable, on one library thread started on first use. A call
//! that finishes removes its entry ([`DeadlineTimer::disarm`]), so finished
//! calls hold no memory here. Firing a cancel token is safe from any thread
//! and touches no BAML memory. The runtime's own timers are polled by
//! workers, which are late when every worker computes; this thread is not.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::engine::{CAUSE_TIMED_OUT, CallCtl, Engine};

/// An armed deadline: when it is due, and a sequence number that makes it unique.
pub type DeadlineKey = (Instant, u64);

#[derive(Default)]
struct State {
    entries: BTreeMap<DeadlineKey, Weak<CallCtl>>,
    seq: u64,
    thread: Option<JoinHandle<()>>,
}

/// The deadline timer of one library.
pub struct DeadlineTimer {
    state: Mutex<State>,
    cv: Condvar,
    stop: AtomicBool,
    engine: Weak<Engine>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl DeadlineTimer {
    pub fn new(engine: &Arc<Engine>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
            engine: Arc::downgrade(engine),
        })
    }

    /// Cancels `ctl` with cause timed-out `after` from now, unless the call
    /// finished first (the timer thread starts on first use). Fails, arming
    /// nothing, when that thread cannot start: the caller refuses the call
    /// rather than run it with no deadline.
    pub fn arm(self: &Arc<Self>, ctl: &Arc<CallCtl>, after: Duration) -> Result<(), String> {
        // A deadline past what `Instant` holds never fires: no entry.
        let Some(at) = Instant::now().checked_add(after) else {
            return Ok(());
        };
        let mut st = lock(&self.state);
        if self.stop.load(Ordering::Acquire) {
            return Err("the library is shutting down".to_string());
        }
        if st.thread.is_none() {
            let me = Arc::clone(self);
            st.thread = Some(
                std::thread::Builder::new()
                    .name("baml-lib-deadlines".into())
                    .spawn(move || me.run())
                    .map_err(|e| format!("cannot start the deadline thread: {e}"))?,
            );
        }
        st.seq += 1;
        let key = (at, st.seq);
        st.entries.insert(key, Arc::downgrade(ctl));
        *lock(&ctl.armed) = Some(key);
        drop(st);
        self.cv.notify_one();
        Ok(())
    }

    /// Removes `ctl`'s entry (its call finished).
    pub fn disarm(&self, ctl: &CallCtl) {
        let key = lock(&ctl.armed).take();
        if let Some(key) = key {
            lock(&self.state).entries.remove(&key);
        }
    }

    /// Calls whose deadline is armed and not yet due (`baml_lib_stats` "deadlines").
    pub fn armed(&self) -> usize {
        lock(&self.state).entries.len()
    }

    fn run(&self) {
        let mut st = lock(&self.state);
        loop {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            let now = Instant::now();
            match st.entries.first_key_value().map(|(k, _)| *k) {
                Some(key) if key.0 <= now => {
                    let Some(w) = st.entries.remove(&key) else {
                        continue;
                    };
                    drop(st);
                    if let (Some(ctl), Some(engine)) = (w.upgrade(), self.engine.upgrade()) {
                        // The entry is gone: the call's own disarm finds nothing.
                        let mut armed = lock(&ctl.armed);
                        if *armed == Some(key) {
                            *armed = None;
                        }
                        drop(armed);
                        ctl.cancel(&engine, CAUSE_TIMED_OUT);
                    }
                    st = lock(&self.state);
                }
                Some((at, _)) => {
                    let wait = at - now;
                    st = self
                        .cv
                        .wait_timeout(st, wait)
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0;
                }
                None => {
                    st = self
                        .cv
                        .wait(st)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }

    /// Stops and joins the timer thread. Deadlines still armed never fire.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let handle = {
            let mut st = lock(&self.state);
            self.cv.notify_all();
            st.entries.clear();
            st.thread.take()
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}
