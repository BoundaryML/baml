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
//! - **WebAssembly (`wasm32`)**: runs cooperatively on the single-threaded event loop
//!   with zero OS threads (yields once on first poll, checks [`CancelFlag`], then runs
//!   the closure on the next turn).

#![allow(unsafe_code, clippy::missing_safety_doc)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

#[cfg(not(target_family = "wasm"))]
use std::{
    any::Any,
    collections::VecDeque,
    panic::resume_unwind,
    sync::{Condvar, Mutex, atomic::AtomicUsize},
    task::Waker,
    thread,
};
use std::{
    ffi::c_void,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

/// Default idle timeout before a quiet blocking worker thread exits cleanly (30 seconds).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

unsafe extern "C" {
    fn baml_rt_blocking_pool_get_or_init(
        init_fn: unsafe extern "C" fn() -> *mut c_void,
    ) -> *mut c_void;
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

// ============================================================================
// Native Multi-Threaded BlockingPool
// ============================================================================

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::{
        Any, Arc, AssertUnwindSafe, AtomicBool, AtomicUsize, CancelFlag, Condvar, Context,
        DEFAULT_IDLE_TIMEOUT, Duration, Future, Mutex, Ordering, Pin, Poll, VecDeque, Waker,
        baml_rt_blocking_pool_get_or_init, c_void, catch_unwind, resume_unwind, thread,
    };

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

    /// Lazy, bounded, non-GC native OS thread pool for blocking syscalls.
    pub struct BlockingPool {
        shared: Arc<PoolShared>,
    }

    impl BlockingPool {
        /// Returns the process-wide singleton [`BlockingPool`], coordinated through
        /// `bex2_runtime`'s `baml_rt_blocking_pool_get_or_init` C-ABI hook.
        pub fn global() -> &'static Self {
            unsafe extern "C" fn init_global() -> *mut c_void {
                let pool = Box::new(BlockingPool::new());
                Box::into_raw(pool).cast::<c_void>()
            }

            // SAFETY: `init_global` returns a leaked `'static` `BlockingPool` pointer.
            let raw = unsafe { baml_rt_blocking_pool_get_or_init(init_global) };
            // SAFETY: Always initialized before returning.
            unsafe { &*raw.cast::<Self>() }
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
                    let (guard, timeout_res) =
                        shared.cv.wait_timeout(st, shared.idle_timeout).unwrap();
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

    /// Future returned by [`BlockingPool::spawn_blocking`] (and `spawn_blocking`).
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
}

// ============================================================================
// WebAssembly Cooperative BlockingPool (Zero OS Threads)
// ============================================================================

#[cfg(target_family = "wasm")]
mod imp {
    use std::{
        any::Any,
        collections::VecDeque,
        panic::resume_unwind,
        ptr,
        sync::{Mutex, atomic::AtomicPtr},
        task::Waker,
    };

    use super::{
        Arc, AssertUnwindSafe, AtomicBool, CancelFlag, Context, Duration, Future, Ordering, Pin,
        Poll, baml_rt_blocking_pool_get_or_init, c_void, catch_unwind,
    };

    unsafe extern "C" {
        fn baml_rt_register_external_pump(pump: Option<unsafe extern "C" fn() -> u8>);
    }

    type QueuedJob = Box<dyn FnOnce() + Send + 'static>;

    static GLOBAL_POOL: AtomicPtr<BlockingPool> = AtomicPtr::new(ptr::null_mut());

    /// Maximum queued blocking closures executed per cooperative driver pump pass.
    const MAX_JOBS_PER_PUMP: usize = 4;

    unsafe extern "C" fn blocking_external_pump() -> u8 {
        let raw = GLOBAL_POOL.load(Ordering::Acquire);
        if raw.is_null() {
            return 0;
        }
        // SAFETY: `GLOBAL_POOL` points to the leaked `'static` singleton `BlockingPool`.
        let pool = unsafe { &*raw };
        let mut ran = 0usize;
        while ran < MAX_JOBS_PER_PUMP {
            let job = {
                let mut q = pool
                    .queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                q.pop_front()
            };
            let Some(job) = job else {
                break;
            };
            job();
            ran += 1;
        }
        let has_more = !pool
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty();
        if has_more { 2 } else { u8::from(ran > 0) }
    }

    /// Cooperative single-threaded blocking pool for `wasm32` (`0` OS threads).
    ///
    /// Submitted closures on [`BlockingPool::global`] are queued immediately and
    /// driven cooperatively by `bex2_scheduler`'s external pump hook so work
    /// executes even if the caller awaits another notification before polling the
    /// returned [`BlockingTask`]. Dropping the handle before the closure starts
    /// cancels execution.
    pub struct BlockingPool {
        max_threads: usize,
        queue: Mutex<VecDeque<QueuedJob>>,
        is_global: bool,
    }

    impl BlockingPool {
        /// Returns the process-wide singleton [`BlockingPool`], coordinated through
        /// `bex2_runtime`'s `baml_rt_blocking_pool_get_or_init` C-ABI hook.
        pub fn global() -> &'static Self {
            unsafe extern "C" fn init_global() -> *mut c_void {
                let raw = Box::into_raw(Box::new(BlockingPool {
                    max_threads: 1,
                    queue: Mutex::new(VecDeque::new()),
                    is_global: true,
                }));
                GLOBAL_POOL.store(raw, Ordering::Release);
                // SAFETY: `blocking_external_pump` is a `'static` extern "C" function.
                unsafe { baml_rt_register_external_pump(Some(blocking_external_pump)) };
                raw.cast::<c_void>()
            }

            // SAFETY: `init_global` returns a leaked `'static` `BlockingPool` pointer.
            let raw = unsafe { baml_rt_blocking_pool_get_or_init(init_global) };
            let typed = raw.cast::<Self>();
            GLOBAL_POOL.store(typed, Ordering::Release);
            // SAFETY: Always initialized before returning.
            unsafe { &*typed }
        }

        /// Creates a cooperative wasm [`BlockingPool`] (`0` OS threads).
        pub fn new() -> Self {
            Self {
                max_threads: 1,
                queue: Mutex::new(VecDeque::new()),
                is_global: false,
            }
        }

        /// Creates a cooperative wasm [`BlockingPool`] (parameters retained for API parity).
        pub fn with_config(max_threads: usize, _idle_timeout: Duration) -> Self {
            Self {
                max_threads: max_threads.max(1),
                queue: Mutex::new(VecDeque::new()),
                is_global: false,
            }
        }

        /// Returns the configured upper bound.
        #[inline]
        pub fn max_threads(&self) -> usize {
            self.max_threads
        }

        /// Always `0` on `wasm32` (no OS threads exist).
        #[inline]
        pub fn live_threads(&self) -> usize {
            0
        }

        /// Submits a blocking closure `f` cooperatively, returning a cancellable
        /// [`BlockingTask<T>`] future.
        #[inline]
        pub fn spawn_blocking<F, T>(&self, f: F) -> BlockingTask<T>
        where
            F: FnOnce() -> T + Send + 'static,
            T: Send + 'static,
        {
            self.spawn_blocking_cancellable(|_| f())
        }

        /// Submits a cooperatively cancellable closure `f(cancel)` returning a
        /// [`BlockingTask<T>`]. On [`BlockingPool::global`], the job is queued
        /// immediately and pumped cooperatively by the scheduler even before the
        /// returned handle is polled.
        pub fn spawn_blocking_cancellable<F, T>(&self, f: F) -> BlockingTask<T>
        where
            F: FnOnce(CancelFlag) -> T + Send + 'static,
            T: Send + 'static,
        {
            let cancelled = Arc::new(AtomicBool::new(false));
            let shared = Arc::new(SharedJob {
                cancelled: Arc::clone(&cancelled),
                job: Mutex::new(Some(
                    Box::new(f) as Box<dyn FnOnce(CancelFlag) -> T + Send + 'static>
                )),
                result: Mutex::new(None),
                waker: Mutex::new(None),
            });
            if self.is_global {
                let runner = Arc::clone(&shared);
                self.queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push_back(Box::new(move || runner.run_if_pending()));
            }
            BlockingTask {
                cancelled,
                shared,
                drive_on_poll: !self.is_global,
                yielded_once: false,
            }
        }

        /// Runs a detached closure immediately (single-threaded wasm has no thread pool).
        pub fn spawn_detached<F>(&self, f: F)
        where
            F: FnOnce() + Send + 'static,
        {
            let _ = catch_unwind(AssertUnwindSafe(f));
        }
    }

    impl Default for BlockingPool {
        fn default() -> Self {
            Self::new()
        }
    }

    type BlockingClosure<T> = Box<dyn FnOnce(CancelFlag) -> T + Send + 'static>;

    struct SharedJob<T> {
        cancelled: Arc<AtomicBool>,
        job: Mutex<Option<BlockingClosure<T>>>,
        result: Mutex<Option<Result<T, Box<dyn Any + Send + 'static>>>>,
        waker: Mutex<Option<Waker>>,
    }

    impl<T> SharedJob<T> {
        fn run_if_pending(&self) {
            if self.cancelled.load(Ordering::Acquire) {
                *self
                    .job
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                return;
            }
            let job = self
                .job
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            let Some(job) = job else {
                return;
            };
            let flag = CancelFlag {
                cancelled: Arc::clone(&self.cancelled),
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| job(flag)));
            *self
                .result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
            let waker = self
                .waker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(w) = waker {
                w.wake();
            }
        }
    }

    /// Cooperative future returned by [`BlockingPool::spawn_blocking`] on `wasm32`.
    pub struct BlockingTask<T> {
        cancelled: Arc<AtomicBool>,
        shared: Arc<SharedJob<T>>,
        drive_on_poll: bool,
        yielded_once: bool,
    }

    impl<T> BlockingTask<T> {
        /// Marks this task cancelled; if it has not yet started, it will be skipped.
        #[inline]
        pub fn cancel(&self) {
            self.cancelled.store(true, Ordering::Release);
            *self
                .shared
                .job
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        }
    }

    impl<T> Future for BlockingTask<T> {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if let Some(outcome) = self
                .shared
                .result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                return match outcome {
                    Ok(val) => Poll::Ready(val),
                    Err(payload) => resume_unwind(payload),
                };
            }
            if self.cancelled.load(Ordering::Acquire) {
                return Poll::Pending;
            }
            if self.drive_on_poll {
                if !self.yielded_once {
                    self.yielded_once = true;
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                self.shared.run_if_pending();
                if let Some(outcome) = self
                    .shared
                    .result
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    return match outcome {
                        Ok(val) => Poll::Ready(val),
                        Err(payload) => resume_unwind(payload),
                    };
                }
                return Poll::Pending;
            }
            *self
                .shared
                .waker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cx.waker().clone());
            // Re-check in case completion landed right before waker registration.
            if let Some(outcome) = self
                .shared
                .result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                return match outcome {
                    Ok(val) => Poll::Ready(val),
                    Err(payload) => resume_unwind(payload),
                };
            }
            Poll::Pending
        }
    }

    impl<T> Drop for BlockingTask<T> {
        fn drop(&mut self) {
            self.cancel();
        }
    }
}

pub use imp::{BlockingPool, BlockingTask};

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
