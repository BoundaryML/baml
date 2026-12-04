//! Per-call cancellation state and the deadline timer.
//!
//! Each call has a [`CallControl`]: a host token (fired by `baml_lib_cancel`),
//! a deadline token (fired by the timer), and the first cause that fired. The
//! task's own token is linked to both, so either one cancels the call where it
//! waits. The status at the end comes from the first cause.
//!
//! Deadlines run on one library thread (started on first use): an ordered
//! map of `(deadline, seq) → call` entries and a condition variable. A call
//! that finishes removes its entry, so finished calls hold no memory here. Firing a token is safe
//! from any thread and touches no BAML memory. This keeps bex2 unchanged; its
//! own timers are polled by workers, which are late when every worker computes.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use bex2_scheduler::{CancelTokenInner, Scheduler};

/// No cause fired.
pub const CAUSE_NONE: u8 = 0;
/// The host cancelled the call.
pub const CAUSE_CANCELLED: u8 = 1;
/// The deadline passed.
pub const CAUSE_TIMED_OUT: u8 = 2;
/// The library refused a host function's reply (see `hostfn`).
pub const CAUSE_REFUSED: u8 = 3;

/// Why a call was refused (`CAUSE_REFUSED`).
#[derive(Clone, Default)]
pub struct Refusal {
    pub message: String,
    /// A host reply broke the function type (a contract violation): the call
    /// ends Panicked with `baml.panics.HostContractViolation`, not Refused.
    pub violation: bool,
    /// The host exception's class and language, for a host error the throws
    /// type refused.
    pub class_name: Option<String>,
    pub language: Option<String>,
}

/// Cancellation state of one call.
pub struct CallControl {
    host: Arc<CancelTokenInner>,
    deadline: Option<Arc<CancelTokenInner>>,
    cause: AtomicU8,
    /// Why the call was refused (`CAUSE_REFUSED`).
    refusal: Mutex<Refusal>,
    /// The call's entry in the deadline timer, while armed.
    armed: Mutex<Option<Key>>,
}

impl CallControl {
    /// New control and the token the call's task must use.
    pub fn new(with_deadline: bool) -> (Arc<Self>, Arc<CancelTokenInner>) {
        let host = CancelTokenInner::new();
        let deadline = with_deadline.then(CancelTokenInner::new);
        let task_token = match &deadline {
            Some(d) => CancelTokenInner::any(&[Arc::clone(&host), Arc::clone(d)]),
            None => Arc::clone(&host),
        };
        let ctl = Arc::new(Self {
            host,
            deadline,
            cause: AtomicU8::new(CAUSE_NONE),
            refusal: Mutex::new(Refusal::default()),
            armed: Mutex::new(None),
        });
        (ctl, task_token)
    }

    /// Records `cause` if nothing fired yet, then fires the matching token.
    fn fire(&self, sched: &Scheduler, cause: u8) {
        let _ = self
            .cause
            .compare_exchange(CAUSE_NONE, cause, Ordering::AcqRel, Ordering::Acquire);
        let tok = if cause == CAUSE_TIMED_OUT {
            self.deadline.as_ref()
        } else {
            Some(&self.host)
        };
        if let Some(t) = tok {
            sched.fire_cancel_token(t);
        }
    }

    /// Host cancel (`baml_lib_cancel`).
    pub fn cancel(&self, sched: &Scheduler) {
        self.fire(sched, CAUSE_CANCELLED);
    }

    /// Ends the call as refused with `why` (through the host token, as a
    /// cancel does), unless another cause came first.
    pub fn refuse(&self, sched: &Scheduler, why: Refusal) {
        let mut cur = self
            .refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.cause.load(Ordering::Acquire) == CAUSE_NONE && cur.message.is_empty() {
            *cur = why;
        }
        drop(cur);
        self.fire(sched, CAUSE_REFUSED);
    }

    /// Why the call was refused.
    pub fn refusal(&self) -> Refusal {
        self.refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The first cause that fired.
    pub fn cause(&self) -> u8 {
        self.cause.load(Ordering::Acquire)
    }
}

type Key = (Instant, u64);

#[derive(Default)]
struct State {
    entries: BTreeMap<Key, Weak<CallControl>>,
    seq: u64,
    thread: Option<JoinHandle<()>>,
}

/// The deadline timer of one library.
pub struct DeadlineTimer {
    state: Mutex<State>,
    cv: Condvar,
    stop: AtomicBool,
    sched: Weak<Scheduler>,
}

impl DeadlineTimer {
    pub fn new(sched: &Arc<Scheduler>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
            sched: Arc::downgrade(sched),
        })
    }

    /// Fires `ctl`'s deadline token `after` from now (the timer thread starts
    /// on first use). Fails, arming nothing, when that thread cannot start:
    /// the caller refuses the call rather than run it with no deadline.
    pub fn arm(self: &Arc<Self>, ctl: &Arc<CallControl>, after: Duration) -> Result<(), String> {
        // A deadline past what `Instant` holds never fires: no entry.
        let Some(at) = Instant::now().checked_add(after) else {
            return Ok(());
        };
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        *ctl.armed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key);
        drop(st);
        self.cv.notify_one();
        Ok(())
    }

    /// Calls whose deadline is armed and not yet due.
    pub fn armed(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .len()
    }

    /// Removes `ctl`'s entry (its call finished).
    pub fn disarm(&self, ctl: &CallControl) {
        if ctl.deadline.is_none() {
            return;
        }
        let key = ctl
            .armed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(key) = key {
            self.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entries
                .remove(&key);
        }
    }

    fn run(&self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            let now = Instant::now();
            match st.entries.first_key_value().map(|(k, _)| *k) {
                Some((at, seq)) if at <= now => {
                    let Some(w) = st.entries.remove(&(at, seq)) else {
                        continue;
                    };
                    drop(st);
                    if let (Some(ctl), Some(sched)) = (w.upgrade(), self.sched.upgrade()) {
                        ctl.fire(&sched, CAUSE_TIMED_OUT);
                    }
                    st = self
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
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

    /// Stops and joins the timer thread.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let handle = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.cv.notify_all();
            st.thread.take()
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}
