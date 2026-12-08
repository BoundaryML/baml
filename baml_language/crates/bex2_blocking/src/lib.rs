//! Zero-Tokio lazy non-GC blocking OS thread pool (`bex2_blocking`) for inherently
//! blocking OS syscalls (`std_fs`, DNS `getaddrinfo`, `std_io::input`).
//!
//! - **Lazy**: spawns `0` OS threads until the first task is submitted.
//! - **Bounded**: capped at `max(64, 4 * available_parallelism)` threads named
//!   `bex2-blocking-<id>`.
//! - **Idle reap**: idle threads exit cleanly after 30 seconds of inactivity.
//! - **Zero GC overhead**: threads never register as `Mutator`s with
//!   `SafepointCoordinator`, never hold GC pointers, and never participate in STW GC.
//! - **Multi-staticlib singleton safety**: coordinates through `bex2_runtime`'s
//!   process-wide `baml_rt_blocking_pool_get_or_init` C-ABI slot so multiple
//!   `libstd_*.a` archives in one binary share **exactly one** [`BlockingPool`].

#![allow(unsafe_code, clippy::missing_safety_doc)]

#[cfg(not(feature = "standalone"))]
use std::ffi::c_void;
use std::{
    any::Any,
    collections::VecDeque,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};

/// Default idle timeout before a quiet blocking worker thread exits cleanly (30 seconds).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(not(feature = "standalone"))]
unsafe extern "C" {
    fn baml_rt_blocking_pool_get_or_init(
        init_fn: unsafe extern "C" fn() -> *mut c_void,
    ) -> *mut c_void;
}

type BlockingJob = Box<dyn FnOnce() + Send + 'static>;

struct PoolShared {
    max_threads: usize,
    idle_timeout: Duration,
    next_thread_id: AtomicUsize,
    state: Mutex<PoolState>,
    cv: Condvar,
}

struct PoolState {
    queue: VecDeque<BlockingJob>,
    total_threads: usize,
    idle_threads: usize,
    notified_idle: usize,
    shutdown: bool,
}

/// Cooperative cancellation token passed to closures submitted via
/// [`BlockingPool::spawn_blocking_cancellable`] / [`spawn_blocking_cancellable`].
#[derive(Clone)]
pub struct CancelFlag {
    cancelled: Arc<AtomicBool>,
}

impl CancelFlag {
    /// Creates a standalone [`CancelFlag`] that is never cancelled (useful in tests).
    pub fn never() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Returns `true` once the corresponding [`BlockingTask`] has been cancelled or dropped.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Lazy, bounded, non-GC native OS thread pool for blocking syscalls.
pub struct BlockingPool {
    shared: Arc<PoolShared>,
}

impl BlockingPool {
    /// Returns the process-wide singleton [`BlockingPool`], coordinated through
    /// `bex2_runtime`'s `baml_rt_blocking_pool_get_or_init` C-ABI hook (or a local
    /// `OnceLock` when compiled with `--features standalone`).
    pub fn global() -> &'static Self {
        #[cfg(not(feature = "standalone"))]
        {
            unsafe extern "C" fn init_global() -> *mut c_void {
                let pool = Box::new(BlockingPool::new());
                Box::into_raw(pool).cast::<c_void>()
            }

            // SAFETY: `init_global` returns a leaked `'static` `BlockingPool` pointer.
            let raw = unsafe { baml_rt_blocking_pool_get_or_init(init_global) };
            // SAFETY: Always initialized before returning.
            unsafe { &*raw.cast::<Self>() }
        }
        #[cfg(feature = "standalone")]
        {
            static LOCAL: std::sync::OnceLock<BlockingPool> = std::sync::OnceLock::new();
            LOCAL.get_or_init(BlockingPool::new)
        }
    }

    /// Creates a new lazy [`BlockingPool`] bounded at `max(64, 4 * available_parallelism)`
    /// with a 30-second idle thread reap timeout (`0` OS threads spawned initially).
    pub fn new() -> Self {
        let cores = thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1);
        let max_threads = (cores.saturating_mul(4)).max(64);
        Self::with_config(max_threads, DEFAULT_IDLE_TIMEOUT)
    }

    /// Creates a [`BlockingPool`] with explicit maximum thread count and idle reap timeout.
    pub fn with_config(max_threads: usize, idle_timeout: Duration) -> Self {
        Self {
            shared: Arc::new(PoolShared {
                max_threads: max_threads.max(1),
                idle_timeout,
                next_thread_id: AtomicUsize::new(0),
                state: Mutex::new(PoolState {
                    queue: VecDeque::new(),
                    total_threads: 0,
                    idle_threads: 0,
                    notified_idle: 0,
                    shutdown: false,
                }),
                cv: Condvar::new(),
            }),
        }
    }

    /// Returns the configured upper bound on concurrent OS worker threads.
    #[inline]
    pub fn max_threads(&self) -> usize {
        self.shared.max_threads
    }

    /// Returns the number of currently live OS worker threads (`0` before first submission).
    pub fn live_threads(&self) -> usize {
        self.shared.state.lock().unwrap().total_threads
    }

    /// Submits a blocking closure `f` onto this [`BlockingPool`], returning a
    /// cancellable [`BlockingTask<T>`] future.
    ///
    /// If the returned [`BlockingTask<T>`] is dropped before a pool thread starts
    /// executing `f`, the queued closure is skipped without running.
    #[inline]
    pub fn spawn_blocking<F, T>(&self, f: F) -> BlockingTask<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.spawn_blocking_cancellable(|_| f())
    }

    /// Submits a cooperatively cancellable blocking closure `f(cancel)` onto this
    /// [`BlockingPool`], passing a [`CancelFlag`] wired directly to the returned
    /// [`BlockingTask<T>`]'s cancellation state (`NB-62`).
    pub fn spawn_blocking_cancellable<F, T>(&self, f: F) -> BlockingTask<T>
    where
        F: FnOnce(CancelFlag) -> T + Send + 'static,
        T: Send + 'static,
    {
        let cancelled = Arc::new(AtomicBool::new(false));
        let task_state = Arc::new(TaskState {
            cancelled: Arc::clone(&cancelled),
            inner: Mutex::new(TaskInner {
                result: None,
                waker: None,
            }),
        });
        let worker_state = Arc::clone(&task_state);
        let cancel_flag = CancelFlag { cancelled };

        let job: BlockingJob = Box::new(move || {
            // Check cancellation flag BEFORE running queued work!
            if worker_state.cancelled.load(Ordering::Acquire) {
                return;
            }
            let outcome = catch_unwind(AssertUnwindSafe(|| f(cancel_flag)));
            let waker = {
                let mut guard = worker_state.inner.lock().unwrap();
                if worker_state.cancelled.load(Ordering::Acquire) {
                    // Caller already dropped `BlockingTask`; drop result cleanly.
                    return;
                }
                guard.result = Some(outcome);
                guard.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        });

        self.enqueue_job(job);
        BlockingTask { state: task_state }
    }

    /// Submits a detached fire-and-forget blocking closure onto this [`BlockingPool`].
    pub fn spawn_detached<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.enqueue_job(Box::new(move || {
            let _ = catch_unwind(AssertUnwindSafe(f));
        }));
    }

    fn enqueue_job(&self, job: BlockingJob) {
        let should_spawn = {
            let mut st = self.shared.state.lock().unwrap();
            st.queue.push_back(job);
            if st.idle_threads > 0 {
                // Claim the idle worker immediately (`NB-55`) so concurrent bursts
                // do not over-count a single waking worker and stall spawning!
                st.idle_threads -= 1;
                st.notified_idle += 1;
                self.shared.cv.notify_one();
                false
            } else if st.total_threads < self.shared.max_threads {
                st.total_threads += 1;
                true
            } else {
                false
            }
        };

        if should_spawn {
            let shared = Arc::clone(&self.shared);
            let tid = shared.next_thread_id.fetch_add(1, Ordering::Relaxed);
            let spawned = thread::Builder::new()
                .name(format!("bex2-blocking-{tid}"))
                .spawn(move || worker_thread_loop(&shared));
            if spawned.is_err() {
                // Roll back thread count on OS thread-creation failure (`EAGAIN`); existing
                // threads (if any) will still drain the queue.
                let mut st = self.shared.state.lock().unwrap();
                st.total_threads = st.total_threads.saturating_sub(1);
                self.shared.cv.notify_one();
            }
        }
    }
}

impl Default for BlockingPool {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BlockingPool {
    fn drop(&mut self) {
        let mut st = self.shared.state.lock().unwrap();
        st.shutdown = true;
        self.shared.cv.notify_all();
    }
}

fn worker_thread_loop(shared: &PoolShared) {
    loop {
        let job = {
            let mut st = shared.state.lock().unwrap();
            loop {
                if let Some(j) = st.queue.pop_front() {
                    break Some(j);
                }
                if st.shutdown {
                    st.total_threads = st.total_threads.saturating_sub(1);
                    break None;
                }
                st.idle_threads += 1;
                let (guard, timeout_res) = shared.cv.wait_timeout(st, shared.idle_timeout).unwrap();
                st = guard;
                if st.notified_idle > 0 {
                    st.notified_idle -= 1;
                } else {
                    st.idle_threads = st.idle_threads.saturating_sub(1);
                }

                if let Some(j) = st.queue.pop_front() {
                    break Some(j);
                }
                if timeout_res.timed_out() || st.shutdown {
                    st.total_threads = st.total_threads.saturating_sub(1);
                    break None;
                }
            }
        };

        match job {
            Some(f) => f(),
            None => return,
        }
    }
}

struct TaskState<T> {
    cancelled: Arc<AtomicBool>,
    inner: Mutex<TaskInner<T>>,
}

struct TaskInner<T> {
    result: Option<Result<T, Box<dyn Any + Send + 'static>>>,
    waker: Option<Waker>,
}

/// Future returned by [`BlockingPool::spawn_blocking`] (and [`spawn_blocking`]).
///
/// Dropping a pending `BlockingTask` sets its cancellation flag so queued work is
/// skipped before execution.
pub struct BlockingTask<T> {
    state: Arc<TaskState<T>>,
}

impl<T> BlockingTask<T> {
    /// Marks this task cancelled; if it has not yet started on a pool thread, it will
    /// be skipped without executing.
    #[inline]
    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Release);
    }
}

impl<T> Future for BlockingTask<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.state.inner.lock().unwrap();
        if let Some(outcome) = guard.result.take() {
            drop(guard);
            return match outcome {
                Ok(val) => Poll::Ready(val),
                Err(payload) => resume_unwind(payload),
            };
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for BlockingTask<T> {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Ordering::Release);
        if let Ok(mut guard) = self.state.inner.lock() {
            guard.waker = None;
            guard.result = None;
        }
    }
}

/// Convenience helper submitting `f` onto the process-wide singleton [`BlockingPool::global`].
#[inline]
pub fn spawn_blocking<F, T>(f: F) -> BlockingTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    BlockingPool::global().spawn_blocking(f)
}

/// Convenience helper submitting a cooperatively cancellable closure `f(cancel)` onto
/// the process-wide singleton [`BlockingPool::global`] (`NB-62`).
#[inline]
pub fn spawn_blocking_cancellable<F, T>(f: F) -> BlockingTask<T>
where
    F: FnOnce(CancelFlag) -> T + Send + 'static,
    T: Send + 'static,
{
    BlockingPool::global().spawn_blocking_cancellable(f)
}
